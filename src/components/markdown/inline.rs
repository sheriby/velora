//! Attribute-based inline Markdown tree for block titles and table cells.
//! 测试夹具放在 velora 的 fixtures 目录。
//!
//! The runtime model stores only text fragments and formatting attributes.
//! Markdown markers are parsed at the I/O boundary and regenerated on save,
//! which keeps editing operations focused on text ranges instead of raw
//! delimiter strings.

pub(super) use std::ops::Range;

pub(super) use super::footnote::{
    InlineFootnoteHit, InlineFootnoteReference, parse_inline_footnote_reference,
    superscript_ordinal,
};
pub(super) use super::html::{
    HtmlAttr, HtmlInlineStyle, HtmlNode, HtmlNodeKind, VoidInlineHtmlKind, has_dangerous_attrs,
    is_inline_tag, parse_html_attrs, style_for_node, void_inline_html_tag,
};
pub(super) use super::link::{LinkReferenceDefinition, LinkReferenceDefinitions, parse_link_target};

/// Bitfield of active inline formatting flags for a span of text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InlineStyle {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    /// Typora 式的「标记文本」，写法是 `==…==`。
    pub highlight: bool,
    pub(crate) critic_markup: Option<CriticMarkup>,
    pub code: bool,
    pub script: InlineScript,
    /// 强调（粗体/斜体）在原文里用的定界符：`*` 或 `_`。
    ///
    /// 写法是原文的一部分：不记它的话，序列化只能一律写 `*`，于是任何一次整块落笔
    /// 都把用户的 `__粗__` 改成 `**粗**`。`None` 表示按规范写 `*`。
    pub emphasis_marker: Option<char>,
    /// 这个片段里的 `'\n'` 在源码里写成 void 换行标签（`<br>`，见
    /// `void_inline_html_tag`）：可见文本是断点，序列化统一写回 `<br>`。
    /// 其他写法产生的换行（行尾两空格、行尾反斜杠）不置这个位——前者的空格本来就在
    /// 可见文本里，后者由 `escaped_offsets` 记写法，逐字节还原都不靠这个位。
    pub line_break: bool,
}

/// 行内片段的两条渲染路径（文本 run / 混合可视 div）共用的装饰位。
/// 加新样式时两处都从这里取，别再各自搬一份布尔值。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct InlineTextDecoration {
    pub italic: bool,
    pub strikethrough: bool,
    pub underline: bool,
}

impl InlineStyle {
    pub(crate) fn text_decoration(
        &self,
        has_link: bool,
        has_footnote: bool,
        marked: bool,
    ) -> InlineTextDecoration {
        InlineTextDecoration {
            italic: self.italic
                || self.critic_markup.is_some_and(|mark| mark.kind == CriticMarkupKind::Comment),
            strikethrough: self.strikethrough,
            underline: self.underline || has_link || has_footnote || marked,
        }
    }

    pub(crate) fn has_highlight_background(self) -> bool {
        self.highlight
            || self.critic_markup.is_some_and(|mark| mark.kind == CriticMarkupKind::Highlight)
    }

    pub(crate) fn is_annotation_comment(self) -> bool {
        self.critic_markup.is_some_and(|mark| mark.kind == CriticMarkupKind::Comment)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum CriticMarkupKind {
    Highlight,
    Comment,
}

impl CriticMarkupKind {
    pub(crate) fn open(self) -> &'static str {
        match self {
            Self::Highlight => "{==",
            Self::Comment => "{>>",
        }
    }

    pub(crate) fn close(self) -> &'static str {
        match self {
            Self::Highlight => "==}",
            Self::Comment => "<<}",
        }
    }

    pub(crate) fn opening_at(mut matches: impl FnMut(&str) -> bool) -> Option<Self> {
        [Self::Highlight, Self::Comment]
            .into_iter()
            .find(|kind| matches(kind.open()))
    }

    pub(crate) fn closes_at(
        self,
        body_start: usize,
        cursor: usize,
        matches: impl FnOnce(&str) -> bool,
    ) -> bool {
        cursor > body_start && matches(self.close())
    }

