//! HTTP client integration used by remote image loading.

pub(crate) mod update;

use std::io;
use std::str::FromStr;
use std::sync::Arc;

use futures::AsyncReadExt;
use futures::FutureExt;
use gpui::App;
use gpui::http_client::{self, AsyncBody, HttpClient};
use reqwest::header::{
    ACCEPT, ACCEPT_LANGUAGE, CACHE_CONTROL, HeaderMap, HeaderValue, PRAGMA, USER_AGENT,
};

const DEFAULT_IMAGE_ACCEPT: &str =
    "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8";
const DEFAULT_ACCEPT_LANGUAGE: &str = "zh-CN,zh;q=0.9,en-US;q=0.8,en;q=0.7";
const DEFAULT_CACHE_CONTROL: &str = "no-cache";
pub(crate) const MAX_IMAGE_BYTES: usize = 50 * 1024 * 1024;

enum ImageClientStatus {
    Ready,
    Unavailable(String),
}

impl gpui::Global for ImageClientStatus {}

pub(crate) fn http_client_install_error(cx: &App) -> Option<&str> {
    match cx.try_global::<ImageClientStatus>()? {
        ImageClientStatus::Ready => None,
        ImageClientStatus::Unavailable(error) => Some(error),
    }
}

pub(crate) fn install_http_client(cx: &mut App) {
    #[cfg(not(test))]
    let proxy = proxy::reqwest_proxy(cx);
    #[cfg(test)]
    let proxy = None;
    let client = ReqwestTransportHttpClient::new(
        proxy,
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/147.0.0.0 Safari/537.36",
    );
    finish_http_client_install(
        client.map(|client| Arc::new(client) as Arc<dyn HttpClient>),
        cx,
    );
}

fn finish_http_client_install(client: anyhow::Result<Arc<dyn HttpClient>>, cx: &mut App) {
    match client {
        Ok(client) => {
            cx.set_http_client(client);
            cx.set_global(ImageClientStatus::Ready);
            crate::components::document_image::retry_failed_remote_images(cx);
        }
        Err(error) => {
            // 改代理时可能装配失败。旧客户端仍可用时，单图失败不能误报成整篇断网。
            if !matches!(
                cx.try_global::<ImageClientStatus>(),
                Some(ImageClientStatus::Ready)
            ) {
                cx.set_global(ImageClientStatus::Unavailable(error.to_string()));
            }
            eprintln!("无法安装远程图片客户端：{error}");
        }
    }
}

pub(crate) mod proxy;

/// 远程图片源归一：协议相对写法 `//host/x` 按 https 补全；http(s) 原样返回。
/// `data:` 由调用方自己判断能否承载图片（见 `resolve_image_source`）。
pub(crate) fn remote_image_uri(source: &str) -> Option<String> {
    if let Some(rest) = source.strip_prefix("//")
        && !rest.is_empty()
        && !rest.starts_with('/')
    {
        return Some(format!("https:{source}"));
    }
    http_client::Uri::from_str(source)
        .ok()
        .and_then(|uri| uri.scheme_str().map(str::to_owned))
        .is_some_and(|scheme| scheme == "http" || scheme == "https")
        .then(|| source.to_string())
}

struct ReqwestTransportHttpClient {
    client: reqwest::blocking::Client,
    user_agent: HeaderValue,
    default_headers: HeaderMap,
    runtime: Arc<tokio::runtime::Runtime>,
    requests: Arc<tokio::sync::Semaphore>,
    max_response_bytes: usize,
}

struct ImageRequestCancellation(tokio::task::AbortHandle);

