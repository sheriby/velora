use super::*;

/// Result of a visible-text replacement operation, containing the
/// normalized tree and a mapping from pre-edit visible offsets to
/// post-edit tree offsets.
#[derive(Clone, Debug)]
pub struct InlineEditResult {
    pub tree: InlineTextTree,
    pub(crate) visible_to_normalized: Vec<usize>,
}

impl InlineEditResult {
    pub fn map_offset(&self, offset: usize) -> usize {
        self.visible_to_normalized
            .get(offset.min(self.visible_to_normalized.len().saturating_sub(1)))
            .copied()
            .unwrap_or(0)
    }

    pub fn map_range(&self, range: &Range<usize>) -> Range<usize> {
        self.map_offset(range.start)..self.map_offset(range.end)
    }
}

pub(crate) struct InlineSourceOffsetMap {
    pub markdown: String,
    pub markdown_to_source: Vec<usize>,
    pub source_to_markdown: Vec<usize>,
}

impl InlineSourceOffsetMap {
    pub(crate) fn parse(source: &str, definitions: &LinkReferenceDefinitions, critic_markup: bool) -> Self {
        let parsed = InlineTextTree::parse_markdown_with_offsets(source, definitions, critic_markup);
        let serialized = parsed.tree.markdown_offset_map();
        if serialized.markdown == source {
            let identity: Vec<usize> = (0..=source.len()).collect();
            return Self {
                markdown: serialized.markdown.clone(),
                markdown_to_source: identity.clone(),
                source_to_markdown: identity,
            };
        }
        let markdown_to_source = align_inline_offsets(
            &serialized.markdown,
            &serialized.markdown_to_visible,
            source,
            &parsed.visible_to_normalized,
        );
        let source_to_markdown = align_inline_offsets(
            source,
            &parsed.visible_to_normalized,
            &serialized.markdown,
            &serialized.markdown_to_visible,
        );
        Self {
            markdown: serialized.markdown.clone(),
            markdown_to_source,
            source_to_markdown,
        }
    }
}

fn align_inline_offsets(
    from: &str,
    from_to_visible: &[usize],
    to: &str,
    to_to_visible: &[usize],
) -> Vec<usize> {
    let mut result = vec![0; from_to_visible.len()];
    let mut from_start = 0;
    let mut to_start = 0;
    while let Some(visible) = from_to_visible.get(from_start).copied() {
        let mut from_end = from_start;
        while from_to_visible.get(from_end + 1) == Some(&visible) {
            from_end += 1;
        }
        while to_to_visible
            .get(to_start)
            .is_some_and(|offset| *offset < visible)
        {
            to_start += 1;
        }
        let mut to_end = to_start;
        while to_to_visible.get(to_end + 1) == Some(&visible) {
            to_end += 1;
        }
        let target_start = to_start.min(to.len());
        let target_end = to_end.min(to.len());
        if let (Some(from_group), Some(to_group)) = (
            from.get(from_start..from_end),
            to.get(target_start..target_end),
        ) {
            // 同一可见边界可能含闭合样式及链接目标。保留相同的前后字节，
            // 才能在 HTML 样式改写后仍准确编辑显形出来的链接地址。
            let common_prefix = from_group
                .bytes()
                .zip(to_group.bytes())
                .take_while(|(left, right)| left == right)
                .count();
            let prefix = (0..=common_prefix)
                .rev()
                .find(|offset| {
                    from_group.is_char_boundary(*offset) && to_group.is_char_boundary(*offset)
                })
                .unwrap_or(0);
            let common_suffix = from_group
                .bytes()
                .rev()
                .zip(to_group.bytes().rev())
                .take(
                    from_group
                        .len()
                        .saturating_sub(prefix)
                        .min(to_group.len().saturating_sub(prefix)),
                )
                .take_while(|(left, right)| left == right)
                .count();
            let suffix = (0..=common_suffix)
                .rev()
                .find(|offset| {
                    from_group.is_char_boundary(from_group.len() - offset)
                        && to_group.is_char_boundary(to_group.len() - offset)
                })
                .unwrap_or(0);
            for (local, slot) in result
                .iter_mut()
                .skip(from_start)
                .take(from_end - from_start + 1)
                .enumerate()
            {
                let target = if local == from_group.len() {
                    to_group.len()
                } else if local <= prefix {
                    local
                } else if local >= from_group.len() - suffix {
                    to_group.len() - (from_group.len() - local)
                } else {
                    prefix
                        + (local - prefix) * (to_group.len() - prefix - suffix)
                            / (from_group.len() - prefix - suffix)
                };
                let target = if from_group.is_char_boundary(local) {
                    (0..=target)
                        .rev()
                        .find(|offset| to_group.is_char_boundary(*offset))
                        .unwrap_or(0)
                } else {
                    target
                };
                *slot = target_start + target;
            }
        } else {
            // 字形内部的字节边界不能切 str，但仍须保留 UTF-8 的相对位置。
            for slot in result
                .iter_mut()
                .skip(from_start)
                .take(from_end - from_start + 1)
            {
                *slot = target_start;
            }
        }
        from_start = from_end + 1;
        to_start = to_end;
    }
    result
}

/// Ordered preference of delimiter variants used by the DP serializer.
/// Lower rank = more preferred.  Markdown delimiters are preferred over HTML
/// because they are shorter and more idiomatic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Delimiter {
    /// Markdown bold marker using either `*` or `_`.
    BoldMarkdown { marker: char },
    /// Markdown italic marker using either `*` or `_`.
    ItalicMarkdown { marker: char },
    /// Markdown strikethrough marker `~~`.
    StrikethroughMarkdown,
    /// HTML strikethrough marker `<del>`：导出器（pulldown）的 `~~` 侧翼判据比编辑器
    /// 严，中文标点旁这种写法只能落到它头上（与 `<strong>`/`<em>` 同一条退路）。
    StrikethroughHtml,
    /// Typora 式的标记文本 `==`。
    HighlightMarkdown,
    CriticMarkup(CriticMarkup),
    /// Markdown superscript marker `^`.
    SuperscriptMarkdown,
    /// Markdown subscript marker `~`.
    SubscriptMarkdown,
    /// HTML underline marker `<u>`.
    Underline,
    /// HTML superscript marker `<sup>`.
    SuperscriptHtml,
    /// HTML subscript marker `<sub>`.
    SubscriptHtml,
    /// HTML bold marker `<strong>`.
    BoldHtml,
    /// HTML italic marker `<em>`.
    ItalicHtml,
    /// Markdown code span marker using a selected backtick run length.
    CodeMarkdown { run_len: usize },
}

