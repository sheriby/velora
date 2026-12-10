//! 已发布版本查询和安装包下载。未发布的分支版本不参与升级判断。

use std::fmt;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, bail, ensure};
use reqwest::StatusCode;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};

pub(crate) const RELEASES_URL: &str = "https://github.com/sheriby/velora/releases";
const LATEST_MANIFEST_URL: &str = "https://github.com/sheriby/velora/releases/latest/download/latest.json";
const RELEASES_FEED_URL: &str = "https://github.com/sheriby/velora/releases.atom";
const MAX_UPDATE_METADATA_BYTES: u64 = 2 * 1024 * 1024;
const MAX_PACKAGE_BYTES: u64 = 512 * 1024 * 1024;

mod install;
#[cfg(test)]
pub(crate) use install::prepare_install_plan;
pub(crate) use install::{
    InstallPlan, ensure_no_other_instances, launch_install_helper, prepare_install, take_install_error,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UpdateSource {
    GitHub,
}
impl fmt::Display for UpdateSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("GitHub")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
pub(crate) enum UpdatePlatform {
    MacOsArm64,
    MacOsX64,
    WindowsX64,
}
impl UpdatePlatform {
    pub(crate) fn current() -> Option<Self> {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("macos", "aarch64") => Some(Self::MacOsArm64),
            ("macos", "x86_64") => Some(Self::MacOsX64),
            ("windows", "x86_64") => Some(Self::WindowsX64),
            _ => None,
        }
    }
    #[cfg(test)]
    pub(crate) fn for_install_test() -> Self {
        // 这类测试验证安装交接，不依赖测试机是否提供本机安装器。
        Self::current().unwrap_or(Self::MacOsX64)
    }

    pub(crate) fn manifest_key(self) -> &'static str {
        match self {
            Self::MacOsArm64 => "macos-arm64",
            Self::MacOsX64 => "macos-x64",
            Self::WindowsX64 => "windows-x64",
        }
    }

    pub(crate) fn asset_name(self, version: &Version) -> String {
        let suffix = match self {
            Self::MacOsArm64 => "macos-arm64.pkg",
            Self::MacOsX64 => "macos-x64.pkg",
            Self::WindowsX64 => "windows-x64-setup.exe",
        };
        format!("velora-{version}-{suffix}")
    }
    fn magic(self) -> &'static [u8] {
        match self {
            Self::WindowsX64 => b"MZ",
            _ => b"xar!",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
pub(crate) struct UpdatePackage {
    pub(crate) name: String,
    pub(crate) url: String,
    pub(crate) size: u64,
    pub(crate) digest: Option<String>,
    pub(crate) platform: UpdatePlatform,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UpdateVersionInfo {
    pub(crate) current_version: String,
    pub(crate) latest_version: String,
    pub(crate) source: UpdateSource,
    pub(crate) release_url: String,
    pub(crate) package: Option<UpdatePackage>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UpdateCheckResult {
    UpdateAvailable(UpdateVersionInfo),
    UpToDate(UpdateVersionInfo),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UpdateCheckError {
    Fetch(String),
    ParseVersion(String),
}
impl fmt::Display for UpdateCheckError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fetch(detail) | Self::ParseVersion(detail) => formatter.write_str(detail),
        }
    }
}
impl std::error::Error for UpdateCheckError {}

#[derive(Deserialize)]
struct UpdateManifest {
    #[serde(deserialize_with = "deserialize_version")]
    version: Version,
    pub_date: String,
    #[serde(rename = "notes")]
    _notes: String,
    platforms: std::collections::BTreeMap<String, ManifestPackage>,
}
#[derive(Deserialize)]
struct ManifestPackage {
    url: String,
    size: u64,
    sha256: String,
}

fn deserialize_version<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Version, D::Error> {
    Version::parse(&String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
}

pub(crate) fn check_latest_version_with_options(
    current_version: &str,
    include_prereleases: bool,
) -> Result<UpdateCheckResult, UpdateCheckError> {
    let platform = UpdatePlatform::current()
        .ok_or_else(|| UpdateCheckError::Fetch("当前平台没有可用的在线安装包".into()))?;
    let client = update_client(Duration::from_secs(15))
        .map_err(|error| UpdateCheckError::Fetch(error.to_string()))?;
    check_from_manifests(current_version, include_prereleases, platform, |url| {
        fetch_update_metadata(&client, url)
    })
}

fn fetch_update_metadata(
    client: &reqwest::blocking::Client,
    url: &str,
) -> Result<Option<String>, UpdateCheckError> {
    let response = client.get(url).send().map_err(|error| {
        let detail = if error.is_timeout() {
            "连接 GitHub 超时，请检查网络或代理后重试"
        } else if error.is_redirect() {
            "GitHub 的下载重定向失败"
        } else {
            "无法连接 GitHub，请检查网络或代理后重试"
        };
        UpdateCheckError::Fetch(detail.into())
    })?;
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !response.status().is_success() {
        return Err(UpdateCheckError::Fetch(format!(
            "GitHub 返回 HTTP {}，暂时无法获取更新信息",
            response.status().as_u16()
        )));
    }
    let mut bytes = Vec::new();
    response
        .take(MAX_UPDATE_METADATA_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| UpdateCheckError::Fetch("读取 GitHub 更新信息失败，请稍后重试".into()))?;
    if bytes.len() as u64 > MAX_UPDATE_METADATA_BYTES {
        return Err(UpdateCheckError::Fetch("GitHub 更新信息超过大小限制".into()));
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| UpdateCheckError::Fetch("GitHub 更新信息不是有效的 UTF-8".into()))
}

fn check_from_manifests(
    current_version: &str,
    include_prereleases: bool,
    platform: UpdatePlatform,
    mut fetch: impl FnMut(&str) -> Result<Option<String>, UpdateCheckError>,
) -> Result<UpdateCheckResult, UpdateCheckError> {
    let current = parse_current_version(current_version)?;
    let stable = fetch(LATEST_MANIFEST_URL)?
        .map(|body| parse_manifest(&body))
        .transpose()?;
    if stable.as_ref().is_some_and(|manifest| !manifest.version.pre.is_empty()) {
        return Err(UpdateCheckError::Fetch("正式版清单指向了预发布版本".into()));
    }
    if include_prereleases {
        let feed = fetch(RELEASES_FEED_URL)?
            .ok_or_else(|| UpdateCheckError::Fetch("GitHub 未提供预发布列表".into()))?;
        for version in prerelease_versions(&feed)? {
            if stable.as_ref().is_some_and(|manifest| {
                !version.cmp_precedence(&manifest.version).is_gt()
                    || !version.cmp_precedence(&current).is_gt()
            }) {
                break;
            }
            let url = format!("{RELEASES_URL}/download/v{version}/latest.json");
            // 旧的预发布版没有清单；不回退到 REST API，也不用旧版去覆盖正式版。
            let Some(body) = fetch(&url)? else { continue };
            let manifest = parse_manifest(&body)?;
            if manifest.version != version {
                return Err(UpdateCheckError::Fetch("预发布清单与发布标签的版本不一致".into()));
            }
            return select_manifest(manifest, &current, platform);
        }
    }
    let stable = stable.ok_or_else(|| {
        UpdateCheckError::Fetch("当前正式版尚未提供更新清单，可前往发布页手动下载".into())
    })?;
    select_manifest(stable, &current, platform)
}

fn prerelease_versions(feed: &str) -> Result<Vec<Version>, UpdateCheckError> {
    const ATOM: &str = "http://www.w3.org/2005/Atom";
    let doc = roxmltree::Document::parse(feed)
        .map_err(|error| UpdateCheckError::Fetch(format!("无法读取预发布列表：{error}")))?;
    let root = doc.root_element();
    if !root.has_tag_name((ATOM, "feed")) {
        return Err(UpdateCheckError::Fetch("GitHub 预发布列表格式无效".into()));
    }
    let prefix = format!("{RELEASES_URL}/tag/v");
    let mut versions: Vec<_> = root
        .children()
        .filter(|node| node.has_tag_name((ATOM, "entry")))
        .flat_map(|entry| entry.children())
        .filter(|node| node.has_tag_name((ATOM, "link")) && node.attribute("rel") == Some("alternate"))
        .filter_map(|node| node.attribute("href")?.strip_prefix(&prefix))
        .filter_map(|tag| Version::parse(tag).ok())
        .filter(|version| !version.pre.is_empty())
        .collect();
    versions.sort_unstable_by(|left, right| right.cmp_precedence(left).then_with(|| right.cmp(left)));
    versions.dedup();
    Ok(versions)
}

fn parse_current_version(current: &str) -> Result<Version, UpdateCheckError> {
    Version::parse(current)
        .map_err(|error| UpdateCheckError::ParseVersion(format!("本地版本号无效：{error}")))
}

fn parse_manifest(body: &str) -> Result<UpdateManifest, UpdateCheckError> {
    let manifest: UpdateManifest = serde_json::from_str(body)
        .map_err(|error| UpdateCheckError::Fetch(format!("更新清单格式无效：{error}")))?;
    chrono::DateTime::parse_from_rfc3339(&manifest.pub_date)
        .map_err(|_| UpdateCheckError::Fetch("更新清单的发布时间无效".into()))?;
    Ok(manifest)
}

fn select_manifest(
    mut manifest: UpdateManifest,
    current: &Version,
    platform: UpdatePlatform,
) -> Result<UpdateCheckResult, UpdateCheckError> {
    let version = &manifest.version;
    let mut info = UpdateVersionInfo {
        current_version: current.to_string(),
        latest_version: version.to_string(),
        source: UpdateSource::GitHub,
        release_url: format!("{RELEASES_URL}/tag/v{version}"),
        package: None,
    };
    if !version.cmp_precedence(current).is_gt() {
        return Ok(UpdateCheckResult::UpToDate(info));
    }
    let asset = manifest
        .platforms
        .remove(platform.manifest_key())
        .ok_or_else(|| UpdateCheckError::Fetch("新版本暂时没有适用于当前系统的安装包".into()))?;
    let name = platform.asset_name(version);
    if asset.url != format!("{RELEASES_URL}/download/v{version}/{name}") {
        return Err(UpdateCheckError::Fetch("安装包地址与官方发布标签或当前平台不匹配".into()));
    }
    let package = UpdatePackage {
        name,
        url: asset.url,
        size: asset.size,
        digest: Some(format!("sha256:{}", asset.sha256)),
        platform,
    };
    validate_package(&package).map_err(|error| UpdateCheckError::Fetch(error.to_string()))?;
    info.package = Some(package);
    Ok(UpdateCheckResult::UpdateAvailable(info))
}

#[cfg(test)]
pub(crate) fn select_release(
    body: &str,
    current_version: &str,
    include_prereleases: bool,
    platform: UpdatePlatform,
) -> Result<UpdateCheckResult, UpdateCheckError> {
    let manifest = parse_manifest(body)?;
    if !include_prereleases && !manifest.version.pre.is_empty() {
        return Err(UpdateCheckError::Fetch("正式版清单指向了预发布版本".into()));
    }
    select_manifest(manifest, &parse_current_version(current_version)?, platform)
}

// 测试构建里代理那一步被 cfg 掉，`builder` 不再被改写；mut 只在生产路径需要。
#[cfg_attr(test, allow(unused_mut))]
fn update_client(timeout: Duration) -> anyhow::Result<reqwest::blocking::Client> {
    let mut builder = reqwest::blocking::Client::builder();
    // 后台线程拿不到 `cx`，代理直接读盘上的那份设置。测试里直连：同进程并发跑的
    // 用例可能刚把代理写进配置，套上去会让本地假服务器请求一路超时。
    #[cfg(not(test))]
    if let Some(proxy) = crate::net::proxy::reqwest_proxy_from_disk() {
        builder = builder.proxy(proxy);
    }
    builder
        .connect_timeout(Duration::from_secs(5))
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.url().scheme() != "https" {
                attempt.error("更新请求禁止跳转到非 HTTPS 地址")
            } else if attempt.previous().len() >= 10 {
                attempt.error("更新请求跳转次数过多")
            } else {
                attempt.follow()
            }
        }))
        .user_agent(concat!("Velora/", env!("CARGO_PKG_VERSION")))
        .build()
        .context("创建更新连接失败")
}
fn validate_package(package: &UpdatePackage) -> anyhow::Result<()> {
    let url = reqwest::Url::parse(&package.url)?;
    ensure!(
        url.scheme() == "https"
            && url.host_str() == Some("github.com")
            && package.url.starts_with(&format!("{RELEASES_URL}/download/"))
            && url.username().is_empty()
            && url.password().is_none(),
        "安装包地址不属于 Velora 官方发布"
    );
    ensure!(
        package.size > 0 && package.size <= MAX_PACKAGE_BYTES,
        "安装包大小无效"
    );
    ensure!(
        Path::new(&package.name)
            .file_name()
            .is_some_and(|name| name == package.name.as_str()),
        "安装包名称无效"
    );
    if let Some(digest) = &package.digest {
        let checksum = digest
            .strip_prefix("sha256:")
            .context("不支持的安装包校验类型")?;
        ensure!(
            checksum.len() == 64 && checksum.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "安装包校验值无效"
        );
    }
    Ok(())
}

