/**
 * backup_dedup/plan.rs - 备份去重执行计划
 *
 * 功能：
 * - plan_dedup: 按包名分组比较版本，产出「删文件」与「只删重复记录」两类动作
 *
 * 关键约束：
 * 多条备份记录可能指向同一个物理文件（历史上缓存备份路径未做存在性检查，
 * 同一文件被重复插入两条记录）。若把这类记录当作"旧版本"删文件，就会把
 * 保留下来的那条记录的文件一并删掉 —— linuxqq-5:3.2.36_55123-1 就是这样
 * 在 2026-12-08 18:03 被去重误删、留下悬空记录。
 * 因此：保留项的文件路径永不删除；同一 full_path 最多只删一次文件，
 * 其余记录只清数据库记录。
 *
 * 使用场景：deduplicate_backups 命令在删除前调用，先拿到完整计划再执行。
 */
use std::collections::HashSet;

use log::info;

use crate::versions::comparison::{compare_versions, VersionComparison};

use super::{BackupPkgEntry, PkgBackupMap};

/// 去重执行计划
#[derive(Debug, Default, Clone)]
pub struct DedupPlan {
    /// 需要删除磁盘文件的旧版本（同时删除其数据库记录）
    pub files: Vec<BackupPkgEntry>,
    /// 与保留项（或其他待删项）指向同一物理文件的重复记录：只删记录，绝不删文件
    pub duplicate_records: Vec<BackupPkgEntry>,
}

/// 生成去重计划
///
/// # 参数
/// - `pkg_map`: 按包名分组的备份记录
///
/// # 返回
/// - `DedupPlan`: 待删文件列表与待删重复记录列表
pub fn plan_dedup(pkg_map: &PkgBackupMap) -> DedupPlan {
    let mut plan = DedupPlan::default();

    // 第一遍：选出每个包的保留项（版本最大，相同则第一条），并收集全部受保护路径。
    // 受保护路径在任何分支都不允许删文件 —— 这正是 linuxqq 被误删的防线。
    let mut best_idx_map: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    let mut protected: HashSet<&str> = HashSet::new();
    for (pkgname, entries) in pkg_map {
        let mut best_idx = 0;
        for i in 1..entries.len() {
            if compare_versions(&entries[i].version, &entries[best_idx].version)
                == VersionComparison::GreaterThan
            {
                best_idx = i;
            }
        }
        best_idx_map.insert(pkgname.as_str(), best_idx);
        protected.insert(entries[best_idx].full_path.as_str());
    }

    // 第二遍：产出删除计划；同一路径最多只删一次文件
    let mut scheduled: HashSet<&str> = HashSet::new();
    for (pkgname, entries) in pkg_map {
        if entries.len() <= 1 {
            continue;
        }
        let best_idx = best_idx_map[pkgname.as_str()];
        let kept = &entries[best_idx];

        for (i, entry) in entries.iter().enumerate() {
            if i == best_idx {
                continue;
            }
            let path = entry.full_path.as_str();
            if protected.contains(path) || !scheduled.insert(path) {
                // 指向保留项 / 已排期删除的同一物理文件：只删记录，不删文件
                info!(
                    "[备份管理] 重复记录（保留文件）: {} -> {}",
                    entry.filename, kept.filename
                );
                plan.duplicate_records.push(entry.clone());
                continue;
            }
            info!(
                "[备份管理] 标记删除旧版本: {} (最新: {})",
                entry.filename, kept.filename
            );
            plan.files.push(entry.clone());
        }
    }

    info!(
        "[备份管理] 共 {} 个包存在多版本，需删除 {} 个旧文件、{} 条重复记录",
        pkg_map.values().filter(|v| v.len() > 1).count(),
        plan.files.len(),
        plan.duplicate_records.len()
    );
    plan
}

#[cfg(test)]
mod tests {
    //! 去重计划回归测试：同一物理文件被多条记录引用时，文件不得被删除。

    use std::collections::HashMap;

    use super::plan_dedup;

    const QQ: &str = "linuxqq-5:3.2.36_55123-1-x86_64.pkg.tar.zst";
    const QQ_PATH: &str = "/backup/Network/linuxqq-5:3.2.36_55123-1-x86_64.pkg.tar.zst";

    /// 构造一条备份条目
    fn entry(
        id: i64,
        filename: &str,
        version: &str,
        full_path: &str,
    ) -> super::super::BackupPkgEntry {
        super::super::BackupPkgEntry {
            id,
            filename: filename.to_string(),
            version: version.to_string(),
            full_path: full_path.to_string(),
        }
    }

    /// 同一文件两条记录（版本号相同）：只删重复记录，不安排删文件
    #[test]
    fn test_plan_keeps_file_when_records_share_path() {
        let mut map = HashMap::new();
        map.insert(
            "linuxqq".to_string(),
            vec![
                entry(1, QQ, "5:3.2.36_55123-1", QQ_PATH),
                entry(2, QQ, "5:3.2.36_55123-1", QQ_PATH),
            ],
        );

        let plan = plan_dedup(&map);
        assert!(plan.files.is_empty(), "同一物理文件不得进入删文件列表");
        assert_eq!(plan.duplicate_records.len(), 1, "应清理 1 条重复记录");
        assert_eq!(plan.duplicate_records[0].id, 2);
    }

    /// 真正的多版本：旧版本文件进入删文件列表，保留项文件不动
    #[test]
    fn test_plan_deletes_older_distinct_file() {
        let mut map = HashMap::new();
        map.insert(
            "foo".to_string(),
            vec![
                entry(
                    1,
                    "foo-1.0.0-1-x86_64.pkg.tar.zst",
                    "1.0.0-1",
                    "/backup/foo-1.0.0-1-x86_64.pkg.tar.zst",
                ),
                entry(
                    2,
                    "foo-2.0.0-1-x86_64.pkg.tar.zst",
                    "2.0.0-1",
                    "/backup/foo-2.0.0-1-x86_64.pkg.tar.zst",
                ),
            ],
        );

        let plan = plan_dedup(&map);
        assert_eq!(plan.files.len(), 1);
        assert_eq!(plan.files[0].id, 1);
        assert!(plan.duplicate_records.is_empty());
    }
}