impl Delimiter {
    /// Returns the opening marker string.  For code spans this is `run_len`
    /// backticks; for emphasis it's `**`, `*`, `<u>`, etc.
    pub(crate) fn open(self) -> String {
        match self {
            Self::BoldMarkdown { marker } => marker.to_string().repeat(2),
            Self::ItalicMarkdown { marker } => marker.to_string(),
            Self::StrikethroughMarkdown => "~~".into(),
            Self::StrikethroughHtml => "<del>".into(),
            Self::HighlightMarkdown => "==".into(),
            Self::CriticMarkup(mark) => {
                let mut opener = mark.kind.open().to_owned();
                if let Some(group) = mark.group {
                    opener.push_str(&group.marker());
                }
                opener
            }
            Self::SuperscriptMarkdown => "^".into(),
            Self::SubscriptMarkdown => "~".into(),
            Self::Underline => "<u>".into(),
            Self::SuperscriptHtml => "<sup>".into(),
            Self::SubscriptHtml => "<sub>".into(),
            Self::BoldHtml => "<strong>".into(),
            Self::ItalicHtml => "<em>".into(),
            Self::CodeMarkdown { run_len } => "`".repeat(run_len),
        }
    }

    pub(crate) fn close(self) -> String {
        match self {
            Self::BoldMarkdown { marker } => marker.to_string().repeat(2),
            Self::ItalicMarkdown { marker } => marker.to_string(),
            Self::StrikethroughMarkdown => "~~".into(),
            Self::StrikethroughHtml => "</del>".into(),
            Self::HighlightMarkdown => "==".into(),
            Self::CriticMarkup(mark) => mark.kind.close().into(),
            Self::SuperscriptMarkdown => "^".into(),
            Self::SubscriptMarkdown => "~".into(),
            Self::Underline => "</u>".into(),
            Self::SuperscriptHtml => "</sup>".into(),
            Self::SubscriptHtml => "</sub>".into(),
            Self::BoldHtml => "</strong>".into(),
            Self::ItalicHtml => "</em>".into(),
            Self::CodeMarkdown { run_len } => "`".repeat(run_len),
        }
    }

    pub(crate) fn token_len(self) -> usize {
        match self {
            Self::CodeMarkdown { run_len } => run_len,
            Self::CriticMarkup(mark) => {
                mark.kind.open().len() + mark.group.map_or(0, |_| AnnotationGroupId::MARKER_LEN)
            }
            other => other.open().chars().count(),
        }
    }

    pub(crate) fn preference_rank(self) -> u8 {
        match self {
            Self::BoldMarkdown { .. } => 0,
            Self::Underline => 1,
            Self::StrikethroughMarkdown => 2,
            Self::HighlightMarkdown | Self::CriticMarkup(_) => 9,
            Self::SuperscriptMarkdown | Self::SubscriptMarkdown => 3,
            Self::ItalicMarkdown { .. } => 4,
            Self::SuperscriptHtml | Self::SubscriptHtml => 5,
            Self::StrikethroughHtml => 6,
            Self::BoldHtml => 6,
            Self::ItalicHtml => 7,
            Self::CodeMarkdown { .. } => 8,
        }
    }

    pub(crate) fn is_html(self) -> bool {
        matches!(
            self,
            Self::BoldHtml
                | Self::ItalicHtml
                | Self::StrikethroughHtml
                | Self::SuperscriptHtml
                | Self::SubscriptHtml
        )
    }
}

/// Inline style flag addressable by editing commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StyleFlag {
    /// Bold text.
    Bold,
    /// Italic text.
    Italic,
    /// Underlined text.
    Underline,
    /// Strikethrough text.
    Strikethrough,
    /// Typora 式的标记文本（`==…==`）。
    Highlight,
    /// Inline code text.
    Code,
    /// Superscript text.
    Superscript,
    /// Subscript text.
    Subscript,
}

/// Source character plus style and byte range used by inline parsing.
#[derive(Clone)]
pub(crate) struct CharToken {
    pub(crate) ch: char,
    pub(crate) style: InlineStyle,
    pub(crate) html_style: Option<HtmlInlineStyle>,
    pub(crate) source_range: Range<usize>,
    /// 这个字符是字面文本，不能当语法读。编辑可见文本时有两种：反斜杠永远是字面字符
    /// （用户按一次 `\` 就该看到一个，连按两次不该塔缩成一个——渲染模式里曾
    /// 打不出两个连续的反斜杠）；`escaped` 那种是源码用反斜杠换来的字面记号。
    /// 源码里没配对的定界符（`2 * 3` 的星号）不在其列：它仍然是语法候选，用户后来补
    /// 一颗星就该成强调。读 markdown 源文件时恒为 false，转义语义照旧。
    pub(crate) literal_char: bool,
    /// 这个字符是**源码里转义出来的**（`\*` 的那个 `*`）。可见文本里它和一个没配对的
    /// 定界符长得一样，可它已经不是语法候选了：再当定界符读一遍就是改写用户的写法。
    /// `InlineTextTree::escaped_offsets` 记的就是这些位置，重解析时原样带到新树里。
    pub(crate) escaped: bool,
    /// 这个字符所属的**转义序列**在源可见文本里的区间（同一次 `\` 转义的所有字符
    /// 共享同一个身份）。`emit_token` 靠它把同序列的连续字符并成一个转义区间——
    /// `\</u>` 记一段，而相邻的两次 `\*` `\*` 保持两段，序列化才不会洗写法。
    pub(crate) escaped_sequence: Option<std::ops::Range<u32>>,
}

