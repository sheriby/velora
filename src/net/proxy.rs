//! 网络代理随客户端创建时的偏好生效，已开始的请求保留原传输配置。

#[cfg(not(test))]
use gpui::App;
#[cfg(not(test))]
use crate::config::EditorSettings;

/// 偏好里配置的代理地址；空白串按「没设置」处理。
///
/// 只在生产构建里存在：唯一的调用方是 [`reqwest_proxy`]，而它在测试进程里被
/// 整段绕开（见 net/mod.rs 的 `#[cfg(not(test))]`），留着就是测试构建的死代码。
#[cfg(not(test))]
pub(crate) fn configured_url(cx: &App) -> Option<String> {
    let url = EditorSettings::proxy_url(cx);
    let url = url.trim().to_string();
    (!url.is_empty()).then_some(url)
}

/// 给本应用自建的 `reqwest` 客户端用的代理；地址写错时按直连处理并留下可见日志，
/// 不让一次笔误把所有网络功能一起停掉。
#[cfg(not(test))]
pub(crate) fn reqwest_proxy(cx: &App) -> Option<reqwest::Proxy> {
    let url = configured_url(cx)?;
    match reqwest::Proxy::all(&url) {
        Ok(proxy) => Some(proxy),
        Err(error) => {
            eprintln!("代理地址无法解析，已按直连处理：{error}");
            None
        }
    }
}

/// 没有 `cx` 的兜底路径：更新检查跑在后台线程，直接读盘上的配置。
pub(crate) fn reqwest_proxy_from_disk() -> Option<reqwest::Proxy> {
    let url = crate::config::read_app_preferences()
        .ok()
        .map(|preferences| preferences.proxy_url)
        .unwrap_or_default();
    let url = url.trim().to_string();
    if url.is_empty() {
        return None;
    }
    match reqwest::Proxy::all(&url) {
        Ok(proxy) => Some(proxy),
        Err(error) => {
            eprintln!("代理地址无法解析，已按直连处理：{error}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::reqwest_proxy_from_disk;

    /// 盘上写了代理地址，后台线程那条路（更新检查）也要拿得到。
    #[test]
    fn proxy_from_disk_reads_the_configured_address() {
        let root = std::env::temp_dir().join(format!("velora-proxy-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let _config = crate::config::override_test_config_root(&root);
        for address in ["http://127.0.0.1:7890", "socks5://127.0.0.1:1080"] {
            crate::config::update_app_preferences(|preferences| {
                preferences.proxy_url = address.into();
            })
            .expect("写入代理设置");
            assert!(reqwest_proxy_from_disk().is_some(), "应支持代理地址 {address}");
        }

        crate::config::update_app_preferences(|preferences| {
            preferences.proxy_url = "   ".into();
        })
        .expect("清空代理设置");
        assert!(reqwest_proxy_from_disk().is_none(), "空白地址按未设置处理");
        let _ = std::fs::remove_dir_all(root);
    }

}
