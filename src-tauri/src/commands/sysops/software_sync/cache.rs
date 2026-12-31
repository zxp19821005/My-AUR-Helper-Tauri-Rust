/**
 * cache.rs - GitHub tags 缓存增量校验辅助函数
 *
 * 功能：对 GitHub 仓库列表执行缓存状态校验，决定哪些包可以直接从缓存获取版本。
 *
 * 工作流程：
 * 1. 遍历每个 (owner, repo)，调 check_and_extend_cache 判断缓存状态
 * 2. Hit/Extend：仅当缓存能为该仓库「全部」包重算版本时，才加入 skip_keys 并生成结果条目；
 *    只要有一个包无法重算（典型：asset 正则包，缓存快照不含 release assets），整个仓库
 *    都不 skip，放行到网络检查（网络路径 release_tags.rs 正确处理 asset 正则）
 * 3. Recalculate/Deleted/Miss：不跳过，进入后续网络检查
 *
 * 设计要点：
 * - 此函数为同步函数（含 blocking HTTP + DB 操作），调用方需在 lock 内串行执行
 * - GitHub 仓库数量有限，串行校验完全可接受
 * - 缓存命中结果提前生成，避免这些包被 batch 引擎遗漏（不产生任何网络请求）
 */
use log::{info, warn};
use std::collections::HashSet;

use super::batch_engine::PackageTask;
use super::utils::UpstreamCheckResult;
use crate::checkers::utils::extract_owner_repo;
use crate::db::github_tag_cache::{decode_tags, recompute_version_from_tags, CacheCheckResult};
use crate::db::Database;
use crate::models::{CheckerType, PackageType};

/// 缓存校验结果汇总
pub struct CacheHitSummary {
    /// 需要跳过的 (owner, repo) 集合（缓存命中或顺延，无需网络请求）
    pub skip_keys: HashSet<(String, String)>,
    /// 直接从缓存生成的检查结果（已包含上游版本，is_outdated 由调用方统一计算）
    pub cache_hit_results: Vec<UpstreamCheckResult>,
}