/// 「外层样式折进内层片段」的唯一判据：逐位并布尔样式，强调写法标记由外层优先
/// （外层定界符是用户写下的写法，内层重解析拿到的是缺外层语境的值）。
/// [`NormalizeBuilder::emit_token`] 的逐 token 折叠与
/// [`apply_extra_style_to_fragments`](links.rs) 的链接标签整段折叠都从这里取
/// 答案——后者曾抄漏 emphasis_marker，`__[a](u)__` 一次保存就被改写成
/// `[**a**](u)`。
pub(crate) fn merge_outer_inline_style(mut inner: InlineStyle, outer: InlineStyle) -> InlineStyle {
    if outer.bold {
        inner.bold = true;
    }
    if outer.italic {
        inner.italic = true;
    }
    if outer.underline {
        inner.underline = true;
    }
    if outer.strikethrough {
        inner.strikethrough = true;
    }
    if outer.highlight {
        inner.highlight = true;
    }
    inner.critic_markup = outer.critic_markup.or(inner.critic_markup);
    if outer.code {
        inner.code = true;
    }
    if outer.has_script() {
        inner.script = outer.script;
    }
    // 强调定界符的写法也要跟着样式往外传，不然 `_x_` 出来只剩「是斜体」这半个事实。
    inner.emphasis_marker = outer.emphasis_marker.or(inner.emphasis_marker);
    inner
}

/// Result of parsing a delimited inline region.
pub(crate) struct ParseResult {
    next_index: usize,
    closed: bool,
}

/// Builds the output fragments during normalization (marker parsing).
/// Keeps track of the visible-to-normalized offset mapping so that
/// selections and cursors can be mapped to the normalized tree.
pub(crate) struct NormalizeBuilder {
    pub(crate) critic_markup: bool,
    pub(crate) fragments: Vec<InlineFragment>,
    pub(crate) visible_to_normalized: Vec<usize>,
    pub(crate) normalized_len: usize,
    /// 输出树里那些「由源码转义而来」的字符的可见字节偏移。
    pub(crate) escaped_offsets: Vec<std::ops::Range<u32>>,
    /// 上一颗带转义身份的 token 的序列身份：同序列的连续 token 并进同一个
    /// 区间，不同序列（`\*\*` 的两颗星）保持各自一段。
    pub(crate) last_escaped_sequence: Option<std::ops::Range<u32>>,
    /// 下一次**成功识别**的链接/自动链接语法领走的身份号（见
    /// [`InlineLink`] 的 `syntax_id` 注释）：相邻两个同目标链接靠它保持
    /// 不等，等值驱动的合并与序列化 run 分组才不会把它们塌成一个。
    pub(crate) next_link_syntax_id: u32,
}

impl NormalizeBuilder {
    pub(crate) fn new(input_len: usize, critic_markup: bool) -> Self {
        Self {
            critic_markup,
            fragments: Vec::new(),
            visible_to_normalized: vec![0; input_len + 1],
            normalized_len: 0,
            escaped_offsets: Vec::new(),
            last_escaped_sequence: None,
            next_link_syntax_id: 0,
        }
    }

    pub(crate) fn drop_token(&mut self, token: &CharToken) {
        for boundary in token.source_range.start..=token.source_range.end {
            self.visible_to_normalized[boundary] = self.normalized_len;
        }
    }

    /// 推测性解析的快照。正文扫完仍未闭合时用 `rollback` 回到快照，否则这次尝试
    /// 已经写进 builder 的正文会留在输出里，调用方又把整段重新输出一遍（内容翻倍）。
    pub(crate) fn mark(&self) -> (usize, usize, usize) {
        (
            self.fragments.len(),
            self.normalized_len,
            self.escaped_offsets.len(),
        )
    }

    /// 回到 `mark` 时的状态。`visible_to_normalized` 不用备份：调用方会从起始位置
    /// 重新输出同一批 token，同一批边界会被重新写一遍。
    pub(crate) fn rollback(&mut self, mark: (usize, usize, usize)) {
        self.fragments.truncate(mark.0);
        self.normalized_len = mark.1;
        self.escaped_offsets.truncate(mark.2);
    }

    pub(crate) fn emit_token(
        &mut self,
        token: &CharToken,
        extra_style: InlineStyle,
        html_style: Option<HtmlInlineStyle>,
    ) {
        let style = merge_outer_inline_style(token.style, extra_style);
        let html_style = merge_html_styles(html_style, token.html_style);

        let text = token.ch.to_string();
        let start = self.normalized_len;
        if token.escaped {
            // 一次转义序列记**一个**区间：同序列的连续字符并进去，序列化才好
            // 在区间起点补回一个反斜杠（`\</u>` 不会洗成 `\<\/\u\>`）；相邻的
            // 两次独立转义（`\*\*`）身份不同，保持两段。
            let end = (start + text.len()) as u32;
            if self.last_escaped_sequence == token.escaped_sequence
                && token.escaped_sequence.is_some()
                && self
                    .escaped_offsets
                    .last()
                    .is_some_and(|range| range.end == start as u32)
            {
                let last = self.escaped_offsets.last_mut().expect("checked above");
                last.end = end;
            } else {
                self.escaped_offsets.push(start as u32..end);
            }
            self.last_escaped_sequence = token.escaped_sequence.clone();
        } else {
            self.last_escaped_sequence = None;
        }
        for boundary in token.source_range.start..=token.source_range.end {
            self.visible_to_normalized[boundary] = start + (boundary - token.source_range.start);
        }
        self.normalized_len += text.len();

        if let Some(last) = self.fragments.last_mut()
            && last.style == style
            && last.html_style == html_style
            && last.link.is_none()
            && last.footnote.is_none()
            && last.math.is_none()
        {
            last.text.push_str(&text);
            return;
        }

        self.fragments.push(InlineFragment {
            text,
            style,
            html_style,
            link: None,
            footnote: None,
            math: None,
        });
    }

    /// 输出一个断点片段：整个 void 标签（`<br>` 一族）在可见文本里塌缩成一个
    /// `'\n'`，写法本身由 `InlineStyle::line_break` 记着，序列化写回 `<br>`。
    pub(crate) fn emit_line_break(
        &mut self,
        tokens: &[CharToken],
        extra_style: InlineStyle,
        extra_html_style: Option<HtmlInlineStyle>,
    ) {
        let normalized_start = self.normalized_len;
        for (token_position, token) in tokens.iter().enumerate() {
            let token_len = token.source_range.len();
            let is_last_boundary = token_position + 1 == tokens.len();
            for delta in 0..=token_len {
                self.visible_to_normalized[token.source_range.start + delta] =
                    normalized_start + usize::from(is_last_boundary && delta == token_len);
            }
        }
        self.normalized_len += 1;
        self.fragments.push(InlineFragment {
            text: "\n".to_string(),
            style: InlineStyle {
                line_break: true,
                ..extra_style
            },
            html_style: extra_html_style,
            link: None,
            footnote: None,
            math: None,
        });
    }

