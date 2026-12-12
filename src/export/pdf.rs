//! PDF generation through a local Chromium-compatible browser.
//!
//! The browser HTML export is the source of truth for visual PDF fidelity. This
//! module writes that HTML to a temporary file, opens it in headless Chromium,
//! and asks DevTools to print the page to PDF.

use std::path::Path;

use anyhow::Context as _;
use chromiumoxide::cdp::browser_protocol::page::PrintToPdfParams;

use crate::export::{browser, html::render_chromium_pdf_html_with_base_dir};
use crate::theme::Theme;

const CHROMIUM_VIEWPORT_WIDTH: u32 = 1280;
const CHROMIUM_VIEWPORT_HEIGHT: u32 = 1600;

/// Renders themed PDF bytes from Markdown through the local Chromium print engine.
pub(crate) fn render_pdf(
    markdown: &str,
    theme: &Theme,
    title: &str,
    base_path: Option<&Path>,
    critic_markup: bool,
) -> anyhow::Result<Vec<u8>> {
    let html = render_chromium_pdf_html_with_base_dir(markdown, theme, title, base_path, critic_markup);
    render_pdf_from_html(&html)
}

/// Renders PDF bytes from a prepared HTML document (roadmap F4 打印路径).
pub(crate) fn render_pdf_from_html(html: &str) -> anyhow::Result<Vec<u8>> {
    browser::render(html, "PDF", (CHROMIUM_VIEWPORT_WIDTH, CHROMIUM_VIEWPORT_HEIGHT), async |page| {
        page.pdf(chromium_pdf_params()).await.context("Chromium 无法生成 PDF")
    })
}

fn chromium_pdf_params() -> PrintToPdfParams {
    let mut params = PrintToPdfParams::default();
    params.print_background = Some(true);
    params.prefer_css_page_size = Some(true);
    params.paper_width = Some(8.27);
    params.paper_height = Some(11.69);
    params.margin_top = Some(0.0);
    params.margin_bottom = Some(0.0);
    params.margin_left = Some(0.0);
    params.margin_right = Some(0.0);
    params
}

#[cfg(test)]
mod tests {
    use super::{chromium_pdf_params, render_pdf, render_pdf_from_html};
    use crate::export::file_url_from_path;
    use crate::export::html::{prepare_print_html, render_chromium_pdf_html_with_base_dir, render_html};
    use crate::theme::Theme;

    #[test]
    fn chromium_pdf_html_uses_print_layout_and_preserves_resources() {
        let html = render_chromium_pdf_html_with_base_dir(
            "# Title\n\n```mermaid\nflowchart LR\nA --> B\n```\n\n$$\nx^2\n$$",
            &Theme::default_theme(),
            "Doc",
            None,
            false,
        );

        assert!(html.contains("@page"));
        assert!(html.contains("size: A4"));
        assert!(html.contains("margin: 15mm"));
        assert!(html.contains("class=\"vlt-document\""));
        assert!(html.contains("data:image/svg+xml;base64,"));
        assert!(html.contains("<svg"));
        assert!(!html.contains("width: min(100% - 48px, 920px);"));
    }

    #[test]
    fn chromium_pdf_params_use_page_css_and_backgrounds() {
        let params = chromium_pdf_params();

        assert_eq!(params.print_background, Some(true));
        assert_eq!(params.prefer_css_page_size, Some(true));
        assert_eq!(params.margin_top, Some(0.0));
        assert_eq!(params.margin_bottom, Some(0.0));
        assert_eq!(params.margin_left, Some(0.0));
        assert_eq!(params.margin_right, Some(0.0));
    }

    #[test]
    fn file_url_from_path_supports_local_paths() {
        let path = std::env::temp_dir().join("velora pdf test.html");
        let url = file_url_from_path(&path).expect("file url");

        assert_eq!(url.scheme(), "file");
        assert!(url.as_str().contains("velora%20pdf%20test.html"));
    }

    #[test]
    #[ignore = "慢用例（>1s）：本地默认跳过，CI 跑"]
    fn render_pdf_reports_actionable_error_without_chromium() {
        match render_pdf("# Title\n\nBody", &Theme::default_theme(), "Doc", None, false) {
            Ok(pdf) => assert!(pdf.starts_with(b"%PDF")),
            Err(err) => {
                let message = err.to_string();
                assert!(
                    message.contains("Chromium")
                        || message.contains("Chrome")
                        || message.contains("CHROME"),
                    "unexpected PDF export error: {message}"
                );
            }
        }
    }

    #[test]
    #[ignore = "慢用例（>1s）：本地默认跳过，CI 跑"]
    fn render_pdf_from_print_html_uses_chromium_print_pipeline() {
        // roadmap F4：打印路径复用的 HTML→PDF 入口，Chrome 缺失时报同样的可行动错误。
        let html = prepare_print_html(&render_html("# Title\n\nBody", &Theme::default_theme(), "Doc"));
        let pdf = render_pdf_from_html(&html).expect("Chromium 必须生成 PDF");
        assert!(pdf.starts_with(b"%PDF"));
    }
}
