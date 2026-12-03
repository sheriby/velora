//! Block semantic state and block-level Markdown parsing helpers.
//!
//! This module defines the persistent block record that is serialized to and
//! from Markdown. Block-level parsing stays intentionally narrow: only syntax
//! that the runtime tree can reconstruct is parsed into structured blocks.

use std::ops::Range;
use std::path::PathBuf;

use gpui::{Image, Pixels, Point, SharedString};
use uuid::Uuid;

use crate::components::markdown::html::{HtmlDocument, parse_html_document};
use crate::components::markdown::image::parse_standalone_image;
use crate::components::markdown::inline::InlineTextTree;
use crate::components::{TableAxisKind, TableData};

/// Supported callout variants parsed from `[!TYPE]` quote headers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalloutVariant {
    /// Informational note callout.
    Note,
    /// Helpful tip callout.
    Tip,
    /// High-emphasis important callout.
    Important,
    /// Warning callout for risky or surprising content.
    Warning,
    /// Caution callout for potentially harmful actions.
    Caution,
}

impl CalloutVariant {
    pub fn marker(self) -> &'static str {
        match self {
            Self::Note => "NOTE",
            Self::Tip => "TIP",
            Self::Important => "IMPORTANT",
            Self::Warning => "WARNING",
            Self::Caution => "CAUTION",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Note => "Note",
            Self::Tip => "Tip",
            Self::Important => "Important",
            Self::Warning => "Warning",
            Self::Caution => "Caution",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Note => "i",
            Self::Tip => "+",
            Self::Important => "*",
            Self::Warning => "!",
            Self::Caution => "x",
        }
    }

    pub fn parse_header_line(line: &str) -> Option<(Self, String)> {
        let trimmed = line.trim_start();
        let rest = trimmed.strip_prefix("[!")?;
        let marker_end = rest.find(']')?;
        let marker = &rest[..marker_end];
        let variant = match marker.to_ascii_uppercase().as_str() {
            "NOTE" => Self::Note,
            "TIP" => Self::Tip,
            "IMPORTANT" => Self::Important,
            "WARNING" => Self::Warning,
            "CAUTION" => Self::Caution,
            _ => return None,
        };
        let title = rest[marker_end + 1..].trim_start().to_string();
        Some((variant, title))
    }

    /// 头一行里 `[!...]` 那一段照用户写的样子取出来（`note` 与 `NOTE` 是两种写法）。
    pub fn header_marker_text(line: &str) -> Option<&str> {
        let rest = line.trim_start().strip_prefix("[!")?;
        let marker_end = rest.find(']')?;
        Some(&rest[..marker_end])
    }

    pub fn header_markdown(self, title_markdown: &str) -> String {
        self.header_markdown_with(None, title_markdown)
    }

    /// `marker_text` 是用户写下的那一串（`note`），没有就按规范形状拼（`NOTE`）。
    pub fn header_markdown_with(
        self,
        marker_text: Option<&str>,
        title_markdown: &str,
    ) -> String {
        let marker = marker_text.unwrap_or_else(|| self.marker());
        if title_markdown.trim().is_empty() {
            format!("[!{marker}]")
        } else {
            format!("[!{marker}] {title_markdown}")
        }
    }

    pub fn escape_plain_quote_header(title_markdown: &str) -> String {
        let mut lines = title_markdown.splitn(2, '\n');
        let first = lines.next().unwrap_or_default();
        let rest = lines.next();
        let escaped_first = if Self::parse_header_line(first).is_some() {
            format!("\\{first}")
        } else {
            first.to_string()
        };
        match rest {
            Some(rest) => format!("{escaped_first}\n{rest}"),
            None => escaped_first,
        }
    }
}

/// The semantic type of a block, determining both its Markdown syntax and
/// visual rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockKind {
    /// Plain paragraph with inline formatting.
    Paragraph,
    /// Horizontal rule.
    Separator,
    /// ATX or Setext heading with a CommonMark heading level.
    Heading { level: u8 },
    /// Unordered list item.
    BulletedListItem,
    /// Task-list item with checked state.
    TaskListItem { checked: bool },
    /// Ordered list item; serialization uses canonical dot markers.
    NumberedListItem,
    /// Blockquote container.
    Quote,
    /// GitHub-style alert/callout container.
    Callout(CalloutVariant),
    /// Footnote definition container.
    FootnoteDefinition,
    /// Native pipe-table block.
    Table,
    /// Fenced code block with optional language info string.
    CodeBlock { language: Option<SharedString> },
    /// Visible HTML comment block preserved as raw comment text.
    Comment,
    /// Safe raw HTML rendered through native GPUI semantic elements.
    HtmlBlock,
    /// Display math block rendered with the LaTeX pipeline.
    MathBlock,
    /// Mermaid fenced block rendered as SVG.
    MermaidBlock,
    /// Raw Markdown fallback for syntax outside the native runtime subset.
    RawMarkdown,
    /// YAML front matter at the very start of the document (a `---` fence
    /// pair). Preserved byte-exact like raw markdown, rendered as a YAML
    /// source widget.
    FrontMatter,
}

/// Opening fence parsed from a fenced code block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeFenceOpening {
    /// Fence character, either backtick or tilde.
    pub ch: char,
    /// Length of the opening fence run.
    pub len: usize,
    /// Optional language/info string after the opening fence.
    pub language: Option<SharedString>,
}

/// 列表项在原文里写下的记号。
///
/// 解析时记下来，序列化与绘制都照它写。没有这两位，列表项就只是「有序/无序」，
/// 用户写的 `1)` 会在显示与重新落笔时变成 `1.`，`+ 项目` 变成 `- 项目`。
/// `None` 表示按规范写（无序 `-`、有序 `.`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ListMarkerStyle {
    /// 无序项（含任务项）的子弹字符：`-`、`*` 或 `+`。
    pub bullet: Option<char>,
    /// 有序项序号后面的分隔符：`.` 或 `)`。
    pub delimiter: Option<char>,
    /// 任务项勾选框的原文写法：`x` 或 `X`。`[X]` 与 `[x]` 解析等价
    /// （`checked` 相同），但写回必须照原文，否则任何一次模型重序列化
    /// 都把用户没碰的 `[X]` 洗成 `[x]`。`None` 表示按规范 `x` 写。
    pub task_box: Option<char>,
}

impl ListMarkerStyle {
    /// 无序项实际使用的子弹字符（没记过就是规范的 `-`）。
    pub fn bullet_or_default(&self) -> char {
        self.bullet.unwrap_or('-')
    }

    /// 有序项实际使用的分隔符（没记过就是规范的 `.`）。
    pub fn delimiter_or_default(&self) -> char {
        self.delimiter.unwrap_or('.')
    }