    pub(crate) fn emit_inline_math(
        &mut self,
        tokens: &[CharToken],
        math: InlineMath,
        extra_style: InlineStyle,
        extra_html_style: Option<HtmlInlineStyle>,
    ) {
        let source_start = tokens
            .first()
            .map(|token| token.source_range.start)
            .unwrap_or(0);
        let normalized_start = self.normalized_len;
        let source = math.source.clone();
        let visible_len = source.len();

        for token in tokens {
            let token_len = token.source_range.len();
            for delta in 0..=token_len {
                self.visible_to_normalized[token.source_range.start + delta] =
                    normalized_start + (token.source_range.start + delta - source_start);
            }
        }

        self.normalized_len += visible_len;
        self.fragments.push(InlineFragment {
            text: source,
            style: extra_style,
            html_style: extra_html_style,
            link: None,
            footnote: None,
            math: Some(math),
        });
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static TOKENIZATION_PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// 把片段摊平成 token 流。`visible_text_mode` 为真时输入是**可见文本**（编辑路径）：
/// `escaped_offsets`（旧树的可见字节偏移）标出的那些字符是源码用反斜杠换来的字面记号，
/// 反斜杠自己也是字面字符。
pub(crate) fn flatten_tokens(
    fragments: &[InlineFragment],
    visible_text_mode: bool,
    escaped_offsets: &[std::ops::Range<u32>],
) -> Vec<CharToken> {
    #[cfg(test)]
    TOKENIZATION_PASSES.set(TOKENIZATION_PASSES.get() + 1);
    let mut tokens = Vec::new();
    let mut visible_offset = 0usize;

    for fragment in fragments {
        // 脚注与行内公式存的是各自的 markdown 原文，序列化按原样写出，不是可见文本。
        let holds_raw_markdown = fragment.footnote.is_some() || fragment.math.is_some();
        for ch in fragment.text.chars() {
            let len = ch.len_utf8();
            // 这些区间按起点升序且互不重叠（解析与搬运都从左往右），二分定位
            // 起点，避免一块里转义多了就退化成每个字符扫一遍表。
            let escaped_sequence = if visible_text_mode && !holds_raw_markdown {
                escaped_sequence_at(escaped_offsets, visible_offset as u32)
            } else {
                None
            };
            let escaped = escaped_sequence.is_some();
            tokens.push(CharToken {
                ch,
                style: fragment.style,
                html_style: fragment.html_style,
                source_range: visible_offset..visible_offset + len,
                literal_char: visible_text_mode
                    && !holds_raw_markdown
                    && (ch == '\\' || escaped),
                escaped,
                escaped_sequence,
            });
            visible_offset += len;
        }
    }

    tokens
}

/// 可见字节偏移落在哪个转义序列区间里（区间按起点升序、互不重叠）。
fn escaped_sequence_at(
    escaped_offsets: &[std::ops::Range<u32>],
    offset: u32,
) -> Option<std::ops::Range<u32>> {
    let index = escaped_offsets.partition_point(|range| range.start <= offset);
    if index > 0 && offset < escaped_offsets[index - 1].end {
        Some(escaped_offsets[index - 1].clone())
    } else {
        None
    }
}

/// Recursive-descent parser that consumes [`CharToken`]s and reconstructs
/// the normalized inline tree.  Matching delimiters are consumed (dropped);
/// unmatched ones are emitted as literal text.  Nested styles are handled by
/// recursive calls that accumulate `extra_style`.
/// 行内递归的深度上限：容器标签与定界符都走递归下降，恶意/超长嵌套
/// （几万层 `<u>`）会直接爆栈。超限后剩余的标签按字面文本输出。
const MAX_INLINE_NESTING_DEPTH: usize = 64;

pub(crate) fn parse_until(
    tokens: &[CharToken],
    mut index: usize,
    end_delimiter: Option<Delimiter>,
    extra_style: InlineStyle,
    extra_html_style: Option<HtmlInlineStyle>,
    builder: &mut NormalizeBuilder,
    inside_code: bool,
    reference_definitions: &LinkReferenceDefinitions,
    // 已证明「从某下标起该定界符没有闭合」的负结论（同一 token 片断内有效）：
    // 未闭合的长段落里每个 opener 都从自己扫到块尾是 O(n²)，命中即跳过。
    close_scan_memo: &mut Vec<(Delimiter, usize)>,
    depth: usize,
) -> ParseResult {
    let body_start = index;
    while index < tokens.len() {
        // 字面字符只做文本：既不开定界符，也不闭合正在扫的那一对。
        if tokens[index].literal_char {
            builder.emit_token(&tokens[index], extra_style, extra_html_style);
            index += 1;
            continue;
        }

        // Check for closing delimiter.
        if let Some(ref end_delim) = end_delimiter {
            let mut closed = match end_delim {
                Delimiter::CriticMarkup(mark) => mark.kind.closes_at(body_start, index, |marker| {
                    matches_critic_markup_marker(tokens, index, marker)
                }),
                Delimiter::CodeMarkdown { run_len } => {
                    tokens[index].ch == '`' && backtick_run_len(tokens, index) == *run_len
                }
                Delimiter::SuperscriptMarkdown => {
                    tokens[index].ch == '^' && can_close_emphasis(tokens, index)
                }
                Delimiter::SubscriptMarkdown => {
                    is_single_tilde_delimiter(tokens, index) && can_close_emphasis(tokens, index)
                }
                _ => {
                    matches_sequence(tokens, index, &end_delim.close())
                        && can_close_emphasis(tokens, index)
                        && !emphasis_pair_blocked_by_rule_of_three(
                            tokens,
                            body_start.saturating_sub(end_delim.token_len()),
                            index,
                        )
                }
            };

            // Emphasis spans must enclose at least one character; reject a
            // close at the very start of the body so empty spans stay literal.
            if closed && index == body_start && emphasis_requires_body(*end_delim) {
                closed = false;
            }

            if closed {
                let close_len = end_delim.close().chars().count();
                for token in &tokens[index..index + close_len] {
                    builder.drop_token(token);
                }
                return ParseResult {
                    next_index: index + close_len,
                    closed: true,
                };
            }
        }

        if !inside_code
            && let Some(next_index) =
                parse_inline_math(tokens, index, extra_style, extra_html_style, builder)
        {
            index = next_index;
            continue;
        }

        if !inside_code
            && tokens[index].ch == '\\'
            && !tokens[index].literal_char
            && let Some(escaped_len) = escaped_sequence_token_len(tokens, index)
        {
            builder.drop_token(&tokens[index]);
            let escaped_start = index + 1;
            let escaped_end = escaped_start + escaped_len;
            // 同一次转义的字符共享一个**序列身份**（源码里这一段转义的跨度），
            // emit_token 按身份把连续字符并成一个转义区间。
            let sequence = tokens[escaped_start..escaped_end]
                .first()
                .map(|first| {
                    let end = tokens[escaped_end - 1].source_range.end;
                    first.source_range.start as u32..end as u32
                })
                .unwrap_or(0..0);
            for token in &tokens[escaped_start..escaped_end] {
                // 转义来的字符从此是字面文本：把这一位带到输出树上，下一次重解析
                // 就不该再把它读成定界符（可见文本模式下靠它分辨 `\*` 与没配对的 `*`）。
                let mut escaped_token = token.clone();
                escaped_token.escaped = true;
                escaped_token.escaped_sequence = Some(sequence.clone());
                builder.emit_token(&escaped_token, extra_style, extra_html_style);
            }
            index = escaped_end;
            continue;
        }

        // Inside a code span, all text (including markers) is literal.
        if !inside_code {
            if tokens[index].ch == '['
                && let Some(next_index) =
                    parse_footnote_reference(tokens, index, extra_style, extra_html_style, builder)
            {
                index = next_index;
                continue;
            }

            if let Some(next_index) = parse_inline_link(
                tokens,
                index,
                extra_style,
                extra_html_style,
                builder,
                reference_definitions,
            ) {
                index = next_index;
                continue;
            }

            if tokens[index].ch == '<'
                && let Some(next_index) = parse_inline_html_void_break(
                    tokens,
                    index,
                    extra_style,
                    extra_html_style,
                    builder,
                )
            {
                index = next_index;
                continue;
            }

            if tokens[index].ch == '<'
                && let Some(next_index) = parse_inline_html_container(
                    tokens,
                    index,
                    extra_style,
                    extra_html_style,
                    builder,
                    reference_definitions,
                    depth + 1,
                )
            {
                index = next_index;
                continue;
            }

            if tokens[index].ch == '<'
                && let Some(next_index) = parse_autolink(
                    tokens,
                    index,
                    extra_style,
                    extra_html_style,
                    builder,
                    reference_definitions,
                )
            {
                index = next_index;
                continue;
            }

            let annotation = if builder.critic_markup
                && extra_style.critic_markup.is_none()
                && tokens[index].ch == '{'
            {
                CriticMarkupKind::opening_at(|marker| matches_critic_markup_marker(tokens, index, marker))
                    .map(|kind| Delimiter::CriticMarkup(CriticMarkup {
                        kind,
                        group: annotation_group_at(tokens, index + kind.open().len()),
                        source_start: tokens[index].source_range.start as u32,
                    }))
            } else {
                None
            };
            if let Some(delimiter) = annotation.or_else(|| match_open_delimiter(tokens, index)) {
                let memo_key = match delimiter {
                    Delimiter::CriticMarkup(mark) => Delimiter::CriticMarkup(CriticMarkup {
                        source_start: 0,
                        group: None,
                        ..mark
                    }),
                    other => other,
                };
                let memoized_no_close = close_scan_memo
                    .iter()
                    .any(|(kind, from)| *kind == memo_key && index >= *from);
                let has_close = !memoized_no_close && {
                    let scan = scan_closing_delimiter(tokens, index, delimiter);
                    // 只有「连可闭合候选都没扫到」才与 opener 无关，能跨 opener 复用；
                    // rule-of-3 的结论依赖 opener 的游程长度，不能记负。
                    if !scan.found && !scan.saw_closable {
                        close_scan_memo.push((memo_key, index));
                    }
                    scan.found
                };
                if depth < MAX_INLINE_NESTING_DEPTH && has_close {
                    let mark = builder.mark();
                    for token in &tokens[index..index + delimiter.token_len()] {
                        builder.drop_token(token);
                    }
                    let inner_start = index + delimiter.token_len();
                    let is_code_delim = matches!(delimiter, Delimiter::CodeMarkdown { .. });
                    let parsed = parse_until(
                        tokens,
                        inner_start,
                        Some(delimiter),
                        extra_style.apply(delimiter),
                        extra_html_style,
                        builder,
                        is_code_delim,
                        reference_definitions,
                        close_scan_memo,
                        depth + 1,
                    );
                    if parsed.closed {
                        index = parsed.next_index;
                        continue;
                    }
                    // 预判有闭合、正文扫描却全部拒绝时回滚这次尝试，让定界符按字面
                    // 文本走（不回滚会同时留下正文和重扫的字面文本）。
                    builder.rollback(mark);
                } else if delimiter.token_len() > 1 {
                    // Keep an unclosed multi-character opener (`**`, `__`, `~~`,
                    // backtick run) literal as one unit. Emitting just its first
                    // char would let the rest open a shorter span (e.g. `**bold*`
                    // -> `*` + italic `bold`), which is committed on every
                    // keystroke and loses the intended bold.
                    for token in &tokens[index..index + delimiter.token_len()] {
                        builder.emit_token(token, extra_style, extra_html_style);
                    }
                    index += delimiter.token_len();
                    continue;
                }
            }
        }

        builder.emit_token(&tokens[index], extra_style, extra_html_style);
        index += 1;
    }

    ParseResult {
        next_index: tokens.len(),
        closed: false,
    }
}

pub(crate) fn parse_inline_math(
    tokens: &[CharToken],
    index: usize,
    extra_style: InlineStyle,
    extra_html_style: Option<HtmlInlineStyle>,
    builder: &mut NormalizeBuilder,
) -> Option<usize> {
    let (body_start, close_start, close_end, delimiter) = if tokens.get(index)?.ch == '$' {
        if !single_inline_dollar_at(tokens, index) || token_is_backslash_escaped(tokens, index) {
            return None;
        }
        let close = locate_inline_dollar_math_close(tokens, index + 1)?;
        (index + 1, close, close, InlineMathDelimiter::Dollar)
    } else if matches_sequence(tokens, index, "\\(") {
        let close = locate_inline_paren_math_close(tokens, index + 2)?;
        (index + 2, close, close + 1, InlineMathDelimiter::Paren)
    } else {
        return None;
    };

    if body_start >= close_start {
        return None;
    }
    if tokens[body_start..close_start]
        .iter()
        .any(|token| token.ch == '\n' || token.ch == '\r')
    {
        return None;
    }
    if tokens[body_start].ch.is_whitespace() || tokens[close_start - 1].ch.is_whitespace() {
        return None;
    }

    let source = tokens_to_string(&tokens[index..=close_end]);
    let body = tokens_to_string(&tokens[body_start..close_start]);
    // 货币启发只针对 `$…$` 这种**本身就有歧义**的定界符（`$42$` 更像钱）；
    // `\(...\)` 是无歧义的 TeX 写法，任何内容都按公式读（cases/07-numeric-math.md：
    // `\(42\)` 被当成钱数）。判据见 `looks_like_currency_between`，导出侧调的是同一个函数。
    if matches!(delimiter, InlineMathDelimiter::Dollar)
        && looks_like_obvious_currency(tokens, index, close_end, &body)
    {
        return None;
    }

    let math = InlineMath {
        source,
        body,
        delimiter,
    };
    builder.emit_inline_math(
        &tokens[index..=close_end],
        math,
        extra_style,
        extra_html_style,
    );
    Some(close_end + 1)
}

pub(crate) fn locate_inline_dollar_math_close(tokens: &[CharToken], mut cursor: usize) -> Option<usize> {
    while cursor < tokens.len() {
        let token = &tokens[cursor];
        if token.ch == '\n' || token.ch == '\r' {
            return None;
        }
        if token.ch == '$'
            && !token.literal_char
            && !token_is_backslash_escaped(tokens, cursor)
            && single_inline_dollar_at(tokens, cursor)
        {
            return Some(cursor);
        }
        cursor += 1;
    }
    None
}

pub(crate) fn is_single_inline_dollar(previous_is_active: bool, next_is_active: bool) -> bool {
    !previous_is_active && !next_is_active
}

fn single_inline_dollar_at(tokens: &[CharToken], index: usize) -> bool {
    let is_active = |position: usize| tokens.get(position).is_some_and(|token| {
        token.ch == '$' && !token.literal_char && !token_is_backslash_escaped(tokens, position)
    });
    is_single_inline_dollar(index.checked_sub(1).is_some_and(is_active), is_active(index + 1))
}

pub(crate) fn locate_inline_paren_math_close(tokens: &[CharToken], mut cursor: usize) -> Option<usize> {
    while cursor + 1 < tokens.len() {
        if tokens[cursor].ch == '\n' || tokens[cursor].ch == '\r' {
            return None;
        }
        if matches_sequence(tokens, cursor, "\\)") {
            return Some(cursor);
        }
        cursor += 1;
    }
    None
}

pub(crate) fn token_is_backslash_escaped(tokens: &[CharToken], index: usize) -> bool {
    if index == 0 {
        return false;
    }
    let mut cursor = index;
    let mut slash_count = 0usize;
    while cursor > 0 && tokens[cursor - 1].ch == '\\' {
        // 可见文本模式下的反斜杠是字面字符，不算转义前缀。
        if tokens[cursor - 1].literal_char {
            break;
        }
        slash_count += 1;
        cursor -= 1;
    }
    backslash_run_escapes(slash_count)
}

/// 「这串 `$…$` 是钱不是公式」的唯一判据（文本层）：紧贴两侧定界符的是数字，或体内除
/// `.` `,` `_` 外全是数字且数字超过一位。
///
/// 定界符两侧的字符由调用方按**自己的表示**取好再递过来——阅读视图是 `CharToken` 序列
/// （[`looks_like_obvious_currency`]），导出是重建原文加字节偏移
/// （`src/export/html.rs:locate_inline_dollar_math_source`）——判据本身只有一份。导出侧
/// 曾抄过一份近似实现，两份一旦漂移就是「界面里是公式、HTML 里是钱」那类下游报修。
///
/// 只作用于歧义定界符 `$…$`：`\(...\)` 是无歧义的 TeX 写法，任何内容都按公式读，
/// 调用方不得在它身上引用本判据（cases/07-numeric-math.md：`\(42\)` 被当钱数）。
pub(crate) fn looks_like_currency_between(
    before: Option<char>,
    after: Option<char>,
    body: &str,
) -> bool {
    if before.is_some_and(|character| character.is_ascii_digit())
        || after.is_some_and(|character| character.is_ascii_digit())
    {
        return true;
    }

    body.chars()
        .all(|character| character.is_ascii_digit() || matches!(character, '.' | ',' | '_'))
        && body.chars().any(|character| character.is_ascii_digit())
        && body.len() > 1
}

/// 阅读视图侧的取值适配器：从 `CharToken` 序列里取出两个定界符紧邻的字符，交给唯一
/// 判据 [`looks_like_currency_between`]。规则不在这份函数里，它只负责「怎么从 token
/// 里取值」。`open_index`/`close_index` 是 `$` 自身的位置。
pub(crate) fn looks_like_obvious_currency(
    tokens: &[CharToken],
    open_index: usize,
    close_index: usize,
    body: &str,
) -> bool {
    let before = open_index
        .checked_sub(1)
        .and_then(|index| tokens.get(index))
        .map(|token| token.ch);
    let after = tokens.get(close_index + 1).map(|token| token.ch);
    looks_like_currency_between(before, after, body)
}

pub(crate) fn parse_footnote_reference(
    tokens: &[CharToken],
    index: usize,
    extra_style: InlineStyle,
    extra_html_style: Option<HtmlInlineStyle>,
    builder: &mut NormalizeBuilder,
) -> Option<usize> {
    if tokens.get(index)?.ch != '[' || tokens.get(index + 1)?.ch != '^' {
        return None;
    }
    // 前驱 `!` 是图片写法的开头（`![^1](x)` 的 alt 以 ^ 开头）：脚注让位给
    // 图片路径，判据与链接分支同源（preceded_by_image_bang）。前驱 `]` 不在
    // 此列——`[^a][^1]` 里第二个脚注的前驱就是上一个的 `]`，与链接的
    // 三段式（`][`）形状不同。
    if preceded_by_image_bang(tokens, index) {
        return None;
    }

    let mut cursor = index + 2;
    let end_index = loop {
        let token = tokens.get(cursor)?;
        // 可见文本模式下的反斜杠是字面字符，不能跳过后一个字符。
        if token.ch == '\\' && !token.literal_char {
            cursor += 2;
            continue;
        }
        if token.ch == ']' {
            break cursor;
        }
        cursor += 1;
    };

    let raw_markdown = tokens_to_string(&tokens[index..=end_index]);
    let id = parse_inline_footnote_reference(&raw_markdown)?;
    let fragments = vec![InlineFragment {
        text: raw_markdown.clone(),
        style: extra_style,
        html_style: extra_html_style,
        link: None,
        footnote: Some(InlineFootnoteReference {
            id,
            ordinal: None,
            occurrence_index: 0,
        }),
        math: None,
    }];

    let normalized_start = builder.normalized_len;
    let visible_len = raw_markdown.len();
    let normalized_end = normalized_start + visible_len;
    for token in &tokens[index..=end_index] {
        let token_len = token.source_range.len();
        for delta in 0..=token_len {
            builder.visible_to_normalized[token.source_range.start + delta] = normalized_start
                + (token.source_range.start + delta - tokens[index].source_range.start);
        }
    }

    for fragment in fragments {
        builder.normalized_len += fragment.text.len();
        if let Some(last) = builder.fragments.last_mut()
            && last.style == fragment.style
            && last.html_style == fragment.html_style
            && last.link == fragment.link
            && last.footnote == fragment.footnote
            && last.math.is_none()
            && fragment.math.is_none()
        {
            last.text.push_str(&fragment.text);
        } else {
            builder.fragments.push(fragment);
        }
    }

    for boundary in tokens[end_index].source_range.end..=tokens[end_index].source_range.end {
        builder.visible_to_normalized[boundary] = normalized_end;
    }

    Some(end_index + 1)
}

pub(crate) fn parse_inline_link(
    tokens: &[CharToken],
    index: usize,
    extra_style: InlineStyle,
    extra_html_style: Option<HtmlInlineStyle>,
    builder: &mut NormalizeBuilder,
    reference_definitions: &LinkReferenceDefinitions,
) -> Option<usize> {
    let located = locate_inline_link(tokens, index, reference_definitions)?;
    let label_end = located.label_end;
    let label_tokens = &tokens[index + 1..label_end];
    let label_markdown = tokens_to_string(label_tokens);
    let mut label_result = InlineTextTree::plain(label_markdown)
        .normalize_inline_syntax_with_link_references(
            reference_definitions, builder.critic_markup && extra_style.critic_markup.is_none(),
        );
    let label_len = label_result.tree.visible_len();
    // 空标题没有片段承载链接外壳，保留原文才能继续填写 `[]()` 而不丢字符。
    if label_len == 0 {
        return None;
    }
    // 与 CommonMark 对齐：链接不可嵌套、最内层优先。label 里已经解析出链接
    // 片段说明外层吞掉了内层（`[a[b](c) d](e)`），此时无条件覆盖会让内层目标
    // 从盘上净丢失——放弃这次外层识别，`[` 按字面走，原文交给内层链接。
    if label_result
        .tree
        .fragments
        .iter()
        .any(|fragment| fragment.link.is_some())
    {
        return None;
    }
    apply_extra_style_to_fragments(
        &mut label_result.tree.fragments,
        extra_style,
        extra_html_style,
    );
    // 每次链接语法领一个身份号：相邻两个同目标链接靠它保持不等，合并判据
    // （等值比较）才不会把 `[a](u)[b](u)` 并成一个片段（见 InlineLink 注释）。
    let syntax_id = builder.next_link_syntax_id;
    builder.next_link_syntax_id += 1;
    let link = located.link.with_syntax_id(syntax_id);

    let normalized_start = builder.normalized_len;

    for boundary in tokens[index].source_range.start..=tokens[index].source_range.end {
        builder.visible_to_normalized[boundary] = normalized_start;
    }

    let mut local_boundary = 0usize;
    for token in label_tokens {
        let token_len = token.source_range.len();
        for delta in 0..=token_len {
            builder.visible_to_normalized[token.source_range.start + delta] =
                normalized_start + label_result.visible_to_normalized[local_boundary + delta];
        }
        local_boundary += token_len;
    }

    let normalized_end = normalized_start + label_len;
    for token in &tokens[label_end..=located.end_index] {
        for boundary in token.source_range.start..=token.source_range.end {
            builder.visible_to_normalized[boundary] = normalized_end;
        }
    }

    for mut fragment in label_result.tree.fragments {
        fragment.link = Some(link.clone());
        fragment.footnote = None;
        fragment.math = None;
        builder.normalized_len += fragment.text.len();
        if let Some(last) = builder.fragments.last_mut()
            && last.style == fragment.style
            && last.html_style == fragment.html_style
            && last.link == fragment.link
            && last.footnote == fragment.footnote
            && last.math.is_none()
            && fragment.math.is_none()
        {
            last.text.push_str(&fragment.text);
        } else {
            builder.fragments.push(fragment);
        }
    }
    // 内层解析记下的转义账本跟着片段并回外层输出树，序列化才好在这些位置
    // 补回反斜杠。label 的可见偏移从 normalized_start 起连续摆放（上面的合并
    // 循环就是按这个顺序累计的）；并入后清掉序列身份，外层后续的转义字符
    // 不得并进 label 的最后一段。
    for escaped in &label_result.tree.escaped_offsets {
        builder.escaped_offsets.push(
            (normalized_start + escaped.start as usize) as u32
                ..(normalized_start + escaped.end as usize) as u32,
        );
    }
    builder.last_escaped_sequence = None;

    Some(located.end_index + 1)
}

pub(crate) fn parse_autolink(
    tokens: &[CharToken],
    index: usize,
    extra_style: InlineStyle,
    extra_html_style: Option<HtmlInlineStyle>,
    builder: &mut NormalizeBuilder,
    _reference_definitions: &LinkReferenceDefinitions,
) -> Option<usize> {
    let end_index = locate_autolink(tokens, index)?;
    let target_tokens = &tokens[index + 1..end_index];
    let target = tokens_to_string(target_tokens);
    // 身份号与 inline/reference 链接同一计数器：`[a](u)<u>` 这类相邻同目标
    // 链接同样不许塌成一个片段。
    let syntax_id = builder.next_link_syntax_id;
    builder.next_link_syntax_id += 1;
    let fragments = vec![InlineFragment {
        text: target.clone(),
        style: extra_style,
        html_style: extra_html_style,
        link: Some(InlineLink::Autolink {
            target: target.clone(),
            syntax_id,
        }),
        footnote: None,
        math: None,
    }];

    let normalized_start = builder.normalized_len;
    let target_len = target.len();

    for boundary in tokens[index].source_range.start..=tokens[index].source_range.end {
        builder.visible_to_normalized[boundary] = normalized_start;
    }

    let mut local_boundary = 0usize;
    for token in target_tokens {
        let token_len = token.source_range.len();
        for delta in 0..=token_len {
            builder.visible_to_normalized[token.source_range.start + delta] =
                normalized_start + local_boundary + delta;
        }
        local_boundary += token_len;
    }

    let normalized_end = normalized_start + target_len;
    for boundary in tokens[end_index].source_range.start..=tokens[end_index].source_range.end {
        builder.visible_to_normalized[boundary] = normalized_end;
    }

    for fragment in fragments {
        builder.normalized_len += fragment.text.len();
        if let Some(last) = builder.fragments.last_mut()
            && last.style == fragment.style
            && last.html_style == fragment.html_style
            && last.link == fragment.link
            && last.footnote == fragment.footnote
            && last.math.is_none()
            && fragment.math.is_none()
        {
            last.text.push_str(&fragment.text);
        } else {
            builder.fragments.push(fragment);
        }
    }

    Some(end_index + 1)
}

#[derive(Clone, Debug)]
pub(crate) struct InlineHtmlTag {
    pub(crate) name: String,
    pub(crate) attrs: Vec<HtmlAttr>,
    pub(crate) end_index: usize,
    pub(crate) self_closing: bool,
}

pub(crate) fn parse_inline_html_container(
    tokens: &[CharToken],
    index: usize,
    extra_style: InlineStyle,
    extra_html_style: Option<HtmlInlineStyle>,
    builder: &mut NormalizeBuilder,
    reference_definitions: &LinkReferenceDefinitions,
    depth: usize,
) -> Option<usize> {
    if depth >= MAX_INLINE_NESTING_DEPTH {
        return None;
    }
    let tag = locate_inline_html_open_tag(tokens, index)?;
    if tag.self_closing || !is_inline_tag(&tag.name) || has_dangerous_attrs(&tag.name, &tag.attrs) {
        return None;
    }

    let (close_start, close_end) =
        locate_matching_inline_html_close(tokens, tag.end_index + 1, &tag.name)?;
    let tag_style = inline_html_semantic_style(&tag.name, extra_style);
    let html_style = merge_html_styles(extra_html_style, inline_html_style(&tag));
    if tag_style == extra_style && html_style == extra_html_style {
        return None;
    }

    for token in &tokens[index..=tag.end_index] {
        builder.drop_token(token);
    }
    let mut close_scan_memo = Vec::new();
    let _ = parse_until(
        &tokens[tag.end_index + 1..close_start],
        0,
        None,
        tag_style,
        html_style,
        builder,
        false,
        reference_definitions,
        &mut close_scan_memo,
        depth + 1,
    );
    for token in &tokens[close_start..=close_end] {
        builder.drop_token(token);
    }

    Some(close_end + 1)
}

pub(crate) fn parse_inline_html_void_break(
    tokens: &[CharToken],
    index: usize,
    extra_style: InlineStyle,
    extra_html_style: Option<HtmlInlineStyle>,
    builder: &mut NormalizeBuilder,
) -> Option<usize> {
    let tag = locate_inline_html_open_tag(tokens, index)?;
    if void_inline_html_tag(&tag.name)? != VoidInlineHtmlKind::LineBreak {
        return None;
    }
    if has_dangerous_attrs(&tag.name, &tag.attrs) {
        return None;
    }
    builder.emit_line_break(
        &tokens[index..=tag.end_index],
        extra_style,
        extra_html_style,
    );
    Some(tag.end_index + 1)
}

pub(crate) fn inline_html_semantic_style(name: &str, style: InlineStyle) -> InlineStyle {
    match name {
        "strong" | "b" => style.with_bold(),
        "em" | "i" => style.with_italic(),
        "u" | "ins" => style.with_underline(),
        "del" => style.with_strikethrough(),
        "code" | "kbd" => style.with_code(),
        "sup" => style.with_superscript(),
        "sub" => style.with_subscript(),
        _ => style,
    }
}

pub(crate) fn inline_html_style(tag: &InlineHtmlTag) -> Option<HtmlInlineStyle> {
    let node = HtmlNode {
        kind: HtmlNodeKind::InlineSemantic,
        tag_name: tag.name.clone(),
        attrs: tag.attrs.clone(),
        children: Vec::new(),
        raw_source: String::new(),
    };
    let style = style_for_node(&node);
    (!style.is_empty()).then_some(style)
}

pub(crate) fn merge_html_styles(
    parent: Option<HtmlInlineStyle>,
    child: Option<HtmlInlineStyle>,
) -> Option<HtmlInlineStyle> {
    let mut merged = parent.unwrap_or_default();
    if let Some(child) = child {
        if child.color.is_some() {
            merged.color = child.color;
        }
        if child.background_color.is_some() {
            merged.background_color = child.background_color;
        }
        if child.font_size.is_some() {
            merged.font_size = child.font_size;
        }
    }

    (!merged.is_empty()).then_some(merged)
}

