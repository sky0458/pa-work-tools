// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! favicon 抓取用的 HTTP 客户端（PRD §5.2.3、§6 安全隐私）。
//!
//! **为什么需要自己接**：GPUI 的 `img(uri)` 元素会走 `cx.http_client()` 去下载图片，
//! 但 `Application::new()` 默认装的是 `NullHttpClient`（任何请求直接报错）。
//! 不注入真实客户端的话，网址项目的 favicon 会静默失败。
//!
//! **范围严格受限**（PRD §6：全本地，无任何联网上传）：
//! - 只允许 `GET`，且只允许 `https` / `http`；
//! - 只允许在设置里打开 favicon 抓取时使用；
//! - 不带 Cookie、不带任何本机数据，只发一个 UA；
//! - 响应体有大小上限，避免恶意站点拖垮内存；
//! - 跟随重定向但**不允许跨主机**：PRD §5.2.3 要求"直连目标站点，不经第三方服务"，
//!   所以被重定向到别的域名时直接放弃；
//! - 只接受 2xx 响应，避免把 404 页面当图片解码。
//!
//! 实现用 `ureq`（阻塞式 + rustls），放到后台线程池执行后用 channel 交回异步世界，
//! 这样不必引入第二套 async 运行时。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::http_client::{AsyncBody, HttpClient, Response};
use gpui::{BackgroundExecutor, http_client};
use ureq::ResponseExt as _;

/// 单个响应体上限（favicon 通常 < 100KB）。
pub const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
/// 请求超时。favicon 不值得让后台线程等太久。
pub const TIMEOUT_SECS: u64 = 5;
/// 允许的重定向跳数（http→https 这类很常见）。
pub const MAX_REDIRECTS: u32 = 0;
/// User-Agent。
pub const USER_AGENT: &str = concat!("Rolan/", env!("CARGO_PKG_VERSION"));

/// 只用于抓 favicon 的 HTTP 客户端。
pub struct FaviconHttpClient {
    executor: BackgroundExecutor,
    enabled: Arc<AtomicBool>,
    user_agent: http_client::http::HeaderValue,
}

impl FaviconHttpClient {
    /// `enabled` 与设置里的"允许抓取网址图标"联动，关掉后所有请求立即被拒。
    pub fn new(executor: BackgroundExecutor, enabled: Arc<AtomicBool>) -> Self {
        FaviconHttpClient {
            executor,
            enabled,
            user_agent: http_client::http::HeaderValue::from_static(USER_AGENT),
        }
    }

    /// 供设置页切换。
    pub fn set_enabled(flag: &AtomicBool, enabled: bool) {
        flag.store(enabled, Ordering::Relaxed);
    }
}

impl HttpClient for FaviconHttpClient {
    fn type_name(&self) -> &'static str {
        "FaviconHttpClient"
    }

    fn user_agent(&self) -> Option<&http_client::http::HeaderValue> {
        Some(&self.user_agent)
    }

    /// 不走代理：favicon 是直连目标站点，不经任何第三方（PRD §5.2.3）。
    fn proxy(&self) -> Option<&http_client::Url> {
        None
    }

    fn send(
        &self,
        req: http_client::http::Request<AsyncBody>,
    ) -> futures::future::BoxFuture<'static, anyhow::Result<Response<AsyncBody>>> {
        let allowed = self.enabled.load(Ordering::Relaxed);
        let method = req.method().clone();
        let uri = req.uri().to_string();
        let scheme = req.uri().scheme_str().unwrap_or_default().to_string();

        let task = self.executor.spawn(async move {
            if !allowed {
                anyhow::bail!("联网抓取网址图标已在设置中关闭");
            }
            if method != http_client::http::Method::GET {
                anyhow::bail!("只允许 GET 请求，收到 {method}");
            }
            if scheme != "https" && scheme != "http" {
                anyhow::bail!("只允许 http/https，收到 {scheme:?}");
            }
            fetch_blocking(&uri)
        });

        Box::pin(async move { task.await })
    }
}

/// 从 URI 里取出主机名（小写，不含端口）。
pub fn host_of(uri: &str) -> Option<String> {
    let rest = uri
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(uri);
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit('@').next()?;
    let host = host.split(':').next()?;
    (!host.is_empty()).then(|| host.to_lowercase())
}

/// 重定向后的主机是否仍是原主机（含子域收敛判定）。
///
/// 只接受完全相同的主机名。这比"同一注册域"更严格，但 favicon 本来就该在本站，
/// 宁可放弃一张图标也不要把请求发给第三方（PRD §6 安全隐私）。
pub fn same_host(requested: &str, final_uri: &str) -> bool {
    match (host_of(requested), host_of(final_uri)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// 阻塞抓取并组装成 `http::Response`。
fn fetch_blocking(uri: &str) -> anyhow::Result<Response<AsyncBody>> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(TIMEOUT_SECS)))
        .max_redirects(MAX_REDIRECTS)
        .user_agent(USER_AGENT)
        .build()
        .into();

    let mut response = agent.get(uri).call()?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        anyhow::bail!("{uri} 返回 {status}");
    }
    let final_uri = response.get_uri().to_string();
    if !same_host(uri, &final_uri) {
        anyhow::bail!("{uri} 被重定向到其它主机 {final_uri}，已放弃（只允许直连目标站点）");
    }
    let body = response
        .body_mut()
        .with_config()
        .limit(MAX_BODY_BYTES as u64)
        .read_to_vec()?;

    Ok(http_client::http::Response::builder()
        .status(status)
        .body(AsyncBody::from(body))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_extraction_and_same_host_check() {
        assert_eq!(host_of("https://github.com/favicon.ico").as_deref(), Some("github.com"));
        assert_eq!(host_of("http://Example.COM:8080/x").as_deref(), Some("example.com"));
        assert!(same_host(
            "http://example.com/favicon.ico",
            "https://example.com/favicon.ico"
        ));
        // 跨主机重定向必须被拒（PRD §5.2.3 直连目标站点）
        assert!(!same_host(
            "https://example.com/favicon.ico",
            "https://cdn.other.net/icon.png"
        ));
        assert!(!same_host(
            "https://example.com/favicon.ico",
            "https://sub.example.com/icon.png"
        ));
        assert!(!same_host("not a uri", "also not"));
    }

    #[test]
    fn limits_are_sane() {
        assert!(MAX_BODY_BYTES >= 64 * 1024, "至少要能装下常见 favicon");
        assert!(MAX_BODY_BYTES <= 8 * 1024 * 1024, "上限不能大到能被拖垮");
        assert!(TIMEOUT_SECS > 0 && TIMEOUT_SECS <= 30);
    }

    #[test]
    fn user_agent_carries_version_and_nothing_else() {
        // PRD §6：不上传任何本机数据
        assert!(USER_AGENT.starts_with("Rolan/"));
        assert!(!USER_AGENT.contains(' '), "UA 里不应夹带其它信息：{USER_AGENT}");
    }

    #[test]
    fn enabled_flag_toggles() {
        let flag = AtomicBool::new(false);
        assert!(!flag.load(Ordering::Relaxed));
        FaviconHttpClient::set_enabled(&flag, true);
        assert!(flag.load(Ordering::Relaxed));
        FaviconHttpClient::set_enabled(&flag, false);
        assert!(!flag.load(Ordering::Relaxed));
    }
}