    pub(crate) fn owns_highlight_opener(previous: Option<char>, following: Option<char>) -> bool {
        previous == Some('{') || following == Some('}')
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AnnotationGroupId(std::num::NonZeroU64);

impl AnnotationGroupId {
    const PREFIX: &'static str = "<!--velora-annotation:";
    const SUFFIX: &'static str = "-->";
    const HEX_LEN: usize = 16;
    const MARKER_LEN: usize = Self::PREFIX.len() + Self::HEX_LEN + Self::SUFFIX.len();

    pub(crate) fn new() -> Self {
        let random = uuid::Uuid::new_v4().as_u128() as u64;
        Self(std::num::NonZeroU64::new(random).unwrap_or(std::num::NonZeroU64::MIN))
    }

    pub(crate) fn marker(self) -> String {
        format!("{}{:016x}{}", Self::PREFIX, self.0, Self::SUFFIX)
    }

    pub(crate) fn parse_marker(marker: &str) -> Option<Self> {
        let digits = marker.strip_prefix(Self::PREFIX)?.strip_suffix(Self::SUFFIX)?;
        if digits.len() != Self::HEX_LEN
            || !digits.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return None;
        }
        std::num::NonZeroU64::new(u64::from_str_radix(digits, 16).ok()?).map(Self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CriticMarkup {
    pub(crate) kind: CriticMarkupKind,
    pub(crate) group: Option<AnnotationGroupId>,
    // 保留相邻批注的边界，避免序列化把两条批注合并成一条。
    pub(crate) source_start: u32,
}

/// Vertical script style for simple Markdown extension syntax.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InlineScript {
    #[default]
    Normal,
    Superscript,
    Subscript,
}

impl InlineStyle {
    pub fn with_bold(self) -> Self {
        Self {
            bold: true,
            emphasis_marker: Some(self.emphasis_marker.unwrap_or('*')),
            ..self
        }
    }

    pub fn with_italic(self) -> Self {
        Self {
            italic: true,
            emphasis_marker: Some(self.emphasis_marker.unwrap_or('*')),
            ..self
        }
    }

    pub fn with_underline(self) -> Self {
        Self {
            underline: true,
            ..self
        }
    }

    pub fn with_strikethrough(self) -> Self {
        Self {
            strikethrough: true,
            ..self
        }
    }

    pub fn with_highlight(self) -> Self {
        Self {
            highlight: true,
            ..self
        }
    }

    pub fn with_code(self) -> Self {
        Self { code: true, ..self }
    }

    pub fn with_superscript(self) -> Self {
        Self {
            script: InlineScript::Superscript,
            ..self
        }
    }

    pub fn with_subscript(self) -> Self {
        Self {
            script: InlineScript::Subscript,
            ..self
        }
    }

    pub fn has_script(self) -> bool {
        self.script != InlineScript::Normal
    }

    fn apply(self, delimiter: Delimiter) -> Self {
        match delimiter {
            Delimiter::BoldMarkdown { marker } => InlineStyle {
                emphasis_marker: Some(marker),
                ..self.with_bold()
            },
            Delimiter::ItalicMarkdown { marker } => InlineStyle {
                emphasis_marker: Some(marker),
                ..self.with_italic()
            },
            Delimiter::BoldHtml => self.with_bold(),
            Delimiter::ItalicHtml => self.with_italic(),
            Delimiter::Underline => self.with_underline(),
            Delimiter::StrikethroughMarkdown | Delimiter::StrikethroughHtml => {
                self.with_strikethrough()
            }
            Delimiter::HighlightMarkdown => self.with_highlight(),
            Delimiter::CriticMarkup(mark) => Self {
                critic_markup: Some(mark),
                ..self
            },
            Delimiter::CodeMarkdown { .. } => self.with_code(),
            Delimiter::SuperscriptMarkdown | Delimiter::SuperscriptHtml => self.with_superscript(),
            Delimiter::SubscriptMarkdown | Delimiter::SubscriptHtml => self.with_subscript(),
        }
    }
}

/// A contiguous run of text with a uniform [`InlineStyle`].
///
/// The [`InlineTextTree`] is simply a `Vec<InlineFragment>` with
/// adjacent fragments of equal style merged during normalization.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineFragment {
    pub text: String,
    pub style: InlineStyle,
    pub html_style: Option<HtmlInlineStyle>,
    pub link: Option<InlineLink>,
    pub footnote: Option<InlineFootnoteReference>,
    pub math: Option<InlineMath>,
}

/// Source-preserving inline LaTeX math metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineMath {
    /// Full Markdown source, including `$...$` or `\(...\)` delimiters.
    pub source: String,
    /// LaTeX body between the inline math delimiters.
    pub body: String,
    /// Delimiter form used by the source.
    pub delimiter: InlineMathDelimiter,
}

/// Supported inline math delimiter syntaxes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlineMathDelimiter {
    /// Dollar-delimited inline math: `$...$`.
    Dollar,
    /// Parenthesis-delimited inline math: `\(...\)`.
    Paren,
}

