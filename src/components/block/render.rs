//! Rendering for [`Block`] via GPUI's high-level [`Render`] trait.
//!
//! Each block kind produces a distinct visual style: H1 has a bottom border,
//! list items render a marker column (bullet / ordinal), and raw Markdown
//! fallback renders as plain text.

pub(super) use gpui::*;
pub(super) use gpui::prelude::FluentBuilder;

const BLOCK_EDITOR_CONTEXT: &str = "BlockEditor";

pub(super) use super::element::{BlockTextElement, CodeLanguageInputElement};
pub(super) use super::{Block, BlockEvent, BlockKind, ImageResolvedSource, ImageRuntime};
pub(super) use crate::components::{
    Editor, HtmlCssColor, HtmlDocument, HtmlNode, HtmlNodeKind, HtmlTextAlign, InlineScript,
    TableAxisHighlight, TableAxisKind, TableCellInlineImageSegment,
    ColumnLayoutMemo, TableColumnLayout, attr_value, display_math_font_size,
    inline_math_font_size,
    parse_html_image_block, parse_mermaid_fence_source,
    parse_table_cell_inline_images, render_display_math_svg, render_inline_math_svg,
    resolve_image_source, style_for_node,
};
use crate::i18n::{I18nManager, I18nStrings};
use crate::theme::{Theme, ThemeColors, ThemeDimensions, ThemeManager};

const TASK_CHECKMARK: &str = "\u{2713}";
const VISUAL_BLOCK_WIDTH_RATIO: f32 = 0.95;
const TABLE_CORNER_RADIUS: f32 = 10.0;

// 标题折叠 chevron（roadmap C7）：位于标题行左侧留白内的按钮。
const HEADING_FOLD_CHEVRON_RIGHT: &str = "icon/workspace/chevron-right.svg";
const HEADING_FOLD_CHEVRON_DOWN: &str = "icon/workspace/chevron-down.svg";
const HEADING_FOLD_CHEVRON_GUTTER: f32 = 18.0;
const HEADING_FOLD_CHEVRON_ICON_SIZE: f32 = 12.0;

/// Makes a row-axis highlight color more opaque (more solid, still translucent)
/// for the header row, keeping the theme's hue so the header handle reads as a
/// stronger version of the body-row handles in whatever colors the theme uses.
fn header_axis_emphasis(color: Hsla) -> Hsla {
    Hsla {
        a: color.a + (1.0 - color.a) * 0.5,
        ..color
    }
}

fn table_cell_colors(base: Hsla, highlight: TableAxisHighlight, focused: bool, colors: &ThemeColors) -> (Hsla, Hsla) {
    let tint = match highlight {
        TableAxisHighlight::None => hsla(0.0, 0.0, 0.0, 0.0),
        TableAxisHighlight::Preview => Hsla { a: colors.table_axis_preview_bg.a.min(0.06), ..colors.table_axis_preview_bg },
        TableAxisHighlight::Selected => Hsla { a: colors.table_axis_selected_bg.a.min(0.10), ..colors.table_axis_selected_bg },
    };
    let border = if focused { colors.table_cell_active_outline } else { colors.table_border };
    (base.blend(tint), border)
}

/// 使用编辑器主题的短标签提示。
pub(crate) struct HoverPreviewTooltip {
    pub(crate) label: SharedString,
}

impl Render for HoverPreviewTooltip {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<ThemeManager>().current_arc();
        div()
            .px(px(8.0))
            .py(px(5.0))
            .rounded(px(6.0))
            .bg(theme.colors.dialog_surface)
            .border_1()
            .border_color(theme.colors.dialog_border)
            .shadow_md()
            .text_size(px(11.5))
            .text_color(theme.colors.dialog_title)
            .child(self.label.clone())
    }
}

/// 行内代码在**本块**里的字号。
///
/// 「代码字体大小」是相对正文设定的（默认正文 16、代码 14）。标题里的正文被放大了
/// （H1 是正文的 2.25 倍），代码若还按绝对值画，标题中就会冒出一小撮 14px 的字
/// （报修：H1/H2 里的 `xx` 小得离谱）。这里按本块正文字号与**段落**字号的比值同比
/// 缩放：正文块比值是 1，取值与从前完全一致；H1 里就是 14×2.25。
///
/// 基准取 `EditorSettings::scaled_font_sizes(cx).0`（正文设置 × 界面缩放），不要用
/// `theme.typography.text_size`——后者是主题原值，没套上用户字号与缩放，比值会漂。
///
/// 显示态（混合分段路径）与编辑态（`TextRun` 逐段字号）都调这一处判据。
pub(crate) fn inline_code_font_size(
    code_font_size: f32,
    font_size: f32,
    body_font_size: f32,
) -> f32 {
    // 目标字号可自定义（主题/设置），被写成 0 时别除出无穷大。
    if body_font_size <= 0.0 {
        return code_font_size.max(1.0);
    }
    (code_font_size * (font_size / body_font_size)).max(1.0)
}

