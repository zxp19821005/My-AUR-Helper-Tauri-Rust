/**
 * redirect/client.rs - 重定向检查专用 HTTP 客户端单例
 *
 * 功能：
 * - redirect_client: 不自动跟随重定向、带浏览器 UA 的安全客户端
 * - insecure_redirect_client: 不校验证书的兜底客户端（仅 TLS 异常时启用）
 * - MAX_REDIRECTS: 重定向次数上限
 *
 * 进程级 OnceLock 复用，避免每次检查重复构建连接池。
 * 使用场景：redirect/checker.rs 的 check 流程。
 */
use log::warn;
use reqwest::Client;
use std::sync::OnceLock;

/// 最大重定向次数，防止无限循环
pub(super) const MAX_REDIRECTS: usize = 5;

/// 重定向检查专用客户端（不自动跟随重定向，带浏览器 UA），进程级复用以避免重复构建连接池
static REDIRECT_CLIENT: OnceLock<Client> = OnceLock::new();

/// 获取重定向检查专用客户端单例
///
/// 注意：代理不在此处全局配置。RedirectChecker 检查的是任意 URL（包括
/// 非 GitHub 域名），不应强制走代理。如需代理，仅在具体请求中按需注入。
pub(super) fn redirect_client() -> &'static Client {
    REDIRECT_CLIENT.get_or_init(|| {
        Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36")
            .build()
            .expect("初始化重定向检查客户端失败")
    })
}

/// 不校验证书的兜底客户端单例。
///
/// 仅当上游 TLS 证书过期/不可信导致安全请求失败时启用（如 wiz.cn 的
/// `*.wiz.cn` 证书于 2026-11-05 过期，浏览器可手动跳过但 reqwest 默认拒绝）。
/// 与 `redirect_client` 共享「不自动跟随重定向 + 浏览器 UA」策略，仅关闭 TLS 校验。
/// 该客户端只用于拉取公开版本信息（无鉴权），且每次启用都会打 WARN 日志以便审计。
static REDIRECT_CLIENT_INSECURE: OnceLock<Client> = OnceLock::new();

/// 获取不校验证书的兜底客户端单例（调用方须先打 WARN 审计日志）
pub(super) fn insecure_redirect_client() -> &'static Client {
    REDIRECT_CLIENT_INSECURE.get_or_init(|| {
        Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36")
            .danger_accept_invalid_certs(true)
            .build()
            .expect("初始化重定向检查兜底客户端失败")
    })
}

/// 记录 TLS 兜底审计日志（供 checker 的降级路径调用，统一 WARN 文案）
pub(super) fn warn_insecure_fallback(e: &reqwest::Error, url: &str) {
    warn!(
        "[HTTP 重定向] 安全请求失败（{}），启用不校验证书的兜底请求: {}",
        e, url
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 确保安全客户端与「不校验证书」兜底客户端均能成功构建，
    /// 防止 reqwest TLS API（danger_accept_invalid_certs 等）漂移导致编译/运行时失败。
    #[test]
    fn test_redirect_clients_build() {
        // 进程级单例，重复调用应返回同一实例且不 panic
        let a = redirect_client();
        let b = redirect_client();
        assert!(std::ptr::eq(a, b));

        let c = insecure_redirect_client();
        let d = insecure_redirect_client();
        assert!(std::ptr::eq(c, d));
    }
}