impl Drop for ImageRequestCancellation {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl ReqwestTransportHttpClient {
    fn new(proxy: Option<reqwest::Proxy>, user_agent: &str) -> anyhow::Result<Self> {
        let default_headers = default_image_request_headers(user_agent)?;
        let (max_response_bytes, timeout) = (MAX_IMAGE_BYTES, std::time::Duration::from_secs(30));
        #[cfg(test)]
        let (max_response_bytes, timeout) = tests::REQUEST_LIMITS.with(|limits| limits.get()).unwrap_or((max_response_bytes, timeout));
        let mut builder = reqwest::blocking::Client::builder();
        // 代理只在安装这个客户端时取一次：设置改了就重建客户端。
        if let Some(proxy) = proxy {
            builder = builder.proxy(proxy);
        }
        // mock server 在 127.0.0.1 上：reqwest 默认按系统代理转发，本地请求必须直连。
        #[cfg(test)]
        let builder = builder.no_proxy();
        let client = builder
            .redirect(reqwest::redirect::Policy::limited(10))
            .connect_timeout(std::time::Duration::from_secs(5))
            .timeout(timeout)
            .user_agent(user_agent)
            .default_headers(default_headers.clone())
            .build()?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1).max_blocking_threads(8).enable_all().build()?;
        Ok(Self {
            client,
            user_agent: HeaderValue::from_str(user_agent)?,
            default_headers,
            runtime: Arc::new(runtime),
            requests: Arc::new(tokio::sync::Semaphore::new(128)),
            max_response_bytes,
        })
    }

    fn execute_request(
        client: reqwest::blocking::Client,
        default_headers: HeaderMap,
        request: http_client::Request<AsyncBody>,
        max_response_bytes: usize,
    ) -> anyhow::Result<http_client::Response<AsyncBody>> {
        let (parts, mut body) = request.into_parts();
        let method = reqwest::Method::from_bytes(parts.method.as_str().as_bytes())?;
        let url = parts.uri.to_string();
        let body_bytes = futures::executor::block_on(async move {
            let mut bytes = Vec::new();
            body.read_to_end(&mut bytes).await?;
            Ok::<Vec<u8>, io::Error>(bytes)
        })?;

        let mut builder = apply_missing_default_headers(
            client.request(method, url),
            &parts.headers,
            &default_headers,
        );
        if !body_bytes.is_empty() {
            builder = builder.body(body_bytes);
        }

        let response = builder.send()?;
        let status = response.status();
        let version = response.version();
        let headers = response.headers().clone();
        if response.content_length().is_some_and(|length| length > max_response_bytes as u64) {
            anyhow::bail!("图片响应超过字节上限");
        }
        let mut bytes = Vec::new();
        let mut limited_response = std::io::Read::take(response, max_response_bytes as u64 + 1);
        std::io::Read::read_to_end(&mut limited_response, &mut bytes)?;
        if bytes.len() > max_response_bytes {
            anyhow::bail!("图片响应超过字节上限");
        }

        let mut response_builder = http_client::Response::builder()
            .status(status)
            .version(version);
        for (name, value) in &headers {
            response_builder = response_builder.header(name, value);
        }
        Ok(response_builder.body(AsyncBody::from(bytes))?)
    }
}

fn default_image_request_headers(user_agent: &str) -> anyhow::Result<HeaderMap> {
    let mut headers = HeaderMap::new();
    headers.insert(USER_AGENT, HeaderValue::from_str(user_agent)?);
    headers.insert(ACCEPT, HeaderValue::from_static(DEFAULT_IMAGE_ACCEPT));
    headers.insert(
        ACCEPT_LANGUAGE,
        HeaderValue::from_static(DEFAULT_ACCEPT_LANGUAGE),
    );
    headers.insert(
        CACHE_CONTROL,
        HeaderValue::from_static(DEFAULT_CACHE_CONTROL),
    );
    headers.insert(PRAGMA, HeaderValue::from_static(DEFAULT_CACHE_CONTROL));
    Ok(headers)
}

fn apply_missing_default_headers(
    builder: reqwest::blocking::RequestBuilder,
    request_headers: &HeaderMap,
    default_headers: &HeaderMap,
) -> reqwest::blocking::RequestBuilder {
    let mut headers = request_headers.clone();
    for (name, value) in default_headers {
        if !headers.contains_key(name) {
            headers.insert(name.clone(), value.clone());
        }
    }
    builder.headers(headers)
}

impl HttpClient for ReqwestTransportHttpClient {
    fn user_agent(&self) -> Option<&HeaderValue> {
        Some(&self.user_agent)
    }