    /// 勾选中的任务项实际使用的勾选框字符（没记过就是规范的 `x`）。
    pub fn checked_task_box(&self) -> char {
        self.task_box.unwrap_or('x')
    }
}

/// 分隔线的写法：`---`、`***` 还是 `___`。显示上是同一个东西，写回时不能
/// 把用户敲的那个换成别的。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SeparatorMarker {
    #[default]
    Hyphen,
    Asterisk,
    Underscore,
}

impl SeparatorMarker {
    /// 文件里的原文写法（`***`、`______`、`--------` 等）：分隔线的长度也是
    /// 用户写法的一部分，规范化会让未编辑的行被改写。
    /// 记录在 `BlockRecord::separator_text`，序列化时原样写回。
    pub(crate) fn literal_or_default(text: Option<&str>) -> String {
        text.map(str::to_string)
            .unwrap_or_else(|| Self::Hyphen.marker_str().to_string())
    }
}

impl SeparatorMarker {
    /// 从分隔线原文认出写法；认不出（含规范 `---`）回退默认。
    pub fn detect(value: &str) -> Self {
        let trimmed = value.trim();
        if trimmed.contains('*') {
            Self::Asterisk
        } else if trimmed.contains('_') {
            Self::Underscore
        } else {
            Self::Hyphen
        }
    }

    fn marker_str(self) -> &'static str {
        match self {
            Self::Hyphen => "---",
            Self::Asterisk => "***",
            Self::Underscore => "___",
        }
    }
}

impl BlockKind {
    pub(crate) fn leading_blank_bytes(line: &str) -> usize {
        line.bytes().take_while(|byte| matches!(byte, b' ' | b'\t')).count()
    }

    /// Returns true when blocks of this kind may own child blocks in the
    /// current runtime tree.
    pub fn supports_children(&self) -> bool {
        self.is_list_item() || self.is_quote_container() || self.is_footnote_definition()
    }

    pub fn is_list_item(&self) -> bool {
        matches!(
            self,
            Self::BulletedListItem | Self::TaskListItem { .. } | Self::NumberedListItem
        )
    }

    pub fn is_numbered_list_item(&self) -> bool {
        matches!(self, Self::NumberedListItem)
    }

    pub fn is_task_list_item(&self) -> bool {
        matches!(self, Self::TaskListItem { .. })
    }

    pub fn is_code_block(&self) -> bool {
        matches!(self, Self::CodeBlock { .. })
    }

    /// Whether the right-click "Insert Table" affordance makes sense when a
    /// block of this kind is the target. Atomic/structural blocks (tables,
    /// code, math, etc.) render as self-contained widgets where inserting a
    /// table from within them is nonsensical, so they are excluded.
    pub fn allows_context_table_insert(&self) -> bool {
        !matches!(
            self,
            Self::Table
                | Self::CodeBlock { .. }
                | Self::MathBlock
                | Self::MermaidBlock
                | Self::HtmlBlock
                | Self::Comment
                | Self::RawMarkdown
                | Self::FrontMatter
        )
    }

    pub fn is_quote_container(&self) -> bool {
        matches!(self, Self::Quote | Self::Callout(_))
    }

    /// Blocks that render as self-contained widgets with no caret position
    /// after them. At the end of a rendered document they need a trailing
    /// paragraph so a rendered-first user can keep typing past the structure
    /// instead of having to drop to source mode.
    pub fn is_atomic_structural(&self) -> bool {
        matches!(
            self,
            Self::Separator
                | Self::Table
                | Self::CodeBlock { .. }
                | Self::MathBlock
                | Self::MermaidBlock
                | Self::HtmlBlock
                | Self::Comment
                | Self::RawMarkdown
                | Self::FrontMatter
        )
    }

    pub fn is_callout(&self) -> bool {
        matches!(self, Self::Callout(_))
    }

    /// Blocks edited as multi-line raw text that render as self-contained
    /// widgets (code, math, HTML, mermaid, comment, raw markdown). Exiting one
    /// downward with `Down` or `Ctrl/Cmd+Enter` needs a line below to land on.
    pub fn is_multiline_text_block(&self) -> bool {
        self.is_code_block()
            || matches!(
                self,
                Self::MathBlock
                    | Self::HtmlBlock
                    | Self::MermaidBlock
                    | Self::Comment
                    | Self::RawMarkdown
                    | Self::FrontMatter
            )
    }

    pub fn is_footnote_definition(&self) -> bool {
        matches!(self, Self::FootnoteDefinition)
    }

    pub fn callout_variant(&self) -> Option<CalloutVariant> {
        match self {
            Self::Callout(variant) => Some(*variant),
            _ => None,
        }
    }

    pub fn is_separator(&self) -> bool {
        matches!(self, Self::Separator)
    }

    pub fn can_nest_under(&self, parent: &Self) -> bool {
        if !parent.is_list_item() {
            return false;
        }

        self.is_list_item()
            || matches!(
                self,
                Self::Paragraph
                    | Self::Quote
                    | Self::Callout(_)
                    | Self::FootnoteDefinition
                    | Self::Table
                    | Self::CodeBlock { .. }
                    | Self::Comment
                    | Self::HtmlBlock
                    | Self::MathBlock
                    | Self::MermaidBlock
                    | Self::RawMarkdown
            )
    }

    pub fn newline_sibling_kind(&self) -> Self {
        if matches!(self, Self::TaskListItem { .. }) {
            Self::TaskListItem { checked: false }
        } else if self.is_list_item() {
            self.clone()
        } else if self.is_quote_container() {
            self.clone()
        } else if self.is_footnote_definition() {
            Self::Paragraph
        } else if self.is_code_block() || self.is_separator() {
            Self::Paragraph
        } else {
            Self::Paragraph
        }
    }

    /// Live-detects a Markdown prefix from user input and returns the
    /// corresponding [`BlockKind`] together with the byte count of
    /// the prefix that should be stripped.
    pub fn detect_markdown_shortcut(value: &str) -> Option<(Self, usize)> {
        if let Some(heading) = Self::heading_markdown_shortcut(value) {
            Some(heading)
        } else if let Some((checked, prefix_len)) = Self::parse_task_list_shortcut(value) {
            Some((Self::TaskListItem { checked }, prefix_len))
        } else if value.starts_with("* ") || value.starts_with("+ ") {
            Some((Self::BulletedListItem, 2))
        } else if value.starts_with("- ") {
            Some((Self::BulletedListItem, 2))
        } else if let Some(prefix_len) = Self::numbered_list_shortcut_prefix_len(value) {
            Some((Self::NumberedListItem, prefix_len))
        } else if value.starts_with("> ") {
            Some((Self::Quote, 2))
        } else {
            None
        }
    }