/// 行内片段在「混合分段」渲染路径（数学/上下标/行内图片同块）里用的显示字号。
///
/// 行内代码跟随「代码块字体大小」设置（并按本块正文同比缩放，见
/// [`inline_code_font_size`]），上标/下标缩小到 72%，其余跟随正文。
/// 可编辑文本的 `TextRun` 现在也能带逐段字号（vendored gpui 本地补丁），显示态
/// 与编辑态用同一套字号规则，点击进入编辑不再跳变。
fn inline_display_font_size(
    span: &crate::components::InlineSpan,
    font_size: f32,
    code_font_size: f32,
    body_font_size: f32,
) -> f32 {
    if span.style.code {
        inline_code_font_size(code_font_size, font_size, body_font_size)
    } else if span.style.has_script() {
        (font_size * 0.72).max(6.0)
    } else {
        font_size
    }
}

/// 该段文本里的 `![alt](src)` 是否应提升为行内图片控件。
///
/// 行内代码内部是字面文本，不解析任何 Markdown。
fn promotes_inline_images(text: &str, style: &crate::components::InlineStyle) -> bool {
    !style.code && text.contains("![")
}

/// 链接/脚注悬停 tooltip 文案（roadmap C9/C8）。
fn segment_hash(text: &str, range_start: usize) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in text.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash ^= range_start as u64;
    hash = hash.wrapping_mul(0x100000001b3);
    hash
}

#[derive(Clone)]
pub(super) enum InlineHoverTarget {
    Footnote(String),
    Link(String),
}

impl InlineHoverTarget {
    pub(super) fn for_span(span: &crate::components::markdown::inline::InlineSpan) -> Option<Self> {
        if let Some(footnote) = &span.footnote {
            Some(Self::Footnote(footnote.id.clone()))
        } else {
            span.link.as_ref().map(|link| Self::Link(link.open_target.clone()))
        }
    }
}

const INLINE_PREVIEW_BYTES: usize = 64 * 1024;

struct InlineReferenceTooltip {
    label: SharedString,
    excerpt: Option<SharedString>,
    _lookup: Option<Task<()>>,
}

impl Render for InlineReferenceTooltip {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<ThemeManager>().current_arc();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .max_w(rems(24.0))
            .px_2()
            .py_1()
            .rounded_md()
            .bg(theme.colors.dialog_surface)
            .border_1()
            .border_color(theme.colors.dialog_border)
            .shadow_md()
            .text_xs()
            .text_color(theme.colors.dialog_title)
            .child(self.label.clone())
            .when_some(self.excerpt.clone(), |panel, excerpt| {
                panel.child(div().id("inline-reference-preview-excerpt")
                    .debug_selector(|| "inline-reference-preview-excerpt".into())
                    .child(excerpt))
            })
    }
}