/// Link metadata attached to a formatted inline text fragment.
///
/// `syntax_id` 是解析器给**每次**成功的链接/自动链接语法分配的序号：链接是
/// 纯值类型，目标完全相同的两个链接按字段比较恒等，normalize 与序列化 run
/// 分组会把它们并成一个片段——保存时 `[a](u)[b](u)` 就写成 `[ab](u)`，两个
/// 可独立编辑/点击的链接塌成一个。序号让等值比较把不同语法节点的链接分开；
/// 它不参与渲染、命中与打开行为，克隆与拆分片段时随值一起走。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InlineLink {
    /// Inline destination and optional title from `[label](destination "title")`.
    Inline {
        destination: String,
        title: Option<String>,
        syntax_id: u32,
    },
    /// Reference-style link resolved from `[label][ref]`-style syntax.
    Reference {
        label: String,
        destination: String,
        form: ReferenceLinkForm,
        syntax_id: u32,
    },
    /// Autolink target from a standalone `<…>` shape. CommonMark 只认
    /// `<scheme:…>` 与邮箱形，这里有意放宽（`parses_any_standalone_autolink`
    /// 钉住）：`<报告.pdf>` 这类本地路径目标也要成为可点击链接，只有长得像
    /// HTML 标签的才按字面走（见 `locate_autolink` 的判据）。
    Autolink {
        target: String,
        syntax_id: u32,
    },
}

/// 引用式链接在源文件里的写法：full `[x][ref]`、collapsed `[x][]`、
/// shortcut `[x]`。序列化按原写法写回，未编辑保存不改变字节。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReferenceLinkForm {
    Full,
    Collapsed,
    Shortcut,
}

/// Link target pair used by hit-testing and open-link prompts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineLinkHit {
    pub prompt_target: String,
    pub open_target: String,
}

impl InlineLink {
    pub fn open_target(&self) -> &str {
        match self {
            Self::Inline { destination, .. } | Self::Reference { destination, .. } => destination,
            Self::Autolink { target, .. } => target,
        }
    }

    pub fn raw_target(&self) -> &str {
        match self {
            Self::Inline { destination, .. } => destination,
            Self::Reference { label, .. } => label,
            Self::Autolink { target, .. } => target,
        }
    }

    pub(crate) fn hit(&self) -> InlineLinkHit {
        InlineLinkHit {
            prompt_target: self.raw_target().to_string(),
            open_target: self.open_target().to_string(),
        }
    }

    pub(crate) fn is_source_preserving(&self) -> bool {
        matches!(self, Self::Reference { .. } | Self::Autolink { .. })
    }

    pub(crate) fn open_marker(&self) -> &'static str {
        match self {
            Self::Autolink { .. } => "<",
            Self::Inline { .. } | Self::Reference { .. } => "[",
        }
    }

    pub(crate) fn middle_marker(&self) -> Option<&'static str> {
        match self {
            Self::Inline { .. } => Some("]("),
            Self::Reference {
                form: ReferenceLinkForm::Shortcut,
                ..
            } => None,
            Self::Reference { .. } => Some("]["),
            Self::Autolink { .. } => None,
        }
    }

    pub(crate) fn editable_text(&self) -> Option<String> {
        match self {
            Self::Inline { destination, title, .. } => {
                Some(format_inline_link_target(destination, title.as_deref()))
            }
            Self::Reference {
                label,
                form: ReferenceLinkForm::Full,
                ..
            } => Some(label.clone()),
            Self::Reference { .. } => None,
            Self::Autolink { .. } => None,
        }
    }

    pub(crate) fn close_marker(&self) -> &'static str {
        match self {
            Self::Inline { .. } => ")",
            Self::Reference { .. } => "]",
            Self::Autolink { .. } => ">",
        }
    }

    /// 给这次链接语法打上身份号（见 `syntax_id` 的枚举级注释）。
    pub(crate) fn with_syntax_id(mut self, syntax_id: u32) -> Self {
        match &mut self {
            Self::Inline { syntax_id: slot, .. }
            | Self::Reference { syntax_id: slot, .. }
            | Self::Autolink { syntax_id: slot, .. } => *slot = syntax_id,
        }
        self
    }
}