/// 对 GitHub 仓库列表执行增量缓存校验。
///
/// # 参数
/// - `db`: 数据库连接（不可 Send，必须在同步上下文中使用）
/// - `tasks`: 待检查的任务列表（用于按 (owner, repo) 反查属于该仓库的包）
/// - `github_repos`: 去重后的仓库列表
///
/// # 返回
/// - `CacheHitSummary`: skip_keys 和缓存命中的结果条目
pub fn check_github_cache(
    db: &Database,
    tasks: &[PackageTask],
    github_repos: &[(String, String)],
) -> CacheHitSummary {
    let mut skip: HashSet<(String, String)> = HashSet::new();
    let mut hit_results: Vec<UpstreamCheckResult> = Vec::new();

    for (owner, repo) in github_repos {
        // 找该仓库对应包的任务列表（用于生成命中结果）
        let repo_tasks: Vec<&PackageTask> = tasks
            .iter()
            .filter(|t| {
                matches!(
                    t.checker_type,
                    CheckerType::GitHubTags | CheckerType::GitHubAPI
                ) && t.package_type != PackageType::Git
                    && extract_owner_repo(&t.upstream_url)
                        .is_some_and(|(o, r)| o == *owner && r == *repo)
            })
            .collect();

        // check_and_extend_cache 的 regex 参数仅用于过期时的 Recalculate 路径
        // Hit 路径不使用 regex；此处传 None，因为 cached_version 为 None 时
        // Recalculate 会用 None 取第一个 tag 作为 cached_version（仓库级最新）
        match db.check_and_extend_cache(owner, repo, None) {
            Ok(result) => match result {
                CacheCheckResult::Hit | CacheCheckResult::Extend => {
                    // 从缓存提取 tags，为每个包用各自正则提取版本
                    match db.get_cache(owner, repo) {
                        Ok(Some(cache_row)) => {
                            let tags = decode_tags(&cache_row.data_json);
                            if tags.is_empty() {
                                warn!(
                                    "[GitHub Cache] {}:{} 缓存有效但 tags 解析为空，{} 个包进入网络检查",
                                    owner, repo, repo_tasks.len()
                                );
                                // 不加入 skip，回退网络检查
                            } else {
                                // 两阶段：先确认缓存能服务该仓库的「全部」包，再决定是否 skip。
                                //
                                // asset 正则（匹配资产文件名，如 affine-*-linux-x64.deb）无法套在
                                // tag 名（v0.27.4）上；缓存快照只存 tags + releases 元数据，不含
                                // release assets 文件名，因此这类包无法从缓存重算版本。若仍把整个
                                // 仓库加入 skip_keys，该包既拿不到缓存结果、又不进网络检查，会被
                                // 静默丢弃（affine-bin 曾因此返回空版本）。
                                //
                                // 规则：只要有任意一个包无法从缓存重算版本，整个仓库就不 skip，
                                // 全部进入网络检查——网络路径 release_tags.rs 已正确处理 asset 正则。
                                let computed: Vec<(&PackageTask, Option<String>)> = repo_tasks
                                    .iter()
                                    .copied()
                                    .map(|task| {
                                        let pkg_regex = task.version_extract_regex.as_deref();
                                        (task, recompute_version_from_tags(&tags, pkg_regex))
                                    })
                                    .collect();

                                let unserved: Vec<&str> = computed
                                    .iter()
                                    .filter(|(_, v)| v.is_none())
                                    .map(|(t, _)| t.pkgname.as_str())
                                    .collect();

                                if unserved.is_empty() {
                                    skip.insert((owner.clone(), repo.clone()));
                                    for (task, version) in &computed {
                                        hit_results.push(UpstreamCheckResult {
                                            pkgname: task.pkgname.clone(),
                                            software_id: task.software_id,
                                            upstream_version: version.clone().unwrap(),
                                            is_outdated: false,
                                            license_spdx_id: None,
                                            language_names: Vec::new(),
                                            _all_tags: None,
                                            _owner: String::new(),
                                            _repo: String::new(),
                                        });
                                    }
                                    let result_type = if matches!(result, CacheCheckResult::Hit) {
                                        "缓存命中"
                                    } else {
                                        "缓存顺延"
                                    };
                                    info!(
                                        "[GitHub Cache] {}:{} {}，{} 个包从缓存获取版本",
                                        owner,
                                        repo,
                                        result_type,
                                        repo_tasks.len()
                                    );
                                } else {
                                    // 缓存快照无法服务这些包（典型：asset 正则包），必须放行到网络，
                                    // 否则它们会被 skip 掉且无任何结果。
                                    info!(
                                        "[GitHub Cache] {}:{} 缓存有效但 {} 个包无法从缓存重算版本（{}），整个仓库进入网络检查",
                                        owner,
                                        repo,
                                        unserved.len(),
                                        unserved.join(", ")
                                    );
                                }
                            }
                        }
                        _ => warn!("[GitHub Cache] {}:{} 缓存读取失败", owner, repo),
                    }
                }
                CacheCheckResult::Recalculate { ref new_version } => {
                    // 版本有变化，tags 可能已过期，需要重新拉取
                    if !repo_tasks.is_empty() {
                        info!(
                            "[GitHub Cache] {}:{} 版本变化({})，需要重新拉取，{} 个包进入检查",
                            owner,
                            repo,
                            new_version,
                            repo_tasks.len()
                        );
                    }
                }
                CacheCheckResult::Deleted | CacheCheckResult::Miss => {
                    // 无缓存或已清除，不跳过
                    if !repo_tasks.is_empty() {
                        info!(
                            "[GitHub Cache] {}:{} 无有效缓存，{} 个包直接进入网络检查",
                            owner,
                            repo,
                            repo_tasks.len()
                        );
                    }
                }
            },
            Err(e) => {
                warn!("[GitHub Cache] {}:{} 校验失败: {}", owner, repo, e);
            }
        }
    }

    info!(
        "[GitHub Cache] 跳过 {} 个仓库（缓存有效或已顺延），{} 个包直接从缓存获取版本",
        skip.len(),
        hit_results.len()
    );
    CacheHitSummary {
        skip_keys: skip,
        cache_hit_results: hit_results,
    }
}