    /// `#`…`###### ` 加分隔符的标题快捷写法：级数 + 要剥掉的字节数。
    /// 分隔符与 `parse_atx_heading_line_with_marker` 同一套（ASCII 空格、
    /// 制表符或全角空格 U+3000）：输入法打全角、粘贴带 tab 时转换都要认。
    fn heading_markdown_shortcut(value: &str) -> Option<(Self, usize)> {
        let level = value.bytes().take_while(|byte| *byte == b'#').count();
        if !(1..=6).contains(&level) {
            return None;
        }
        let separator = value.get(level..)?.chars().next()?;
        if !matches!(separator, ' ' | '\t' | '\u{3000}') {
            return None;
        }
        Some((
            Self::Heading { level: level as u8 },
            level + separator.len_utf8(),
        ))
    }

    /// 从用户刚敲下的一行文本里读出列表记号的**写法**：`+ ` 的加号、`1)` 的括号。
    /// `detect_markdown_shortcut` 只回答「这是哪种块」，写法是它丢掉的半个信息。
    pub fn detect_list_marker_style(value: &str) -> Option<ListMarkerStyle> {
        if let Some(bullet @ ('-' | '*' | '+')) = value.chars().next()
            && value[bullet.len_utf8()..].starts_with([' ', '\t'])
        {
            // 任务项连勾选框写法一起记：用户敲的是 `- [X] `，写回不许变 `[x] `。
            let rest = &value[bullet.len_utf8() + 1..];
            let task_box = BlockKind::parse_task_list_item_prefix(rest)
                .and_then(|(box_char, _)| (box_char != ' ').then_some(box_char));
            return Some(ListMarkerStyle {
                bullet: Some(bullet),
                delimiter: None,
                task_box,
            });
        }
        let digits = value.bytes().take_while(|byte| byte.is_ascii_digit()).count();
        if digits > 0
            && let Some(delimiter @ ('.' | ')')) = value[digits..].chars().next()
            && value[digits + delimiter.len_utf8()..].starts_with([' ', '\t'])
        {
            return Some(ListMarkerStyle {
                bullet: None,
                delimiter: Some(delimiter),
                task_box: None,
            });
        }
        None
    }

    pub fn parse_atx_heading_line(line: &str) -> Option<(u8, String)> {
        Self::parse_atx_heading_line_with_marker(line)
            .map(|(level, content, _marker_len)| (level, content))
    }

    /// 同 `parse_atx_heading_line`，另外给出**内容在这一行里从第几个字节开始**。
    ///
    /// 记号（含它后面的那个空格与本行前导缩进）占几位是文件里的事实，按模型拼
    /// `# ` 会算错：缩进过的 `  # 标题` 内容在第 3 个字节。读侧的块内偏移靠它。
    ///
    /// 行首允许一个 U+FEFF（BOM）：解码层本该剥掉它，但「隐形的前导字符」不该让
    /// 首行标题认不出来。这里把它并进记号宽度（`marker_len` 含这 3 字节），字节账
    /// 与文件仍然对齐；把 BOM 贴回磁盘是解码/保存那一层的职责（`FileShape`）。
    pub fn parse_atx_heading_line_with_marker(line: &str) -> Option<(u8, String, usize)> {
        let trimmed_end = line.trim_end();
        let (bom_len, body) = match trimmed_end.strip_prefix('\u{feff}') {
            Some(rest) => ('\u{feff}'.len_utf8(), rest),
            None => (0, trimmed_end),
        };
        let leading_spaces = body.bytes().take_while(|b| *b == b' ').count();
        if leading_spaces > 3 {
            return None;
        }

        let rest = &body[leading_spaces..];
        let level = rest.bytes().take_while(|b| *b == b'#').count();
        if !(1..=6).contains(&level) {
            return None;
        }

        // 分隔符 = ASCII 空格 / 制表符 / 全角空格（U+3000，输入法把「# 后的
        // 空格」打成全角）。宽度按字节并进 marker_len：块内偏移与文件字节账
        // 才对得上。
        let separator = rest[level..]
            .chars()
            .next()
            .filter(|ch| matches!(ch, ' ' | '\t' | '\u{3000}'))?;
        let content = &rest[level + separator.len_utf8()..];
        let marker_len = bom_len + leading_spaces + level + separator.len_utf8();
        let mut content = content.trim_end().to_string();
        // 闭合井号只认 ASCII 空格前缀：导出侧这版 pulldown 对「tab 或全角 +
        // 闭合井号」同样不剥（实测），应用侧剥了反而与导出断成两半。
        if let Some(closing_hash_start) = content.rfind(' ')
            && content[closing_hash_start + 1..]
                .chars()
                .all(|ch| ch == '#')
        {
            content.truncate(closing_hash_start);
            content = content.trim_end().to_string();
        }

        Some((level as u8, content, marker_len))
    }

    pub fn parse_setext_underline(line: &str) -> Option<u8> {
        let trimmed_end = line.trim_end();
        let leading_spaces = trimmed_end.bytes().take_while(|b| *b == b' ').count();
        if leading_spaces > 3 {
            return None;
        }

        let rest = &trimmed_end[leading_spaces..];
        // CommonMark 只要求至少一个字符：`Title\n=` 是一级标题、`Title\n--` 是
        // 二级标题。以前这里卡三个字符，这两种写法退化成了带下划线的段落文本。
        if rest.is_empty() {
            return None;
        }

        if rest.bytes().all(|b| b == b'=') {
            Some(1)
        } else if rest.bytes().all(|b| b == b'-') {
            Some(2)
        } else {
            None
        }
    }

    /// 围栏行的缩进口径：行首最多三格空格。四格（或制表符）就是缩进代码块的**内容**，
    /// 开栏与闭合栏两边都按它判——这是围栏行唯一的一处缩进规则。
    pub fn strip_code_fence_indent(line: &str) -> Option<&str> {
        let indent = line.bytes().take_while(|byte| *byte == b' ').count();
        (indent <= 3).then_some(&line[indent..])
    }

    /// 这一行是不是 `marker` 那个开栏的闭合行：缩进不超三格、记号同族、长度不短于开栏、
    /// 记号之后只剩空白。
    ///
    /// 开栏那一侧是 [`Self::parse_code_fence_opening`]（`parse_opening_fence` 会把行首
    /// 缩进剥掉再交给它）。块树、大纲与 mermaid 三处都从这一对走：各写各的必然漂成
    /// 「四格缩进的 ``` 在大纲里算闭合、在块树里算内容」。
    pub fn closes_code_fence(line: &str, marker: char, len: usize) -> bool {
        Self::closing_code_fence_run(line)
            .is_some_and(|(run_marker, run)| run_marker == marker && run >= len)
    }