    fn send(
        &self,
        request: http_client::Request<AsyncBody>,
    ) -> futures::future::BoxFuture<'static, anyhow::Result<http_client::Response<AsyncBody>>> {
        let client = self.client.clone();
        let default_headers = self.default_headers.clone();
        let max_response_bytes = self.max_response_bytes;
        let permit = match self.requests.clone().try_acquire_owned() {
            Ok(permit) => permit,
            Err(_) => return futures::future::ready(Err(anyhow::anyhow!("图片请求队列已满"))).boxed(),
        };
        let task = self.runtime.spawn_blocking(move || {
            let _permit = permit;
            Self::execute_request(client, default_headers, request, max_response_bytes)
        });
        let cancellation = ImageRequestCancellation(task.abort_handle());
        async move {
            let _cancellation = cancellation;
            task.await.map_err(|error| anyhow::anyhow!("图片请求任务失败：{error}"))?
        }
        .boxed()
    }

    fn proxy(&self) -> Option<&http_client::Url> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DEFAULT_ACCEPT_LANGUAGE, DEFAULT_CACHE_CONTROL, DEFAULT_IMAGE_ACCEPT,
        apply_missing_default_headers, default_image_request_headers, remote_image_uri,
    };
    use reqwest::header::{
        ACCEPT, ACCEPT_ENCODING, ACCEPT_LANGUAGE, CACHE_CONTROL, CONNECTION, CONTENT_LENGTH, HOST,
        HeaderMap, HeaderValue, PRAGMA, USER_AGENT,
    };

    const TEST_USER_AGENT: &str = "VeloraTest/1.0";

    std::thread_local! {
        pub(super) static REQUEST_LIMITS: std::cell::Cell<Option<(usize, std::time::Duration)>> = const { std::cell::Cell::new(None) };
    }

    fn test_transport(limit: usize, timeout: std::time::Duration) -> super::ReqwestTransportHttpClient {
        REQUEST_LIMITS.with(|limits| limits.set(Some((limit, timeout))));
        let client = super::ReqwestTransportHttpClient::new(None, TEST_USER_AGENT).unwrap();
        REQUEST_LIMITS.with(|limits| limits.set(None));
        client
    }

    /// 等 mock client 连上来，但要限期：客户端没连到本机时阻塞的 `accept()` 会让
    /// `join()` 无限等下去。
    fn accept_mock_connection(listener: &std::net::TcpListener) -> std::net::TcpStream {
        listener.set_nonblocking(true).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            match listener.accept() {
                Ok((socket, _)) => {
                    socket.set_nonblocking(false).unwrap();
                    socket.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
                    return socket;
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "mock server 10s 内没等到连接：客户端没连到 127.0.0.1"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(error) => panic!("mock server accept 失败：{error}"),
            }
        }
    }

    fn image_request(url: &str) -> gpui::http_client::Request<gpui::http_client::AsyncBody> {
        gpui::http_client::Request::builder().uri(url).body(gpui::http_client::AsyncBody::empty()).unwrap()
    }

    #[test]
    fn review_remote_image_body_is_bounded_with_and_without_content_length() {
        use gpui::http_client::HttpClient;
        use std::io::{Read, Write};
        for chunked in [false, true] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/image.png", listener.local_addr().unwrap());
            let server = std::thread::spawn(move || {
                let mut socket = accept_mock_connection(&listener);
                let mut request = [0; 4096]; socket.read(&mut request).unwrap();
                let payload = "x".repeat(1025);
                let response = if chunked {
                    format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n401\r\n{payload}\r\n0\r\n\r\n")
                } else {
                    format!("HTTP/1.1 200 OK\r\nContent-Length: 1025\r\nConnection: close\r\n\r\n{payload}")
                };
                if let Err(error) = socket.write_all(response.as_bytes()) {
                    assert!(matches!(error.kind(), std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset));
                }
            });
            let client = test_transport(1024, std::time::Duration::from_secs(5));
            let result = futures::executor::block_on(client.send(image_request(&url)));
            server.join().unwrap();
            assert!(result.is_err(), "超限响应应当拒绝：chunked={chunked}");
        }
    }

    #[test]
    fn review_remote_image_stalled_response_returns_timeout_error() {
        use gpui::http_client::HttpClient;
        use std::io::Read;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/image.png", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let mut socket = accept_mock_connection(&listener);
            let mut request = [0; 4096]; socket.read(&mut request).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(400));
        });
        let client = test_transport(1024, std::time::Duration::from_millis(50));
        let result = futures::executor::block_on(client.send(image_request(&url)));
        server.join().unwrap();
        let error = result.err().expect("停滞响应应失败");
        assert!(error.downcast_ref::<reqwest::Error>().is_some_and(reqwest::Error::is_timeout), "{error}");
    }

    #[test]
    fn default_image_headers_include_browser_like_fetch_context() {
        let headers = default_image_request_headers(TEST_USER_AGENT).expect("headers");

        assert_eq!(headers.get(USER_AGENT).unwrap(), TEST_USER_AGENT);
        assert_eq!(headers.get(ACCEPT).unwrap(), DEFAULT_IMAGE_ACCEPT);
        assert_eq!(
            headers.get(ACCEPT_LANGUAGE).unwrap(),
            DEFAULT_ACCEPT_LANGUAGE
        );
        assert_eq!(headers.get(CACHE_CONTROL).unwrap(), DEFAULT_CACHE_CONTROL);
        assert_eq!(headers.get(PRAGMA).unwrap(), DEFAULT_CACHE_CONTROL);
    }

    #[test]
    fn default_image_headers_leave_transport_managed_headers_unset() {
        let headers = default_image_request_headers(TEST_USER_AGENT).expect("headers");

        assert!(!headers.contains_key(ACCEPT_ENCODING));
        assert!(!headers.contains_key(CONNECTION));
        assert!(!headers.contains_key(CONTENT_LENGTH));
        assert!(!headers.contains_key(HOST));
    }

    #[test]
    fn explicit_request_headers_override_default_image_headers() {
        let defaults = default_image_request_headers(TEST_USER_AGENT).expect("headers");
        let mut request_headers = HeaderMap::new();
        request_headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
        request_headers.insert(ACCEPT_LANGUAGE, HeaderValue::from_static("en-GB"));

        let request = apply_missing_default_headers(
            reqwest::blocking::Client::new().get("https://example.com/image.png"),
            &request_headers,
            &defaults,
        )
        .build()
        .expect("request should build");
        let headers = request.headers();

        assert_eq!(headers.get(ACCEPT).unwrap(), "application/json");
        assert_eq!(headers.get(ACCEPT_LANGUAGE).unwrap(), "en-GB");
        assert_eq!(headers.get(USER_AGENT).unwrap(), TEST_USER_AGENT);
        assert_eq!(headers.get(CACHE_CONTROL).unwrap(), DEFAULT_CACHE_CONTROL);
        assert_eq!(headers.get(PRAGMA).unwrap(), DEFAULT_CACHE_CONTROL);
    }

    #[test]
    fn detects_remote_http_sources() {
        assert!(remote_image_uri("https://example.com/image.png").is_some());
        assert!(remote_image_uri("http://example.com/image.gif").is_some());
        assert!(remote_image_uri("./image.png").is_none());
        assert!(remote_image_uri("images/photo.jpg").is_none());
    }
}