pub(super) fn inline_reference_tooltip(
    block: &Entity<Block>,
    target: &InlineHoverTarget,
    cx: &mut App,
) -> AnyView {
    let block = block.read(cx);
    let strings = cx.global::<I18nManager>().strings_arc();
    let owner = block.inline_preview_owner.clone();
    match target {
        InlineHoverTarget::Footnote(id) => {
            let label = format!("{} [^{id}]", strings.hover_footnote_prefix);
            let excerpt = owner.and_then(|owner| {
                owner.read_with(cx, |editor, cx| editor.inline_preview_footnote(id, cx))
                    .unwrap_or_default()
            }).and_then(|text| clip_inline_excerpt(&text));
            cx.new(|_| InlineReferenceTooltip {
                label: label.into(), excerpt: excerpt.map(Into::into), _lookup: None,
            }).into()
        }
        InlineHoverTarget::Link(target) => {
            let target = target.clone();
            let base_dir = block.image_base_dir().map(std::path::Path::to_path_buf);
            let link = crate::editor::classify_link_target(&target);
            let label = SharedString::from(target.clone());
            if matches!(link, crate::editor::LinkTarget::External(_)) {
                return cx.new(|_| InlineReferenceTooltip { label, excerpt: None, _lookup: None }).into();
            }
            let source = if matches!(link, crate::editor::LinkTarget::Anchor(_)) {
                owner.and_then(|owner| owner.read_with(cx, |editor, _| {
                    editor.inline_preview_source(INLINE_PREVIEW_BYTES)
                }).ok())
            } else {
                None
            };
            cx.new(|cx: &mut Context<InlineReferenceTooltip>| {
                let lookup = cx.background_spawn(async move {
                    link_hover_content(&target, link, base_dir.as_deref(), source.as_deref(), &strings)
                });
                let task = cx.spawn(async move |this, cx| {
                    let (label, excerpt) = lookup.await;
                    if let Err(error) = this.update(cx, |preview, cx| {
                        preview.label = label.into();
                        preview.excerpt = excerpt.map(Into::into);
                        cx.notify();
                    }) {
                        eprintln!("悬浮预览已关闭：{error}");
                    }
                });
                InlineReferenceTooltip { label, excerpt: None, _lookup: Some(task) }
            }).into()
        }
    }
}

fn link_hover_content(
    open_target: &str,
    link: crate::editor::LinkTarget,
    base_dir: Option<&std::path::Path>,
    current_source: Option<&str>,
    strings: &I18nStrings,
) -> (String, Option<String>) {
    use crate::editor::LinkTarget;
    use std::io::Read as _;

    match link {
        LinkTarget::Anchor(anchor) => {
            (open_target.to_string(), current_source.and_then(|text| markdown_excerpt(text, Some(&anchor))))
        }
        LinkTarget::External(_) => (open_target.to_string(), None),
        LinkTarget::Local { path, anchor } => {
            // 与点击共用分类和基目录。探测磁盘及读取摘录都在后台，外部 URL 无需访问。
            let path = crate::file_url::resolve_local_link_path(base_dir, &path);
            let (mark, status) = if path.exists() {
                ('\u{2713}', &strings.hover_target_exists)
            } else {
                ('\u{2717}', &strings.hover_target_missing)
            };
            let excerpt = if mark == '\u{2713}' && crate::file_url::is_markdown_document(&path) {
                let mut bytes = Vec::new();
                match std::fs::File::open(&path)
                    .and_then(|file| file.take(INLINE_PREVIEW_BYTES as u64).read_to_end(&mut bytes))
                {
                    Ok(_) => markdown_excerpt(
                        &crate::editor::encoding::decode_document_bytes(bytes), anchor.as_deref(),
                    ),
                    Err(error) => {
                        eprintln!("无法读取链接预览 {}：{error}", path.display());
                        None
                    }
                }
            } else {
                None
            };
            (format!("{mark} {open_target} \u{2014} {status}"), excerpt)
        }
    }
}

fn markdown_excerpt(source: &str, anchor: Option<&str>) -> Option<String> {
    use pulldown_cmark::{Event, Parser, TagEnd};

    let start = match anchor {
        Some(anchor) => crate::export::html::heading_line_for_anchor(source, anchor)?,
        None => 0,
    };
    let snippet = source.lines().skip(start).skip_while(|line| line.trim().is_empty())
        .take(8).collect::<Vec<_>>().join("\n");
    let mut plain = String::new();
    for event in Parser::new(&snippet) {
        match event {
            Event::Text(text) | Event::Code(text) => plain.push_str(&text),
            Event::SoftBreak | Event::HardBreak | Event::End(TagEnd::Heading(_) | TagEnd::Paragraph) => {
                plain.push('\n');
            }
            _ => {}
        }
    }
    clip_inline_excerpt(&plain)
}

fn clip_inline_excerpt(text: &str) -> Option<String> {
    let text = text.trim();
    let mut chars = text.chars();
    let mut excerpt: String = chars.by_ref().take(240).collect();
    if chars.next().is_some() {
        excerpt.push('…');
    }
    (!excerpt.is_empty()).then_some(excerpt)
}

/// Detects a `[[target]]` wikilink inside a rendered word/segment and returns
/// the trimmed target name (roadmap C3).
fn wikilink_target(word: &str) -> Option<String> {
    let start = word.find("[[")?;
    let inner = &word[start + 2..];
    let end = inner.find("]]")?;
    let target = inner[..end].trim();
    (!target.is_empty()).then(|| target.to_string())
}