    /// 这一行是不是一条完整的围栏游程？是就给出（记号, 长度）。
    ///
    /// 闭合判据与围栏前瞻的记账共用它：两边各自数一遍游程必然漂。
    pub fn closing_code_fence_run(line: &str) -> Option<(char, usize)> {
        let trimmed = Self::strip_code_fence_indent(line)?.trim_end();
        let marker = trimmed.chars().next()?;
        if !matches!(marker, '`' | '~') {
            return None;
        }
        let run = trimmed.chars().take_while(|character| *character == marker).count();
        (run >= 3 && run == trimmed.chars().count()).then_some((marker, run))
    }

    pub fn parse_code_fence_opening(value: &str) -> Option<CodeFenceOpening> {
        let trimmed = value.trim_end();
        let ch = trimmed.chars().next()?;
        if ch != '`' && ch != '~' {
            return None;
        }

        let len = trimmed.chars().take_while(|&c| c == ch).count();
        if len < 3 {
            return None;
        }

        let rest = &trimmed[ch.len_utf8() * len..];
        if ch == '`' && rest.contains('`') {
            return None;
        }

        let language = rest.trim();
        Some(CodeFenceOpening {
            ch,
            len,
            language: if language.is_empty() {
                None
            } else {
                Some(language.to_string().into())
            },
        })
    }

    pub fn parse_separator_line(value: &str) -> bool {
        let trimmed_end = value.trim_end();
        let leading_spaces = trimmed_end.bytes().take_while(|b| *b == b' ').count();
        if leading_spaces > 3 {
            return false;
        }

        let rest = &trimmed_end[leading_spaces..];
        let mut marker = None;
        let mut marker_count = 0usize;
        for ch in rest.chars() {
            if ch == ' ' {
                continue;
            }
            if !matches!(ch, '-' | '*' | '_') {
                return false;
            }
            if let Some(existing) = marker {
                if existing != ch {
                    return false;
                }
            } else {
                marker = Some(ch);
            }
            marker_count += 1;
        }

        marker_count >= 3
    }

    /// Parses a task-list marker at the start of list-item content.
    ///
    /// Accepted forms are `[ ]`, `[x]`, and `[X]`, optionally followed by a
    /// space or tab before the item text. An empty title is also valid.
    /// 解析任务项勾选框前缀，返回 (勾选框字符, 前缀字节数)。勾选框字符
    /// `' '`/`'x'`/`'X'` 是原文写法的唯一出处，调用方按它记 `task_box`。
    pub fn parse_task_list_item_prefix(value: &str) -> Option<(char, usize)> {
        let bytes = value.as_bytes();
        if bytes.len() < 3 || bytes[0] != b'[' || bytes[2] != b']' {
            return None;
        }

        let box_char = match bytes[1] {
            b' ' => ' ',
            b'x' => 'x',
            b'X' => 'X',
            _ => return None,
        };

        if bytes.len() == 3 {
            return Some((box_char, 3));
        }

        if matches!(bytes[3], b' ' | b'\t') {
            Some((box_char, 4))
        } else {
            None
        }
    }

    fn parse_task_list_shortcut(value: &str) -> Option<(bool, usize)> {
        let rest = value.strip_prefix("- ")?;
        let (box_char, prefix_len) = Self::parse_task_list_item_prefix(rest)?;
        Some((box_char != ' ', 2 + prefix_len))
    }

    fn numbered_list_shortcut_prefix_len(value: &str) -> Option<usize> {
        let digit_len = value.bytes().take_while(|b| b.is_ascii_digit()).count();
        if !(1..=9).contains(&digit_len) {
            return None;
        }

        let marker = *value.as_bytes().get(digit_len)?;
        if !matches!(marker, b'.' | b')') {
            return None;
        }

        let separator = *value.as_bytes().get(digit_len + 1)?;
        matches!(separator, b' ' | b'\t').then_some(digit_len + 2)
    }
}

/// Persistent data of a block independent of the editor runtime.
///
/// Holds the block's identity, kind, inline-formatted title, and tree
/// references (parent/children via UUID). Raw-preserved Markdown keeps its
/// original source in `raw_fallback` so it round-trips through save/load
/// losslessly.
#[derive(Debug, Clone)]
pub struct BlockRecord {
    pub id: Uuid,
    pub kind: BlockKind,
    /// 当前源码投影的种类；块就地换种类后，编辑器必须重新确认相邻解析边界。
    pub(crate) source_kind: BlockKind,
    pub title: InlineTextTree,
    pub table: Option<std::sync::Arc<TableData>>,
    pub html: Option<HtmlDocument>,
    pub parent: Option<Uuid>,
    pub content: Vec<Uuid>,
    pub raw_fallback: Option<String>,
    /// 列表项自己写的记号（`+`/`*`/`-`、`.`/`)`）。见 [`ListMarkerStyle`]。
    pub list_marker: ListMarkerStyle,
    /// 根级列表项第一行的完整前缀原文（缩进 + 记号 + 记号后的空白/勾选框）。
    /// `-\t项`、`  -  项` 这类写法按原文写回，不按「每级两格 + 一个空格」重拼。
    pub list_marker_prefix: Option<SharedString>,
    /// 有序项在原文里写下的起始号（`5. 一` 的 5）。`None` 是「没记」（新建/拆出来的项，
    /// 或无序项），序号按所在族往上数。带着它，界面才不至于把「从 5 起跳」的一族数回 1。
    pub list_start: Option<usize>,
    pub separator_marker: SeparatorMarker,
    /// 这一块的内容每一行，在自己那一行里**让开了几个字节**（本块的记号，如
    /// `# `、`- `、`> `；键在解析期由剥记号的那段代码顺手记下，不是事后拿文件行
    /// 与模型行比出来的）。空表是「解析器没记」，位置换算退回按文件量。
    /// 记号宽度是文件里的事实：按模型拼（`# `、列表每级两个空格）在缩进过的标题、
    /// `#标题` 这类写法上整体漂一位，字就落进别的字节里。
    pub source_line_prefixes: Vec<u32>,
    /// 这一块挂在容器里时，**它前面那段空行**在文件里占几个字节（每行连自己那个换行一起算）。
    /// 0 是「上面就是紧挨着的一行」或「解析器没记」。位置换算把兄弟块之间的接缝一律算成
    /// 一个换行，可项的正文与续段之间在文件里隔着空行（`- 外甲` 空一行 `  内乙`）——少算
    /// 那几位，续段的起点就抬到上一行的换行上，打字会写进空行里。空行的字节是解析器一眼
    /// 看见的事实，跟着记下来。
    pub source_separator_bytes: u32,
    /// 代码围栏的开行与闭合行各自让开几字节（文件里的缩进位数）。解析期认出围栏时
    /// 就知道这两个数；`None` 是「不是围栏代码块，或没记」。缩进代码块没有这两行。
    pub source_fence_lines: Option<(u32, u32)>,
    /// 这一块在文件里是**缩进代码块**（四格或制表符，没有围栏行）。认族靠的是解析器
    /// 走的那条分支，不是「账上有没有记号宽度」——账会因为重新落笔而缺，缺了就把这一族
    /// 拼成带围栏的形状，等于在按键路径上换了用户的写法。
    pub code_is_indented: bool,
    /// 这一块的模型文本只有公式正文，两行围栏由序列化那一侧补回来（见
    /// [`BlockRecord::math_body`]）。`false` 是其余形状：模型文本就是原文区域，
    /// 整段可编辑（单行 `$$x^2$$`、闭合行带尾文、缩进或容器里的写法）。
    pub(crate) math_body_only: bool,
    /// 标注头 `[!...]` 里那一串照用户写的样子存（`note` 与 `NOTE` 是两种写法）。
    /// `None` 是「没记」，序列化退回规范形状；「格式化文档」把它清成 `None`。
    pub callout_marker: Option<SharedString>,
    /// 项标记后直接跟公式（`- $$…$$`）时，公式本来长在标记行上：序列化把子块公式
    /// 首行并回项标记行、续行用子块缩进，不然项先落一行空标题（`- `）再缩进落公式，
    /// 往返多出一个空标题行。只在解析期认出这一族时置位。
    pub(crate) math_on_marker_line: bool,
    /// Setext 标题的下划线原文（`Title\n===` 的 `===` 那一整行，含缩进与尾随空白）。
    /// ATX 是规范写法，但文件里写的是 setext：写回照抄这一行，未编辑的标题才不换
    /// 形状。`None` 是「不是 setext 或没记」，序列化落规范的 `#` 形状。
    pub setext_underline: Option<String>,
    /// 引用每行的**本层**记号宽度（`>` 与它后面的空白；懒续行记 0）。
    /// `source_line_prefixes` 记的是含容器继承的绝对宽度，序列化时父层还会
    /// 补自己的前缀，只有本层宽度才能逐层拼回原文；两者不能混用。
    /// `None` 是「不是引用或没记」，序列化退回规范的 `> ` 形状。
    pub quote_marker_widths: Option<Vec<u32>>,
    /// 分隔线在文件里的原文字节（`***`、`______`、`--------`）：未编辑的行
    /// 保存时必须逐字节还原，不能统一写成 `---`。
    pub separator_text: Option<SharedString>,
    /// 单行引用的原文字节（含 `>` 后的空格与缩进）：空引用的尾随空格只有原文
    /// 知道，补成规范 `> ` 会改写未编辑的行。
    pub quote_literal: Option<SharedString>,
    /// 标题树版本：每次 `set_title` 递增。markdown 序列化备忘键就靠它，
    /// 块自己的 markdown 只在自己被改时重算（P2：序列化曾占每键成本大半）。
    title_revision: u64,
    /// markdown 输出备忘：(标题树版本, markdown)。`RefCell` 以便 `&self` 读取路径
    /// 命中。（序列化是纯函数，版本不对就重算，不存在脏读风险。）
    markdown_memo: std::cell::RefCell<Option<(u64, String)>>,
}