#[cfg(test)]
mod install_visibility_tests {
    use super::{finish_http_client_install, http_client_install_error};
    use crate::components::document_image::{decoded_document_image, document_image};
    use gpui::http_client::{FakeHttpClient, Response};
    use gpui::{
        Context, IntoElement, ParentElement, Render, Resource, TestAppContext, Window, div,
    };
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[gpui::test]
    fn client_install_errors_are_local_to_each_app(
        first: &mut TestAppContext,
        second: &mut TestAppContext,
    ) {
        first.update(|cx| {
            finish_http_client_install(Err(anyhow::anyhow!("初装失败")), cx);
            assert_eq!(http_client_install_error(cx), Some("初装失败"));
        });
        second.update(|cx| assert_eq!(http_client_install_error(cx), None));
    }

    #[gpui::test]
    fn client_install_success_clears_prior_errors(cx: &mut TestAppContext) {
        cx.update(|cx| {
            finish_http_client_install(Err(anyhow::anyhow!("初装失败")), cx);
            assert_eq!(http_client_install_error(cx), Some("初装失败"));
            finish_http_client_install(Ok(FakeHttpClient::with_404_response()), cx);
            assert_eq!(http_client_install_error(cx), None);
        });
    }

    #[gpui::test]
    fn failed_client_reinstall_preserves_working_client(cx: &mut TestAppContext) {
        cx.update(|cx| {
            finish_http_client_install(Ok(FakeHttpClient::with_404_response()), cx);
            let original = cx.http_client();
            finish_http_client_install(Err(anyhow::anyhow!("重装失败")), cx);
            assert!(Arc::ptr_eq(&cx.http_client(), &original));
            assert_eq!(http_client_install_error(cx), None);
        });
    }