pub(crate) fn updates_dir() -> anyhow::Result<PathBuf> {
    Ok(crate::config::VeloraConfigDirs::from_system()?
        .app_config_file()
        .with_file_name("updates"))
}
pub(crate) fn download_package(
    package: &UpdatePackage,
    cancelled: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> anyhow::Result<PathBuf> {
    validate_package(package)?;
    ensure!(package.digest.is_some(), "发布版本缺少安装包校验信息");
    let directory = updates_dir()?.join(uuid::Uuid::new_v4().to_string());
    fs::create_dir_all(&directory)?;
    let target = directory.join(&package.name);
    let partial = target.with_extension("part");
    let result = (|| {
        let response = update_client(Duration::from_secs(600))?
            .get(&package.url)
            .send()?
            .error_for_status()?;
        let mut file = fs::File::create(&partial)?;
        receive_package(response, package, &mut file, cancelled, &mut progress)?;
        crate::config::sync_file_for_durability(&file)?;
        fs::rename(&partial, &target)?;
        Ok(target)
    })();
    if result.is_err() {
        if let Err(error) = fs::remove_dir_all(&directory) {
            eprintln!("清理更新下载失败：{error}");
        }
    }
    result
}
pub(crate) fn receive_package(
    mut reader: impl Read,
    package: &UpdatePackage,
    writer: &mut impl Write,
    cancelled: &AtomicBool,
    progress: &mut impl FnMut(u64),
) -> anyhow::Result<()> {
    let mut bytes = [0u8; 65536];
    let mut total = 0u64;
    let mut checksum = Sha256::new();
    let mut magic = Vec::new();
    loop {
        if cancelled.load(Ordering::Relaxed) {
            bail!("更新下载已取消");
        }
        let count = reader.read(&mut bytes)?;
        if count == 0 {
            break;
        }
        total += count as u64;
        ensure!(
            total <= package.size && total <= MAX_PACKAGE_BYTES,
            "安装包超过声明的大小"
        );
        if magic.len() < 4 {
            magic.extend(bytes.iter().take(count.min(4 - magic.len())));
        }
        checksum.update(&bytes[..count]);
        writer.write_all(&bytes[..count])?;
        progress(total);
    }
    ensure!(total == package.size, "安装包下载不完整");
    ensure!(
        magic.starts_with(package.platform.magic()),
        "安装包格式无效"
    );
    let actual = data_encoding::HEXLOWER.encode(&checksum.finalize());
    let expected = package
        .digest
        .as_ref()
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .context("发布版本缺少安装包校验信息")?;
    ensure!(actual.eq_ignore_ascii_case(expected), "安装包校验失败");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn static_manifest_selects_verified_installer() {
        let body = serde_json::json!({
            "version": "0.2.5",
            "pub_date": "2026-10-10T00:00:00Z",
            "notes": "更新说明",
            "platforms": {"macos-arm64": {
                "url": format!("{RELEASES_URL}/download/v0.2.5/velora-0.2.5-macos-arm64.pkg"),
                "size": 8, "sha256": "a".repeat(64)
            }}
        });
        let result = select_release(&body.to_string(), "0.2.4", false, UpdatePlatform::MacOsArm64);
        assert!(
            matches!(&result, Ok(UpdateCheckResult::UpdateAvailable(info))
                if info.package.as_ref().is_some_and(|package| package.digest == Some(format!("sha256:{}", "a".repeat(64))))),
            "{result:?}"
        );
    }

    fn manifest(version: &str, platform: UpdatePlatform) -> serde_json::Value {
        let version = Version::parse(version).unwrap();
        let name = platform.asset_name(&version);
        serde_json::json!({
            "version": version.to_string(), "pub_date": "2026-10-10T00:00:00Z", "notes": "",
            "platforms": {(platform.manifest_key()): {
                "url": format!("{RELEASES_URL}/download/v{version}/{name}"),
                "size": 8, "sha256": "a".repeat(64),
            }}
        })
    }

    fn feed(versions: &[&str]) -> String {
        let entries: String = versions.iter().map(|version| format!(
            r#"<entry><link rel="alternate" href="{RELEASES_URL}/tag/v{version}"/></entry>"#
        )).collect();
        format!(r#"<feed xmlns="http://www.w3.org/2005/Atom">{entries}</feed>"#)
    }

    #[test]
    fn stable_channel_reads_only_the_fixed_manifest() {
        let platform = UpdatePlatform::MacOsArm64;
        let result = check_from_manifests("0.2.4", false, platform, |url| {
            assert_eq!(url, LATEST_MANIFEST_URL);
            Ok(Some(manifest("0.2.5", platform).to_string()))
        }).unwrap();
        assert!(matches!(result, UpdateCheckResult::UpdateAvailable(info) if info.latest_version == "0.2.5"));
    }

    #[test]
    fn beta_channel_uses_highest_published_prerelease_manifest() {
        let platform = UpdatePlatform::MacOsArm64;
        let result = check_from_manifests("0.2.4", true, platform, |url| {
            Ok(match url {
                LATEST_MANIFEST_URL => Some(manifest("0.2.5", platform).to_string()),
                RELEASES_FEED_URL => Some(feed(&["0.3.0-beta.2", "0.3.0-beta.10", "0.2.4", "0.2.5-rc.1"])),
                "https://github.com/sheriby/velora/releases/download/v0.3.0-beta.10/latest.json" => None,
                "https://github.com/sheriby/velora/releases/download/v0.3.0-beta.2/latest.json" =>
                    Some(manifest("0.3.0-beta.2", platform).to_string()),
                _ => panic!("不应访问 {url}"),
            })
        }).unwrap();
        assert!(matches!(result, UpdateCheckResult::UpdateAvailable(info) if info.latest_version == "0.3.0-beta.2"));
    }

    #[test]
    fn beta_channel_works_before_the_first_stable_manifest() {
        let platform = UpdatePlatform::WindowsX64;
        let result = check_from_manifests("0.3.0-beta.1", true, platform, |url| {
            Ok(match url {
                LATEST_MANIFEST_URL => None,
                RELEASES_FEED_URL => Some(feed(&["0.3.0-beta.1"])),
                "https://github.com/sheriby/velora/releases/download/v0.3.0-beta.1/latest.json" =>
                    Some(manifest("0.3.0-beta.1", platform).to_string()),
                _ => panic!("不应访问 {url}"),
            })
        }).unwrap();
        assert!(matches!(result, UpdateCheckResult::UpToDate(info) if info.latest_version == "0.3.0-beta.1"));
    }

    #[test]
    fn beta_channel_keeps_stable_when_prerelease_is_older() {
        let platform = UpdatePlatform::MacOsArm64;
        let result = check_from_manifests("0.2.4", true, platform, |url| {
            Ok(match url {
                LATEST_MANIFEST_URL => Some(manifest("0.3.0", platform).to_string()),
                RELEASES_FEED_URL => Some(feed(&["0.3.0-beta.1"])),
                _ => panic!("不应访问 {url}"),
            })
        }).unwrap();
        assert!(matches!(result, UpdateCheckResult::UpdateAvailable(info) if info.latest_version == "0.3.0"));
    }

    #[test]
    fn unexpected_http_status_has_a_clear_update_error() {
        use std::io::{BufRead as _, BufReader};
        use std::net::TcpListener;

        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/latest.json", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < deadline =>
                    {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("模拟更新服务未收到请求：{error}"),
                }
            };
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap() != 0 && line != "\r\n" {
                line.clear();
            }
            stream
                .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .unwrap();
        });
        let client = reqwest::blocking::Client::builder()
            .no_proxy().timeout(Duration::from_secs(5)).build().unwrap();
        let error = fetch_update_metadata(&client, &url).unwrap_err();
        server.join().unwrap();
        assert!(error.to_string().contains("GitHub 返回 HTTP 403"));
    }

    #[test]
    fn stable_channel_rejects_missing_or_prerelease_manifest() {
        let platform = UpdatePlatform::WindowsX64;
        for body in [None, Some(manifest("0.3.0-beta.1", platform).to_string())] {
            let result = check_from_manifests("0.2.5", false, platform, |_| Ok(body.clone()));
            assert!(matches!(result, Err(UpdateCheckError::Fetch(_))));
        }
    }

    #[test]
    fn installer_selection_matches_each_supported_architecture() {
        for platform in [
            UpdatePlatform::MacOsArm64,
            UpdatePlatform::MacOsX64,
            UpdatePlatform::WindowsX64,
        ] {
            let body = manifest("0.2.5", platform).to_string();
            let UpdateCheckResult::UpdateAvailable(info) =
                select_release(&body, "0.2.4", false, platform).unwrap()
            else {
                panic!("应提示更新");
            };
            let package = info.package.unwrap();
            assert_eq!(package.platform, platform);
            assert_eq!(package.name, platform.asset_name(&Version::parse("0.2.5").unwrap()));
        }
    }

    #[test]
    fn manifest_refuses_invalid_installers() {
        let platform = UpdatePlatform::MacOsX64;
        let original = manifest("0.2.5", platform);
        let mut invalid_url = original.clone();
        invalid_url["platforms"]["macos-x64"]["url"] =
            "https://api.github.com/repos/sheriby/velora/releases/assets/123".into();
        let mut wrong_tag = original.clone();
        wrong_tag["platforms"]["macos-x64"]["url"] =
            format!("{RELEASES_URL}/download/v0.2.4/velora-0.2.5-macos-x64.pkg").into();
        let mut malformed_hash = original.clone();
        malformed_hash["platforms"]["macos-x64"]["sha256"] = "no digest".into();
        let mut zero_size = original.clone();
        zero_size["platforms"]["macos-x64"]["size"] = 0.into();
        let mut invalid_date = original.clone();
        invalid_date["pub_date"] = "tomorrow".into();
        for case in [invalid_url, wrong_tag, malformed_hash, zero_size, invalid_date] {
            assert!(select_release(&case.to_string(), "0.2.4", false, platform).is_err(), "{case}");
        }
        assert!(select_release(&original.to_string(), "0.2.4", false, UpdatePlatform::MacOsArm64).is_err());
    }

    #[test]
    fn current_or_newer_build_does_not_require_an_installer() {
        let body = manifest("0.2.4", UpdatePlatform::MacOsArm64).to_string();
        for current in ["0.2.4", "0.2.4+custom", "0.2.5"] {
            assert!(matches!(
                select_release(&body, current, false, UpdatePlatform::WindowsX64),
                Ok(UpdateCheckResult::UpToDate(_))
            ));
        }
    }
    #[test]
    fn verified_download_rejects_corruption_wrong_format_and_truncation() {
        let bytes = b"xar!test";
        let package = UpdatePackage {
            name: "velora.pkg".into(),
            url: format!("{RELEASES_URL}/download/v0.2.5/velora.pkg"),
            size: 8,
            digest: Some("sha256:0f1fd6a4a69393cd1fe365b9d0d26a6301ca934c64a2da523815b7c330e8d7df".into()),
            platform: UpdatePlatform::MacOsArm64,
        };
        let cancelled = AtomicBool::new(false);
        assert!(
            receive_package(
                std::io::Cursor::new(bytes),
                &package,
                &mut Vec::new(),
                &cancelled,
                &mut |_| {}
            )
            .is_ok()
        );
        for source in [
            b"xar!bad!".as_slice(),
            b"notapkg!".as_slice(),
            b"xar!".as_slice(),
        ] {
            assert!(
                receive_package(
                    std::io::Cursor::new(source),
                    &package,
                    &mut Vec::new(),
                    &cancelled,
                    &mut |_| {}
                )
                .is_err()
            );
        }
        cancelled.store(true, Ordering::Relaxed);
        assert!(
            receive_package(
                std::io::Cursor::new(bytes),
                &package,
                &mut Vec::new(),
                &cancelled,
                &mut |_| {}
            )
            .is_err()
        );
    }
    #[test]
    fn installer_download_refuses_unofficial_hosts() {
        let mut package = UpdatePackage {
            name: "velora.pkg".into(),
            url: "https://example.com/velora.pkg".into(),
            size: 8,
            digest: None,
            platform: UpdatePlatform::MacOsArm64,
        };
        assert!(validate_package(&package).is_err());
        package.url = "http://github.com/sheriby/velora/releases/download/v0.2.5/velora.pkg".into();
        assert!(validate_package(&package).is_err());
    }
}