impl BlockRecord {
    /// 清掉「代码族」两本账：围栏行范围与「文件里本来是四格缩进」。换出代码
    /// 块的**所有**入口（set_kind_in_place、convert_to_paragraph、
    /// enter_code_block）都必须走这一处——留着的话下一次序列化仍按代码族
    /// 形状落笔（正文被包回围栏、或补回缩进），用户刚打的 ``` 会被吃掉。
    pub(crate) fn clear_code_family_books(&mut self) {
        self.code_is_indented = false;
        self.source_fence_lines = None;
    }

    pub fn new(kind: BlockKind, title: InlineTextTree) -> Self {
        let mut record = Self {
            id: Uuid::new_v4(),
            source_kind: kind.clone(),
            kind,
            title,
            table: None,
            html: None,
            parent: None,
            content: Vec::new(),
            raw_fallback: None,
            list_marker: ListMarkerStyle::default(),
            list_marker_prefix: None,
            list_start: None,
            separator_marker: SeparatorMarker::default(),
            source_line_prefixes: Vec::new(),
            source_separator_bytes: 0,
            source_fence_lines: None,
            code_is_indented: false,
            math_body_only: false,
            callout_marker: None,
            math_on_marker_line: false,
            setext_underline: None,
            quote_marker_widths: None,
            separator_text: None,
            quote_literal: None,
            title_revision: 0,
            markdown_memo: std::cell::RefCell::new(None),
        };
        record.sync_raw_fallback();
        record
    }

    pub fn with_plain_text(kind: BlockKind, text: impl Into<String>) -> Self {
        Self::new(kind, InlineTextTree::plain(text.into()))
    }

    /// 经典形状的公式块（`$$` 行、正文、`$$` 行，两行顶格）：模型里只存正文。
    ///
    /// 两行围栏归结构，由 [`BlockRecord::sync_raw_fallback`] 与写回那一侧按
    /// [`crate::components::latex::compose_display_math_region`] 补回来——
    /// 与代码块同一条路：代码块的围栏也删不掉，因为模型里根本没有它们。
    pub(crate) fn math_body(body: impl Into<String>) -> Self {
        let mut record = Self::with_plain_text(BlockKind::MathBlock, body);
        record.math_body_only = true;
        record.sync_raw_fallback();
        record
    }


    pub fn paragraph(text: impl Into<String>) -> Self {
        Self::with_plain_text(BlockKind::Paragraph, text)
    }

    pub fn raw_markdown(markdown: impl Into<String>) -> Self {
        let markdown = markdown.into();
        let mut record = Self::with_plain_text(BlockKind::RawMarkdown, markdown.clone());
        record.raw_fallback = Some(markdown);
        record
    }

    pub fn front_matter(markdown: impl Into<String>) -> Self {
        let markdown = markdown.into();
        let mut record = Self::with_plain_text(BlockKind::FrontMatter, markdown.clone());
        record.raw_fallback = Some(markdown);
        record
    }

    pub fn comment(markdown: impl Into<String>) -> Self {
        let markdown = markdown.into();
        let mut record = Self::with_plain_text(BlockKind::Comment, markdown.clone());
        record.raw_fallback = Some(markdown);
        record
    }

    pub fn html(markdown: impl Into<String>) -> Self {
        let markdown = markdown.into();
        let html = parse_html_document(&markdown);
        let mut record = Self::with_plain_text(BlockKind::HtmlBlock, markdown.clone());
        record.html = Some(html);
        record.raw_fallback = Some(markdown);
        record
    }

    pub fn math(markdown: impl Into<String>) -> Self {
        let markdown = markdown.into();
        let mut record = Self::with_plain_text(BlockKind::MathBlock, markdown.clone());
        record.raw_fallback = Some(markdown);
        record
    }

