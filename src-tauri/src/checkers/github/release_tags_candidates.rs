//! release_tags_candidates.rs - release tags 候选筛选（asset 正则发布通道预筛）
//!
//! 功能：
//! - channel_from_asset_regex: 从 asset 正则推断发布通道（stable / prerelease）
//! - filter_by_channel: 按通道预筛候选 tag
//!
//! 为什么需要：asset 正则（如 affine-*-linux-x64.deb）无法套在 tag 名上，
//! resolve_via_tags 只能按「版本形状」扫全量 tag，再逐个拉单个 release 校验资产。
//! 但 AFFiNE 这类仓库 100 个 tag 里前 57 个都是 canary/beta，stable 的 v0.27.4
//! 埋在第 57 位，超过候选校验上限（30）→ 永远拿不到 stable 版本。
//!
//! 解法：asset 正则里含 `-stable` 时，先把 canary/beta 等 prerelease tag 排除，
//! 让 stable tag 排到候选最前，1 次资产校验即命中。无通道词的正则（如
//! `_(\d+\.\d+\.\d+)_amd64.deb`）不筛选，行为完全不变。

/// prerelease 通道关键词（tag 名中出现即视为预发布）
const PRERELEASE_TOKENS: &[&str] = &[
    "canary", "beta", "alpha", "nightly", "snapshot", "preview", "insider", "-rc", "-dev",
];

/// asset 正则表达式推断出的发布通道
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ReleaseChannel {
    /// 正则要求 stable 资产（如 affine-*-stable-linux-x64.deb）
    Stable,
    /// 正则要求某个 prerelease 通道资产
    Prerelease(&'static str),
}

/// 从 asset 正则推断发布通道；无法推断时返回 None（不做通道预筛）
pub(crate) fn channel_from_asset_regex(regex: &str) -> Option<ReleaseChannel> {
    let lower = regex.to_lowercase();
    let stable = lower.contains("stable");
    let prerelease = PRERELEASE_TOKENS
        .iter()
        .find(|token| lower.contains(**token))
        .copied();
    match (stable, prerelease) {
        (true, None) => Some(ReleaseChannel::Stable),
        (false, Some(token)) => Some(ReleaseChannel::Prerelease(token)),
        // 同时含 stable 与 prerelease 词，或都不含：不预筛，保持原行为
        _ => None,
    }
}

/// 判断 tag 名是否属于 prerelease（含任一通道关键词，忽略大小写）
fn is_prerelease_tag(tag: &str) -> bool {
    let lower = tag.to_lowercase();
    PRERELEASE_TOKENS.iter().any(|token| lower.contains(*token))
}

/// 按发布通道预筛候选 tag（输入已按时间倒序，输出保持原顺序）
///
/// - `Stable`：只保留不含 prerelease 关键词的 tag
/// - `Prerelease(token)`：只保留含该通道关键词的 tag
/// - `None`：原样返回
pub(crate) fn filter_by_channel(tags: &[String], channel: Option<&ReleaseChannel>) -> Vec<String> {
    match channel {
        None => tags.to_vec(),
        Some(ReleaseChannel::Stable) => tags
            .iter()
            .filter(|tag| !is_prerelease_tag(tag))
            .cloned()
            .collect(),
        Some(ReleaseChannel::Prerelease(token)) => tags
            .iter()
            .filter(|tag| tag.to_lowercase().contains(*token))
            .cloned()
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(values: &[&str]) -> Vec<String> {
        values.iter().map(|s| s.to_string()).collect()
    }

    /// affine 场景：stable asset 正则只保留纯版本号 tag，v0.27.4 排第一
    #[test]
    fn stable_channel_promotes_stable_tag() {
        let all = tags(&[
            "v2026.12.7-canary.907",
            "v0.27.5-beta.5",
            "v0.27.4",
            "v0.27.3",
        ]);
        let channel = channel_from_asset_regex(r"affine-([^-]+-stable)-linux-x64\.deb");
        assert_eq!(channel, Some(ReleaseChannel::Stable));
        assert_eq!(
            filter_by_channel(&all, channel.as_ref()),
            tags(&["v0.27.4", "v0.27.3"])
        );
    }

    /// prerelease 通道正则只保留对应通道 tag
    #[test]
    fn prerelease_channel_keeps_matching_tag() {
        let all = tags(&["v0.27.4", "v2026.12.7-canary.907", "v2026.12.6-canary.904"]);
        let channel = channel_from_asset_regex(r"affine-([^-]+-canary)-linux-x64\.deb");
        assert_eq!(
            filter_by_channel(&all, channel.as_ref()),
            tags(&["v2026.12.7-canary.907", "v2026.12.6-canary.904"])
        );
    }

    /// 无通道词的正则（绝大多数包）不做任何筛选
    #[test]
    fn no_channel_word_keeps_all_tags() {
        let all = tags(&["v2.1.0", "v2.0.0", "v1.3.1"]);
        assert_eq!(
            channel_from_asset_regex(r"_(\d+\.\d+\.\d+)_amd64\.deb"),
            None
        );
        assert_eq!(filter_by_channel(&all, None), all);
    }
}