fn fallback_image_label(alt: &str, strings: &I18nStrings) -> SharedString {
    if alt.trim().is_empty() {
        SharedString::from(strings.image_placeholder.clone())
    } else {
        SharedString::from(alt.to_string())
    }
}

// GPUI 的图片回退闭包没有 App 参数，绘制文案时才能读取所属应用的客户端状态。
#[derive(IntoElement)]
struct ImageFailureLabel {
    remote: bool,
    strings: std::sync::Arc<I18nStrings>,
}

impl RenderOnce for ImageFailureLabel {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        if self.remote && crate::net::http_client_install_error(cx).is_some() {
            SharedString::from(self.strings.image_network_unavailable.clone())
        } else {
            SharedString::from(self.strings.image_load_failed.clone())
        }
    }
}

/// Compact strip shown when an image fails to load. A full-size empty box
/// reads as a rendering bug, so the failure state stays one line tall.
fn render_image_placeholder(
    runtime: &ImageRuntime,
    width: Length,
    height: Pixels,
    theme: &Theme,
    strings: &std::sync::Arc<I18nStrings>,
) -> AnyElement {
    let c = &theme.colors;
    let d = &theme.dimensions;
    let t = &theme.typography;
    let compact_height = height.min(px(72.0));
    let label = fallback_image_label(&runtime.alt, strings);
    div()
        .min_w(px(0.0))
        .max_w(width)
        .h(compact_height)
        .debug_selector(|| "image-placeholder".to_string())
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .rounded(px(d.image_radius))
        .border(px(1.0))
        .border_color(c.image_placeholder_border)
        .bg(c.image_placeholder_bg)
        .px(px(d.block_padding_x))
        .text_size(px(t.text_size * 0.82))
        .text_color(c.image_placeholder_text)
        .child(ImageFailureLabel {
            remote: matches!(runtime.resolved_source, ImageResolvedSource::Remote(_)),
            strings: strings.clone(),
        })
        .child(
            div()
                .min_w(px(0.0))
                .max_w(px(360.0))
                .truncate()
                .text_size(px(t.code_size))
                .text_color(c.dialog_muted)
                .child(label),
        )
        .into_any_element()
}

fn render_loading_placeholder(
    runtime: &ImageRuntime,
    width: Length,
    height: Pixels,
    theme: &Theme,
    strings: &I18nStrings,
) -> AnyElement {
    let c = &theme.colors;
    let d = &theme.dimensions;
    let t = &theme.typography;
    // Remote fetches can stall; cap the loading box so a hung image does not
    // reserve a huge empty area.
    let capped_height = height.min(px(120.0));
    div()
        .min_w(px(0.0))
        .max_w(width)
        .h(capped_height)
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(d.image_radius))
        .border(px(1.0))
        .border_color(c.image_placeholder_border)
        .bg(c.image_placeholder_bg)
        .px(px(d.block_padding_x))
        .text_center()
        .text_size(px(t.code_size))
        .text_color(c.image_placeholder_text)
        .child(if runtime.alt.trim().is_empty() {
            SharedString::from(strings.image_loading_without_alt.clone())
        } else {
            SharedString::from(
                strings
                    .image_loading_with_alt_template
                    .replace("{alt}", &runtime.alt),
            )
        })
        .into_any_element()
}

fn wrap_with_quote_guides(
    content: AnyElement,
    quote_depth: usize,
    block_id: uuid::Uuid,
    theme: &Theme,
) -> AnyElement {
    if quote_depth == 0 {
        return content;
    }

    let c = &theme.colors;
    let d = &theme.dimensions;
    let guide_offset = d.quote_padding_left;
    let total_padding = guide_offset * quote_depth as f32;

    div()
        .w_full()
        .relative()
        .pl(px(total_padding))
        .child(content)
        .children((0..quote_depth).map(|level| {
            div()
                .debug_selector(move || format!("quote-guide-{block_id}-{level}"))
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(guide_offset * level as f32))
                .w(px(d.quote_border_width))
                .bg(c.border_quote)
        }))
        .into_any_element()
}