    pub fn mermaid(markdown: impl Into<String>) -> Self {
        let markdown = markdown.into();
        let mut record = Self::with_plain_text(BlockKind::MermaidBlock, markdown.clone());
        record.raw_fallback = Some(markdown);
        record
    }

    pub fn table(table: TableData) -> Self {
        let mut record = Self::new(BlockKind::Table, InlineTextTree::plain(String::new()));
        record.table = Some(table.into());
        record
    }

    pub fn set_title(&mut self, title: InlineTextTree) {
        self.title = title;
        self.title_revision = self.title_revision.wrapping_add(1);
        self.sync_raw_fallback();
    }

    /// 把这份记录里「用户自己写的记号」清成默认写法：列表记号（`+`/`1)`）与行内强调
    /// 记号（`__`），表格连带每一格。显式「格式化文档」专用，见
    /// [`InlineTextTree::reset_emphasis_markers`]。
    ///
    /// 走 [`Self::set_title`] 而不是就地改树：markdown 备忘按 `title_revision` 缓存，
    /// 版本号不动就会把旧写法继续交出去。
    pub fn canonicalize_writing_style(&mut self) {
        self.list_marker = ListMarkerStyle::default();
        self.list_marker_prefix = None;
        self.list_start = None;
        self.callout_marker = None;
        self.math_on_marker_line = false;
        self.setext_underline = None;
        self.quote_marker_widths = None;
        let mut title = self.title.clone();
        title.reset_emphasis_markers();
        self.set_title(title);
        if let Some(table) = self.table.as_mut().map(std::sync::Arc::make_mut) {
            for cell in table.header.iter_mut() {
                cell.reset_emphasis_markers();
            }
            for row in table.rows.iter_mut() {
                for cell in row.iter_mut() {
                    cell.reset_emphasis_markers();
                }
            }
        }
    }

    /// Export the block title as Markdown: fragment style flags are
    /// serialized back to delimiter markers via [`InlineTextTree::serialize_markdown`].
    ///
    /// 按 [`Self::title_revision`] 备忘：整篇序列化时每个未改动的块直接拿上次
    /// 结果，1 MiB 文档的序列化从 416ms 降到只算被改的那几块。
    pub fn title_markdown(&self) -> String {
        if let Some((revision, markdown)) = self.markdown_memo.borrow().as_ref()
            && *revision == self.title_revision
        {
            return markdown.clone();
        }
        let markdown = self.title.serialize_markdown();
        *self.markdown_memo.borrow_mut() = Some((self.title_revision, markdown.clone()));
        markdown
    }

    /// Returns true for block kinds that keep their original source text
    /// in `raw_fallback` because they are preserved as opaque Markdown.
    pub fn kind_uses_raw_fallback(&self) -> bool {
        matches!(
            self.kind,
            BlockKind::RawMarkdown
                | BlockKind::FrontMatter
                | BlockKind::Comment
                | BlockKind::HtmlBlock
                | BlockKind::MathBlock
                | BlockKind::MermaidBlock
        )
    }

    /// Serialize this block back to a single Markdown line, including
    /// indentation for nested blocks and list ordinal for numbered items.
    /// Raw-preserved blocks produce their fallback text when at depth 0.
    pub fn markdown_line(&self, depth: usize, list_ordinal: Option<usize>) -> String {
        self.markdown_line_with_root(depth, list_ordinal, true)
    }

    /// 根下列表项的缩进：`source_line_prefixes` 的首项是「缩进 + 记号」的
    /// 绝对宽度，减掉本层记号宽度就是原文缩进；嵌套项（depth > 0）靠它
    /// 保住 4 格这类非规范写法，不再一律按每级两格重拼。
    fn list_indentation_for_output(&self, depth: usize, at_root: bool) -> String {
        if at_root
            && depth > 0
            && let Some(marker_prefix) = self.list_marker_prefix.as_ref()
            && let Some(columns) = self.source_line_prefixes.first().copied()
        {
            let marker_columns = marker_prefix.chars().count() as u32;
            if columns >= marker_columns {
                return " ".repeat((columns - marker_columns) as usize);
            }
        }
        "  ".repeat(depth)
    }

    /// `at_root` = 这一块直接落在文档根上（quote_depth == 0）：只有那时
    /// `source_line_prefixes` 才是「本层」的续行缩进，容器子块里它是绝对账。
    pub(crate) fn markdown_line_with_root(
        &self,
        depth: usize,
        list_ordinal: Option<usize>,
        at_root: bool,
    ) -> String {
        let indentation = "  ".repeat(depth);
        let title_markdown = self.title_markdown_for_output();
        match self.kind {
            BlockKind::Paragraph => indent_multiline(&title_markdown, &indentation),
            BlockKind::Separator => {
                SeparatorMarker::literal_or_default(self.separator_text.as_deref())
            }
            BlockKind::Heading { level } => {
                format!(
                    "{indentation}{} {title_markdown}",
                    "#".repeat(level as usize)
                )
            }
            BlockKind::BulletedListItem => {
                let indentation = self.list_indentation_for_output(depth, at_root);
                // 原文前缀是「本层」的（子块解析前已被父级 dedent），补回层级
                // 缩进即可；没有原文账的新建项仍写规范记号。
                let prefix = self
                    .list_marker_prefix
                    .as_ref()
                    .filter(|_| depth == 0 || at_root)
                    .map(|prefix| format!("{indentation}{prefix}"))
                    .unwrap_or_else(|| {
                        format!("{indentation}{} ", self.list_marker.bullet_or_default())
                    });
                prefixed_multiline_with_recorded_indent(
                    self,
                    &title_markdown,
                    &prefix,
                    &format!("{indentation}  "),
                    at_root,
                )
            }
            BlockKind::TaskListItem { checked } => {
                let box_char = if checked {
                    self.list_marker.checked_task_box()
                } else {
                    ' '
                };
                // 原文前缀里的勾选框要跟当前状态一致：勾选/取消之后那一格变了，
                // 不能把导入时记下的旧 `[ ]` 原样写回去。
                let indentation = self.list_indentation_for_output(depth, at_root);
                let prefix = self
                    .list_marker_prefix
                    .as_ref()
                    .filter(|_| depth == 0 || at_root)
                    .filter(|prefix| {
                        prefix.rfind('[').and_then(|start| {
                            prefix[start + 1..].find(']').and_then(|end| {
                                prefix[start + 1..start + 1 + end].chars().next()
                            })
                        }) == Some(box_char)
                    })
                    .map(|prefix| format!("{indentation}{prefix}"))
                    .unwrap_or_else(|| {
                        format!(
                            "{indentation}{} [{box_char}] ",
                            self.list_marker.bullet_or_default()
                        )
                    });
                prefixed_multiline_with_recorded_indent(
                    self,
                    &title_markdown,
                    &prefix,
                    &format!("{indentation}      "),
                    at_root,
                )
            }
            BlockKind::NumberedListItem => {
                let ordinal = list_ordinal.unwrap_or(1);
                let delimiter = self.list_marker.delimiter_or_default();
                let indentation = self.list_indentation_for_output(depth, at_root);
                // 序号本身会按列表组重排，但分隔符后的空白是用户写法：
                // 从原文前缀里取分隔符之后那一段照抄。
                let gap = self
                    .list_marker_prefix
                    .as_ref()
                    .filter(|_| depth == 0 || at_root)
                    .and_then(|prefix| {
                        prefix
                            .rfind(delimiter)
                            .map(|index| prefix[index + delimiter.len_utf8()..].to_string())
                    })
                    .unwrap_or_else(|| " ".to_string());
                prefixed_multiline_with_recorded_indent(
                    self,
                    &title_markdown,
                    &format!("{indentation}{ordinal}{delimiter}{gap}"),
                    &format!("{indentation}   "),
                    at_root,
                )
            }
            BlockKind::Quote => prefixed_multiline(
                &CalloutVariant::escape_plain_quote_header(&title_markdown),
                &format!("{indentation}> "),
                &format!("{indentation}> "),
            ),
            BlockKind::Callout(variant) => format!(
                "{indentation}> {}",
                variant.header_markdown(&title_markdown)
            ),
            BlockKind::FootnoteDefinition => {
                format!("{indentation}[^{}]: ", self.title.visible_text())
            }
            BlockKind::Table => String::new(),
            BlockKind::CodeBlock { .. } => title_markdown,
            BlockKind::RawMarkdown
            | BlockKind::FrontMatter
            | BlockKind::Comment
            | BlockKind::HtmlBlock
            | BlockKind::MathBlock
            | BlockKind::MermaidBlock => {
                if depth == 0 {
                    self.raw_fallback.clone().unwrap_or(title_markdown)
                } else {
                    indent_multiline(
                        &self.raw_fallback.clone().unwrap_or(title_markdown),
                        &indentation,
                    )
                }
            }
        }
    }