fn format_inline_link_target(destination: &str, title: Option<&str>) -> String {
    let destination = if destination.chars().any(|ch| ch.is_whitespace() || matches!(ch, '(' | ')' | '<' | '>' | '\\' | '"')) {
        let escaped = destination
            .replace('\\', "\\\\")
            .replace('<', "\\<")
            .replace('>', "\\>")
            .replace('(', "\\(")
            .replace(')', "\\)");
        format!("<{escaped}>")
    } else {
        destination.to_string()
    };
    match title {
        Some(title) => format!("{destination} \"{}\"", escape_link_title(title)),
        None => destination,
    }
}

fn escape_link_title(title: &str) -> String {
    // 引号必须转义（否则提前闭合标题）；反斜杠只在「重新解析会被吃掉」时才转义，
    // 判据与正文转义同源（backslash_needs_escape），`C:\Users` 这类标题才能
    // 逐字节写回。曾经不问后文全量转义反斜杠，每个含 `\` 的标题每保存一次
    // 就多一层 `\\`，永不收敛。
    let mut escaped = String::with_capacity(title.len());
    for (index, ch) in title.char_indices() {
        if ch == '"' {
            escaped.push('\\');
        } else if ch == '\\' && backslash_needs_escape(title, index) {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

/// A cursor inside the inline text tree.
///
/// `fragment_index` identifies the fragment and `byte_offset` addresses a byte
/// boundary inside that fragment's text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextCursor {
    pub fragment_index: usize,
    pub byte_offset: usize,
}

/// A visible-text range with its associated [`InlineStyle`], used by
/// the render cache to build styled text runs for the text system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineSpan {
    pub range: Range<usize>,
    pub style: InlineStyle,
    pub html_style: Option<HtmlInlineStyle>,
    pub link: Option<InlineLinkHit>,
    pub footnote: Option<InlineFootnoteHit>,
    pub math: Option<InlineMath>,
}

/// Fragment attributes inherited by inserted text at a caret position.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InlineInsertionAttributes {
    pub style: InlineStyle,
    pub html_style: Option<HtmlInlineStyle>,
    pub link: Option<InlineLink>,
    pub footnote: Option<InlineFootnoteReference>,
    pub math: Option<InlineMath>,
}

/// Pre-computed view of an [`InlineTextTree`] optimized for rendering.
///
/// Flattens the fragment tree into a visible text string plus a list of
/// [`InlineSpan`]s.  Also maintains bidirectional mapping tables between
/// visible offsets and fragment positions, used by the IME subsystem.
#[derive(Clone, Debug, Default)]
pub struct InlineRenderCache {
    visible_text: String,
    spans: Vec<InlineSpan>,
    #[allow(dead_code)]
    visible_to_tree: Vec<TextCursor>,
    #[allow(dead_code)]
    tree_to_visible: Vec<usize>,
}

/// Bidirectional offset map between source Markdown and visible inline text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InlineMarkdownOffsetMap {
    markdown: String,
    visible_to_markdown: Vec<usize>,
    markdown_to_visible: Vec<usize>,
}

impl InlineMarkdownOffsetMap {
    pub(crate) fn markdown(&self) -> &str {
        &self.markdown
    }

    pub(crate) fn visible_to_markdown_offset(&self, offset: usize) -> usize {
        self.visible_to_markdown
            .get(offset.min(self.visible_to_markdown.len().saturating_sub(1)))
            .copied()
            .unwrap_or(0)
    }

    pub(crate) fn visible_to_markdown_range(&self, range: Range<usize>) -> Range<usize> {
        self.visible_to_markdown_offset(range.start)..self.visible_to_markdown_offset(range.end)
    }

    pub(crate) fn markdown_to_visible_offset(&self, offset: usize) -> usize {
        self.markdown_to_visible
            .get(offset.min(self.markdown_to_visible.len().saturating_sub(1)))
            .copied()
            .unwrap_or(0)
    }

