use std::{fs, path::Path, time::Duration};

use anyhow::{Context as _, Result, anyhow};
use chromiumoxide::{
    Page,
    browser::{Browser, BrowserConfig},
};
use futures::StreamExt as _;

pub(super) fn render(
    html: &str,
    format: &str,
    viewport: (u32, u32),
    capture: impl AsyncFnOnce(&Page) -> Result<Vec<u8>>,
) -> Result<Vec<u8>> {
    // HTML 与浏览器配置都归一次导出所有；启动失败和超时也要收走正文和配置。
    let mut directory = tempfile::Builder::new();
    directory.prefix("velora-export-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        directory.permissions(fs::Permissions::from_mode(0o700));
    }
    let directory = directory.tempdir().context("无法创建导出临时目录")?;
    let path = directory.path().join("document.html");
    fs::write(&path, html).context("无法写入用于导出的临时 HTML")?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("velora-export")
        .build()
        .context("无法启动导出任务")?;
    let outcome = runtime.block_on(async {
        tokio::time::timeout(
            Duration::from_secs(45),
            render_page(&path, directory.path(), viewport, capture),
        )
        .await
        .map_err(|_| anyhow!("等待 Chromium 导出 {format} 超时"))?
    });
    drop(runtime);
    if let Err(error) = directory.close() {
        eprintln!("清理 {format} 导出临时目录失败：{error}");
    }
    outcome
}

async fn render_page(
    html_path: &Path,
    directory: &Path,
    viewport: (u32, u32),
    capture: impl AsyncFnOnce(&Page) -> Result<Vec<u8>>,
) -> Result<Vec<u8>> {
    let config = BrowserConfig::builder()
        .new_headless_mode()
        .window_size(viewport.0, viewport.1)
        .user_data_dir(directory.join("profile"))
        .build()
        .map_err(|error| {
            anyhow!("Chromium 配置失败，请安装浏览器或设置 CHROME 可执行文件路径：{error}")
        })?;
    let (mut browser, mut handler) = Browser::launch(config).await.context(
        "无法启动导出浏览器，请安装 Chrome、Chromium 或 Edge，或设置 CHROME 可执行文件路径",
    )?;
    let handler_task = tokio::spawn(async move { while let Some(Ok(_)) = handler.next().await {} });
    let result = async {
        let url = super::file_url_from_path(html_path)?;
        let page = browser
            .new_page(url.as_str())
            .await
            .context("Chromium 无法打开导出页面")?;
        page.wait_for_navigation()
            .await
            .context("Chromium 未能加载导出页面")?;
        capture(&page).await
    }
    .await;
    if let Err(error) = browser.close().await {
        eprintln!("关闭导出浏览器失败：{error}");
    } else if let Err(error) = browser.wait().await {
        eprintln!("等待导出浏览器退出失败：{error}");
    }
    handler_task.abort();
    result
}

#[cfg(test)]
mod tests {
    #[test]
    fn failed_browser_exports_release_their_temporary_files() {
        let directory = tempfile::tempdir().unwrap();
        // TMP 和 CHROME 只传给子进程，并发运行的正常导出继续使用各自的浏览器。
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "reports_actionable_error_without_chromium",
                "--ignored",
                "--test-threads=1",
            ])
            .env("TMPDIR", directory.path())
            .env("TMP", directory.path())
            .env("TEMP", directory.path())
            .env("CHROME", directory.path())
            .output()
            .unwrap();
        let report = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success(),
            "{report}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(report.contains("render_pdf_reports_actionable_error_without_chromium ... ok"));
        assert!(report.contains("render_png_reports_actionable_error_without_chromium ... ok"));
        let leftovers: Vec<_> = directory
            .path()
            .read_dir()
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert!(
            leftovers.is_empty(),
            "导出失败后残留临时文件：{leftovers:?}"
        );
    }
}
