//! github_tag_cache_parse.rs - GitHub tags 缓存快照的纯解析函数
//!
//! 功能：
//! - decode_tags: 从缓存 JSON 构建 tags 列表（兼容对象与扁平数组两种格式）
//! - recompute_version_from_tags: 用每个包自己的正则从 tags 中提取版本
//! - recompute_version_from_cache: 基于缓存 data_json 的便捷封装
//!
//! 关键约束：
//! 1. 配置了正则却无 tag 命中时返回 None，绝不回退到第一个 tag —— 多应用共用仓库
//!    （kota-rina3/hokeshi）中第一个 tag 属于别的应用，回退会串版本。
//! 2. 本函数只适用于 tag 正则。asset 正则（匹配资产文件名，如 affine-*-linux-x64.deb）
//!    套在 tag 名（v0.27.4）上必然零命中；调用方（software_sync/cache.rs）必须识别此类
//!    None 并让该包进入网络检查（网络路径 release_tags.rs 正确处理 asset 正则），
//!    否则包会被缓存 skip 且无结果，静默丢弃。
//! 使用场景：github_tag_cache.rs（缓存读写）、github_tag_cache_extend.rs（增量校验）、
//! software_sync/cache.rs（缓存命中结果生成）。
use log::debug;

/// 从缓存 JSON 构建 tags 列表。支持对象 `{"tags":[...]}` 和扁平数组 `[...]` 两种格式
pub fn decode_tags(data_json: &str) -> Vec<String> {
    let value: serde_json::Value = match serde_json::from_str(data_json) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    if let Some(tags) = value.get("tags").and_then(|v| v.as_array()) {
        return tags
            .iter()
            .filter_map(|v| v.as_str().map(String::from))
            .collect();
    }
    if let Some(arr) = value.as_array() {
        return arr
            .iter()
            .filter_map(|v| v.as_str().map(String::from))
            .collect();
    }
    Vec::new()
}

/// 从 tags 列表按正则提取版本（tags 按 pushedAt DESC，首个匹配即该 major 线最新）
/// 匹配成功时优先返回捕获组（与非缓存路径 extract_version_with_regex 语义一致），
/// 无捕获组则返回整个匹配。
///
/// 关键约束：**配置了正则却没有任何 tag 命中时必须返回 None，绝不回退到第一个 tag**。
/// 多应用共用仓库（如 kota-rina3/hokeshi，tag 含 workbuddy-* / tenvideo-* / omofun-*）
/// 中，第一个 tag 属于另一个应用；回退会把别的软件版本当成自己的（tenvideo 曾被
/// 误报为 workbuddy-5.11.6）。只有「未配置正则」时才取第一个 tag 作为仓库最新版本。
pub fn recompute_version_from_tags(tags: &[String], regex: Option<&str>) -> Option<String> {
    if tags.is_empty() {
        return None;
    }
    let Some(re_str) = regex else {
        // 无正则：按仓库级最新 tag 处理（如无自定义正则的包）
        return tags.first().cloned();
    };
    match regex::Regex::new(re_str) {
        Ok(re) => {
            for tag in tags {
                if let Some(caps) = re.captures(tag) {
                    // 与非缓存路径一致：有捕获组取 caps[1]，否则取整个匹配
                    let version = if caps.len() > 1 {
                        caps[1].to_string()
                    } else {
                        caps[0].to_string()
                    };
                    return Some(version);
                }
            }
            debug!(
                "[GitHub Cache] 正则 {} 未匹配任何 tag（共 {} 个），不回退到仓库最新版本",
                re_str,
                tags.len()
            );
            None
        }
        Err(e) => {
            debug!("[GitHub Cache] 正则编译失败: {}", e);
            None
        }
    }
}

/// 从缓存的 tags JSON 中重新计算最新版本（便捷封装）
pub fn recompute_version_from_cache(data_json: &str, regex: Option<&str>) -> Option<String> {
    let tags = decode_tags(data_json);
    recompute_version_from_tags(&tags, regex)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(values: &[&str]) -> Vec<String> {
        values.iter().map(|s| s.to_string()).collect()
    }

    /// 带捕获组时返回纯版本号（与非缓存路径 extract_version_with_regex 一致）
    #[test]
    fn recompute_uses_capture_group() {
        let all = tags(&["yuanbao2.94.0", "gtbc-1.1.3", "gtbc-1.0.0"]);
        let got = recompute_version_from_tags(&all, Some(r"gtbc-(\d+\.\d+\.\d+)"));
        assert_eq!(got, Some("1.1.3".to_string()));
    }

    /// 无捕获组时返回整个匹配 tag（保持向后兼容）
    #[test]
    fn recompute_without_capture_group_returns_whole_match() {
        let all = tags(&["yuanbao2.94.0", "gtbc-1.1.3"]);
        let got = recompute_version_from_tags(&all, Some(r"gtbc-\d+\.\d+\.\d+"));
        assert_eq!(got, Some("gtbc-1.1.3".to_string()));
    }

    /// 配置了正则但无 tag 命中：返回 None，绝不回退到别的应用的 tag
    #[test]
    fn recompute_regex_no_match_returns_none() {
        let all = tags(&["workbuddy-5.11.6", "tenvideo-v11.178.5334.0"]);
        let got = recompute_version_from_tags(&all, Some(r"gtbc-(\d+\.\d+\.\d+)"));
        assert_eq!(got, None, "多应用仓库不得回退到第一个 tag");
        // 正则编译失败同样不回退
        assert_eq!(recompute_version_from_tags(&all, Some(r"[bad")), None);
        // 仅「未配置正则」才取仓库最新 tag
        let got_no_regex = recompute_version_from_tags(&all, None);
        assert_eq!(got_no_regex, Some("workbuddy-5.11.6".to_string()));
        assert_eq!(recompute_version_from_tags(&[], Some(r"gtbc-\d+")), None);
    }

    /// asset 正则（含 .deb / linux 等平台词）套在 tag 名上必然零命中返回 None。
    /// 缓存命中路径据此识别「缓存无法服务的包」并放行到网络检查，而不是丢弃。
    #[test]
    fn recompute_asset_regex_returns_none_for_tag_names() {
        let all = tags(&["v2026.12.7-canary.907", "v0.27.5-beta.5", "v0.27.4"]);
        let got = recompute_version_from_tags(&all, Some(r"affine-([^-]+-stable)-linux-x64\.deb"));
        assert_eq!(
            got, None,
            "asset 正则对 tag 名必须零命中，调用方才会放行到网络"
        );
    }

    /// 多应用仓库：各自正则命中各自 tag，不串版本
    #[test]
    fn recompute_multi_app_repo_uses_own_regex() {
        let all = tags(&[
            "workbuddy-5.11.6",
            "tenvideo-v11.178.5334.0",
            "omofun-2.0.5",
        ]);
        assert_eq!(
            recompute_version_from_tags(&all, Some(r"tenvideo-v(\d+(?:\.\d+)+)")),
            Some("11.178.5334.0".to_string())
        );
        assert_eq!(
            recompute_version_from_tags(&all, Some(r"omofun-(\d+\.\d+\.\d+)")),
            Some("2.0.5".to_string())
        );
    }
}