    fn title_markdown_for_output(&self) -> String {
        let visible = self.title.visible_text();
        if self.can_present_title_as_standalone_image()
            && parse_standalone_image(&visible).is_some()
        {
            return visible;
        }

        self.title_markdown()
    }

    fn can_present_title_as_standalone_image(&self) -> bool {
        matches!(
            self.kind,
            BlockKind::Paragraph
                | BlockKind::BulletedListItem
                | BlockKind::NumberedListItem
                | BlockKind::TaskListItem { .. }
        )
    }

    fn sync_raw_fallback(&mut self) {
        if self.kind_uses_raw_fallback() {
            let text = self.title.visible_text().to_string();
            // 经典形状的公式块：模型文本只有正文，原文区域得把两行围栏补回来——
            // 渲染与整篇序列化读的都是 `raw_fallback`（见 `render_math_content` 与
            // `collect_single_block_markdown_lines`）。
            let body_only = self.math_body_only && self.kind == BlockKind::MathBlock;
            self.raw_fallback = Some(if body_only {
                crate::components::latex::compose_display_math_region(&text)
            } else {
                text
            });
            if self.kind == BlockKind::HtmlBlock {
                self.html = self
                    .raw_fallback
                    .as_ref()
                    .map(|raw| parse_html_document(raw));
            }
        } else {
            self.raw_fallback = None;
            self.html = None;
        }
    }
}