    const PICTURE: &str = "https://example.test/picture.svg";
    const SVG: &str =
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><circle r="4"/></svg>"#;

    struct Picture;

    impl Render for Picture {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().child(document_image(PICTURE))
        }
    }

    #[gpui::test]
    fn client_change_retries_a_failed_picture_once_across_windows(cx: &mut TestAppContext) {
        let resource = Resource::Uri(PICTURE.into());
        let mut other_app = cx.clone();
        let (_first, first) = cx.add_window_view(|_, _| Picture);
        let (_second, second) = other_app.add_window_view(|_, _| Picture);
        for view in [&mut *first, &mut *second] {
            view.update(|window, cx| window.draw(cx).clear(cx));
            view.run_until_parked();
            view.update(|_, cx| assert!(decoded_document_image(&resource, cx).is_none()));
        }

        // 测试应用默认返回 404，两窗口共享的失败结果应当只由新客户端重试一次。
        for status in [404u16, 200] {
            let attempts = Arc::new(AtomicUsize::new(0));
            let client = FakeHttpClient::create({
                let attempts = attempts.clone();
                move |_| {
                    attempts.fetch_add(1, Ordering::Relaxed);
                    async move { Ok(Response::builder().status(status).body(SVG.into())?) }
                }
            });
            first.update(|_, cx| finish_http_client_install(Ok(client), cx));
            for view in [&mut *first, &mut *second] {
                view.update(|window, cx| window.draw(cx).clear(cx));
                view.run_until_parked();
                view.update(|_, cx| {
                    assert_eq!(
                        decoded_document_image(&resource, cx).is_some(),
                        status == 200
                    )
                });
            }
            assert_eq!(attempts.load(Ordering::Relaxed), 1);
        }

        // 再次切换代理不应清理已加载的图片。
        first.update(|_, cx| {
            finish_http_client_install(Ok(FakeHttpClient::with_404_response()), cx)
        });
        first.update(|window, cx| window.draw(cx).clear(cx));
        first.run_until_parked();
        first.update(|_, cx| assert!(decoded_document_image(&resource, cx).is_some()));
    }

    #[gpui::test]
    fn client_change_retries_a_late_failure_without_restarting_pending_requests(
        cx: &mut TestAppContext,
    ) {
        let (release, pending) = futures::channel::oneshot::channel::<()>();
        let pending = std::sync::Mutex::new(Some(pending));
        let original = FakeHttpClient::create(move |_| {
            let pending = pending.lock().unwrap().take().unwrap();
            async move {
                pending.await?;
                anyhow::bail!("旧请求失败")
            }
        });
        cx.update(|cx| finish_http_client_install(Ok(original), cx));
        let (_owner, view) = cx.add_window_view(|_, _| Picture);
        view.update(|window, cx| window.draw(cx).clear(cx));
        view.run_until_parked();
        let replacement = FakeHttpClient::create(|_| async { Ok(Response::new(SVG.into())) });
        view.update(|_, cx| finish_http_client_install(Ok(replacement), cx));
        view.update(|window, cx| window.draw(cx).clear(cx));
        view.run_until_parked();
        let resource = Resource::Uri(PICTURE.into());
        view.update(|_, cx| assert!(decoded_document_image(&resource, cx).is_none()));
        release.send(()).expect("切换代理时旧请求应仍在执行");
        view.run_until_parked();
        view.update(|window, cx| window.draw(cx).clear(cx));
        view.run_until_parked();
        view.update(|_, cx| assert!(decoded_document_image(&resource, cx).is_some()));
    }
}