    pub(crate) fn markdown_to_visible_range(&self, range: Range<usize>) -> Range<usize> {
        self.markdown_to_visible_offset(range.start)..self.markdown_to_visible_offset(range.end)
    }
}

impl InlineRenderCache {
    pub fn from_tree(tree: &InlineTextTree) -> Self {
        let mut visible_text = String::new();
        let mut spans = Vec::new();
        let mut visible_to_tree = vec![TextCursor::default(); tree.visible_len() + 1];
        let mut tree_to_visible = Vec::with_capacity(tree.fragments.len() + 1);
        let mut visible_offset = 0;

        for (fragment_index, fragment) in tree.fragments.iter().enumerate() {
            tree_to_visible.push(visible_offset);
            let fragment_start = visible_offset;
            visible_text.push_str(&fragment.text);
            let fragment_len = fragment.text.len();
            if fragment_len > 0 {
                spans.push(InlineSpan {
                    range: fragment_start..fragment_start + fragment_len,
                    style: fragment.style,
                    html_style: fragment.html_style,
                    link: fragment.link.as_ref().map(InlineLink::hit),
                    footnote: fragment
                        .footnote
                        .as_ref()
                        .and_then(InlineFootnoteReference::hit),
                    math: fragment.math.clone(),
                });
            }

            for byte_offset in 0..=fragment_len {
                visible_to_tree[fragment_start + byte_offset] = TextCursor {
                    fragment_index,
                    byte_offset,
                };
            }

            visible_offset += fragment_len;
        }

        tree_to_visible.push(visible_offset);
        if tree.fragments.is_empty() {
            visible_to_tree[0] = TextCursor::default();
        }

        Self {
            visible_text,
            spans,
            visible_to_tree,
            tree_to_visible,
        }
    }

    pub fn visible_text(&self) -> &str {
        &self.visible_text
    }

    pub fn spans(&self) -> &[InlineSpan] {
        &self.spans
    }

    pub fn visible_len(&self) -> usize {
        self.visible_text.len()
    }

    pub fn style_at(&self, offset: usize) -> InlineStyle {
        self.spans
            .iter()
            .find(|span| span.range.start <= offset && offset < span.range.end)
            .map(|span| span.style)
            .unwrap_or_default()
    }

    #[allow(dead_code)]
    pub fn html_style_at(&self, offset: usize) -> Option<HtmlInlineStyle> {
        self.spans
            .iter()
            .find(|span| span.range.start <= offset && offset < span.range.end)
            .and_then(|span| span.html_style)
    }

    #[allow(dead_code)]
    pub fn link_at(&self, offset: usize) -> Option<&str> {
        self.link_hit_at(offset).map(|hit| hit.open_target.as_str())
    }

    pub fn link_hit_at(&self, offset: usize) -> Option<&InlineLinkHit> {
        self.spans
            .iter()
            .find(|span| span.range.start <= offset && offset < span.range.end)
            .and_then(|span| span.link.as_ref())
    }

    #[allow(dead_code)]
    pub fn footnote_hit_at(&self, offset: usize) -> Option<&InlineFootnoteHit> {
        self.spans
            .iter()
            .find(|span| span.range.start <= offset && offset < span.range.end)
            .and_then(|span| span.footnote.as_ref())
    }

    #[allow(dead_code)]
    pub fn inline_math_at(&self, offset: usize) -> Option<&InlineMath> {
        self.spans
            .iter()
            .find(|span| span.range.start <= offset && offset < span.range.end)
            .and_then(|span| span.math.as_ref())
    }
}

/// A sequence of [`InlineFragment`]s representing inline-formatted text.
///
/// This is the core data structure for block titles.  It supports:
/// - Building from raw Markdown (auto-parsing bold/italic/underline markers)
/// - Bidirectional Markdown serialization with optimal delimiter choice
/// - Splitting at arbitrary byte offsets (used for Enter key, paste)
/// - Toggling inline styles on arbitrary ranges
///
/// The serialization uses a Viterbi-like DP optimization to choose between

pub(crate) use delimiters::*;
pub(crate) use links::*;
pub(crate) use parse::*;
pub(crate) use stacks::*;
pub use tree::*;

mod delimiters;
mod links;
mod parse;
mod stacks;
mod tree;

#[cfg(test)]
mod tests;