fn indent_multiline(content: &str, indentation: &str) -> String {
    content
        .split('\n')
        .map(|line| format!("{indentation}{line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// 列表项的多行写法：首行用调用方给的前缀；根级续行的缩进取解析期记账
/// （`source_line_prefixes`，第 0 项是首行），没有记账时退回默认缩进。
fn prefixed_multiline_with_recorded_indent(
    record: &BlockRecord,
    content: &str,
    first_prefix: &str,
    default_continuation: &str,
    use_recorded_indent: bool,
) -> String {
    let mut lines = content.split('\n');
    let mut rendered = String::new();
    if let Some(first) = lines.next() {
        rendered.push_str(first_prefix);
        rendered.push_str(first);
    }
    for (index, line) in lines.enumerate() {
        rendered.push('\n');
        let recorded = use_recorded_indent
            .then(|| record.source_line_prefixes.get(index + 1).copied())
            .flatten();
        match recorded {
            Some(width) => rendered.push_str(&" ".repeat(width as usize)),
            None => rendered.push_str(default_continuation),
        }
        rendered.push_str(line);
    }
    rendered
}

fn prefixed_multiline(content: &str, first_prefix: &str, continuation_prefix: &str) -> String {
    let mut lines = content.split('\n');
    let mut rendered = String::new();
    if let Some(first) = lines.next() {
        rendered.push_str(first_prefix);
        rendered.push_str(first);
    }

    for line in lines {
        rendered.push('\n');
        rendered.push_str(continuation_prefix);
        rendered.push_str(line);
    }

    rendered
}

/// Image payload extracted from GPUI's clipboard abstraction.
///
/// File-manager copies are usually represented as local paths, while bitmap
/// copies from image editors or browsers arrive as encoded image bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PastedImageSource {
    ClipboardImage(Image),
    LocalPath(PathBuf),
}

/// GPUI 事件延迟派发；只传改动前的坐标与行形状，不复制正文。
#[derive(Debug, Clone)]
pub struct BlockUndoSelection {
    pub content_range: std::ops::Range<usize>,
    pub reversed: bool,
    pub source: BlockUndoSource,
}

#[derive(Debug, Clone)]
pub enum BlockUndoSource {
    Inline {
        kind: BlockKind,
        source_line_prefixes: Vec<u32>,
        line_indents: Vec<usize>,
    },
    Lines(BlockUndoLineSelection),
}

#[derive(Debug, Clone)]
pub struct BlockUndoLineSelection {
    pub start: BlockUndoLinePosition,
    pub end: BlockUndoLinePosition,
    pub first_body_line: usize,
    pub source_line_prefixes: Vec<u32>,
    pub quote_depth: usize,
}

#[derive(Debug, Clone)]
pub struct BlockUndoLinePosition {
    pub line: usize,
    pub column: usize,
    pub indentation: usize,
}

/// Events emitted by a block to its parent editor when structural
/// changes or focus transfers are needed that the block cannot handle alone.
///
/// The Editor subscribes to these events on every block via
/// `cx.subscribe(&block, Self::on_block_event)`.
#[derive(Debug, Clone)]
pub enum BlockEvent {
    /// 将修改前的选择交给编辑器，派发时不得再读取已变化的块选择。
    PrepareUndo {
        kind: UndoCaptureKind,
        selection: BlockUndoSelection,
    },
    /// The block's content or kind changed; the editor should mark the
    /// document dirty and optionally scroll to keep the block visible.
    Changed,
    /// 组合结束可能不改任何字节，撤销与保存仍需收到状态变化。
    CompositionChanged,
    CancelComposition,
    /// The heading's fold chevron was clicked (roadmap C7). The editor flips
    /// `folded` and re-renders; view-only state, so the document is not
    /// marked dirty.
    RequestToggleFold,
    /// Shift+↑/↓：块内纵向落点由块自己算（`target_offset`）；已经在本块
    /// 首/末视觉行时（`None`）由编辑器把选区延伸到相邻块。
    RequestSelectVertical {
        direction: i32,
        preferred_x: f32,
        target_offset: Option<usize>,
    },
    /// A `[TOC]` entry was clicked (roadmap C2): jump to that heading line.
    RequestJumpToHeadingLine { line: usize },
    /// The user pressed Enter; a new block should be created after this
    /// one with the given trailing text.
    RequestNewline {
        trailing: InlineTextTree,
        source_already_mutated: bool,
    },
    /// The user pressed Enter on a callout header; the editor should ensure
    /// the callout owns a body entry and move focus into it.
    RequestEnterCalloutBody,
    /// The user requested a quote-group break at the current quote depth.
    /// The editor should insert a new empty quote group at the current depth,
    /// with whatever separator structure is required by Markdown at that level.
    RequestQuoteBreak,
    /// The user requested to exit the current callout into a plain text block.
    /// The editor should insert the separator structure needed to end the
    /// surrounding quote group, then focus a plain paragraph entry below it.
    RequestCalloutBreak,
    /// The user pressed Backspace at the start of this block; its entire
    /// content should be appended to the previous block.
    RequestMergeIntoPrev { content: InlineTextTree },
    /// 源码分块文档中，用户在块尾按了 Delete（前向删除）：下一个块的
    /// 内容应并入本块（删掉块边界换行）。
    RequestMergeFromNext,
    /// A multi-line paste was detected; the editor must split the pasted
    /// lines into separate blocks and re-attach the leading/trailing text
    /// to the correct positions.
    RequestPasteMultiline {
        leading: InlineTextTree,
        lines: Vec<String>,
        trailing: InlineTextTree,
    },
    /// An image-like clipboard payload was pasted. The editor resolves
    /// storage preferences and inserts either an image block or image text.
    RequestPasteImage {
        leading: InlineTextTree,
        source: PastedImageSource,
        trailing: InlineTextTree,
    },
    /// 块级路径需要弹一条应用内提示（标题/正文已本地化）。
    RequestShowMessage {
        title: SharedString,
        detail: SharedString,
    },
    /// Replace the current editor-level cross-block selection with text
    /// submitted through the focused block input handler.
    RequestReplaceCrossBlockSelection {
        text: String,
        selected_range_relative: Option<Range<usize>>,
        mark_inserted_text: bool,
        undo_kind: UndoCaptureKind,
    },
    /// Ctrl/Cmd+A was pressed in rendered editing. The editor decides whether
    /// this press selects the focused block or upgrades to all rendered blocks.
    RequestRenderedSelectAll,
    /// Tab pressed in list context; increase the current block's nesting when
    /// the previous visible block can adopt it.
    RequestIndent,
    /// Shift-Tab pressed in list context; lift the current block out one level.
    RequestOutdent,
    /// Backspace on a nested list item should remove its marker first,
    /// degrading it into a direct list-child paragraph at the same depth.
    RequestDowngradeNestedListItemToChildParagraph,
    /// Toggle the checked state of a task-list item.
    ToggleTaskChecked,
    /// 双击数学块（或其它入口）：编辑器应为本块打开公式编辑器弹窗
    /// （独立编辑窗口：草稿输入 + 实时预览 + 符号面板，应用时写回本块）。
    RequestFormulaEditor,
    /// 在独立的预览浮层中查看图表，保留正文的编辑位置。
    RequestMermaidPreview { markdown: String },
    /// A `[[wikilink]]` was clicked; open the named workspace file, creating
    /// it when missing (roadmap C3).
    RequestOpenWikilink {
        target: String,
    },
    /// 打开被点击的行内链接目标（`open_target` 是解析后的落点）。
    /// 编辑器直接跳转，不再弹确认框。
    RequestOpenLink { open_target: String },
    /// Jump from a rendered footnote reference to the corresponding
    /// in-place footnote definition block.
    RequestJumpToFootnoteDefinition { id: String },
    /// Jump from an in-place footnote definition back to its first reference.
    RequestJumpToFootnoteBackref { id: String },
    /// Move focus horizontally across native table cells.
    RequestTableCellMoveHorizontal { delta: i32 },
    /// Move focus vertically across native table cells.
    RequestTableCellMoveVertical { delta: i32 },
    /// 点在表格块自身的 padding/缩进区（宿主体外）：把焦点送进表格，
    /// `from_top` 决定从表头还是末行走。
    RequestFocusTableEntry { from_top: bool },
    /// A native table axis handle was entered or left by the pointer.
    /// `hovered` distinguishes the two so the editor can ignore a leave
    /// that arrives after an adjacent handle has already taken the preview.
    RequestTableAxisPreview {
        kind: TableAxisKind,
        index: usize,
        hovered: bool,
    },
    /// Select one native table row or column for batch operations.
    RequestSelectTableAxis { kind: TableAxisKind, index: usize },
    /// Open the axis context menu for a native table row or column.
    RequestOpenTableAxisMenu {
        kind: TableAxisKind,
        index: usize,
        position: Point<Pixels>,
    },
    /// Open the cell context menu for a native table cell.
    RequestOpenTableCellMenu {
        row: usize,
        column: usize,
        position: Point<Pixels>,
    },
    /// Cursor reached the top of this block; move focus to the previous
    /// visible block, preserving the preferred horizontal position.
    RequestFocusPrev { preferred_x: Option<f32> },
    /// Cursor reached the bottom of this block; move focus to the next
    /// visible block, preserving the preferred horizontal position.
    RequestFocusNext { preferred_x: Option<f32> },
    /// Move focus to the start of the previous visible block.
    RequestBlockUp,
    /// Move focus to the start of the next visible block.
    RequestBlockDown,
    /// This block should be deleted (empty and backspace/delete pressed).
    RequestDelete,
    /// The user clicked this block; notify siblings so they re-render
    /// in display mode.
    RequestFocus,
}

/// Undo coalescing category captured before a mutation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UndoCaptureKind {
    /// Text edits that may merge with adjacent typing within the coalescing window.
    CoalescibleText,
    /// An in-progress input-method composition, which must remain one undo step
    /// regardless of how long the candidate window stays open.
    ImeComposition,
    /// The commit or cancellation that ends an input-method composition.
    ImeCompositionCommit,
    /// Structural or discrete edits that always form their own undo entry.
    NonCoalescible,
}


#[cfg(test)]
mod tests;