fn callout_accent_and_background(variant: super::CalloutVariant, theme: &Theme) -> (Hsla, Hsla) {
    let c = &theme.colors;
    match variant {
        super::CalloutVariant::Note => (c.callout_note_border, c.callout_note_bg),
        super::CalloutVariant::Tip => (c.callout_tip_border, c.callout_tip_bg),
        super::CalloutVariant::Important => (c.callout_important_border, c.callout_important_bg),
        super::CalloutVariant::Warning => (c.callout_warning_border, c.callout_warning_bg),
        super::CalloutVariant::Caution => (c.callout_caution_border, c.callout_caution_bg),
    }
}

fn visible_quote_guides(block: &Block) -> usize {
    block.visible_quote_depth
}

/// 与编辑器正文列同一条公式的内容列宽度（`Editor::writing_column_width`），表格量宽、
/// 图片与 mermaid 估宽必须用同一个宽度：两处各算各的，拿超宽容器算出的列宽比例套到
/// 真实窄容器上，钉住列会被压到内容宽以下折行。
fn content_column_width(viewport_width: f32, d: &ThemeDimensions, cx: &App) -> f32 {
    Editor::writing_column_width(viewport_width, d, cx)
}


pub(crate) use link_cursor::*;
pub(crate) use parts::*;

mod content;
mod inline_visuals;
mod link_cursor;
mod paint_parts;
mod parts;
mod shell;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod hover_label_tests {
    // 精准导入：外层有 gpui 的同名 `test` 属性宏（AGENTS.md §1）。
    use super::{link_hover_content, markdown_excerpt};
    use crate::i18n::I18nStrings;

    /// 悬停存在性按「点开它时那条解析」判（评审报告未验证 24）。旧实现拿
    /// **未解析的原文**直接 Path::exists：相对链接按进程 CWD 判、带 `#锚点`
    /// 必判不存在、`mailto:` 被当文件路径——与点击行为结论相反。
    #[test]
    fn hover_existence_matches_the_click_time_resolution() {
        let strings = I18nStrings::zh_cn();
        let label = |target: &str, base_dir: Option<&std::path::Path>| {
            link_hover_content(target, crate::editor::classify_link_target(target), base_dir, None, &strings).0
        };

        // 带 `#锚点` 的目标：文件存在与否只看路径部分，锚点不参与。
        assert!(
            !label("不存在的文件.md#某节", None)
                .contains('\u{2713}'),
            "文件不存在的带锚目标不得判存在"
        );
        // `mailto:`/`tel:` 这类非 http 外部协议不是本地路径：不谈存在性。
        assert!(
            !label("mailto:a@example.com", None)
                .contains('\u{2717}'),
            "mailto 目标不得按文件路径判不存在"
        );
        // 纯 `#锚点` 在当前文档内跳：不谈存在性。
        assert!(
            !label("#某节", None).contains('\u{2717}'),
            "纯锚点不得按文件路径判不存在"
        );

        // 相对目标按基准目录（文档父目录/工作区根）判，不按进程 CWD：
        // base_dir 指到含该文件的目录应判存在，指到空目录判不存在。
        let root = std::env::temp_dir().join(format!("velora-hover-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("notes")).expect("create root");
        std::fs::write(root.join("notes").join("a.md"), "# a\n").expect("write target");
        assert!(
            label("notes/a.md", Some(&root)).contains('\u{2713}'),
            "基准目录内的相对目标应判存在"
        );
        assert!(
            label("notes/missing.md", Some(&root))
                .contains('\u{2717}'),
            "基准目录内缺失的目标应判不存在"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn inline_excerpt_starts_at_the_requested_heading_and_uses_visible_text() {
        let source = "# 第一节\n\n省略这段\n\n## 目标\n\n**内容** 和 `代码`";
        assert_eq!(markdown_excerpt(source, Some("目标")).as_deref(), Some("目标\n内容 和 代码"));
        assert!(markdown_excerpt(source, Some("不存在")).is_none());
    }
}

/// thread-local 探针：公式块里 `$$` 前后文字段的行内解析次数。静止帧应为 0，
/// 并行用例各数各的。
#[cfg(test)]
pub(crate) mod math_text_probe {
    use std::cell::Cell;
    thread_local! {
        static MATH_TEXT_PARSES: Cell<u64> = const { Cell::new(0) };
    }
    pub(crate) fn note_parse() {
        MATH_TEXT_PARSES.with(|counter| counter.set(counter.get() + 1));
    }
    pub(crate) fn parses() -> u64 {
        MATH_TEXT_PARSES.with(|counter| counter.get())
    }
}
