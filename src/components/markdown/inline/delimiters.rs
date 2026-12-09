use super::*;

// 计数器（测试）：闭合预扫逐 token 走了多少步。超长未闭合段落里每个 opener
// 都从自己扫到块尾时，这个数随段落长度平方增长。
#[cfg(test)]
thread_local! {
    pub(crate) static CLOSE_SCAN_STEPS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn note_close_scan_step() {
    CLOSE_SCAN_STEPS.with(|counter| counter.set(counter.get() + 1));
}

pub(crate) fn match_open_delimiter(tokens: &[CharToken], index: usize) -> Option<Delimiter> {
    if matches_sequence(tokens, index, "<strong>") {
        Some(Delimiter::BoldHtml)
    } else if matches_sequence(tokens, index, "<em>") {
        Some(Delimiter::ItalicHtml)
    } else if matches_sequence(tokens, index, "<u>") {
        Some(Delimiter::Underline)
    } else if matches_sequence(tokens, index, "~~") && can_open_emphasis(tokens, index, 2) {
        Some(Delimiter::StrikethroughMarkdown)
    } else if matches_sequence(tokens, index, "==")
        && !CriticMarkupKind::owns_highlight_opener(
            index.checked_sub(1)
                .and_then(|previous| tokens.get(previous))
                .map(|token| token.ch),
            tokens.get(index + 2).map(|token| token.ch),
        )
        && can_open_emphasis(tokens, index, 2)
    {
        Some(Delimiter::HighlightMarkdown)
    } else if matches_sequence(tokens, index, "^") && can_open_script(tokens, index, '^') {
        Some(Delimiter::SuperscriptMarkdown)
    } else if is_single_tilde_delimiter(tokens, index) && can_open_script(tokens, index, '~') {
        Some(Delimiter::SubscriptMarkdown)
    } else if matches_sequence(tokens, index, "**") && can_open_emphasis(tokens, index, 2) {
        Some(Delimiter::BoldMarkdown { marker: '*' })
    } else if matches_sequence(tokens, index, "__") && can_open_emphasis(tokens, index, 2) {
        Some(Delimiter::BoldMarkdown { marker: '_' })
    } else if matches_sequence(tokens, index, "*") && can_open_emphasis(tokens, index, 1) {
        Some(Delimiter::ItalicMarkdown { marker: '*' })
    } else if matches_sequence(tokens, index, "_") && can_open_emphasis(tokens, index, 1) {
        Some(Delimiter::ItalicMarkdown { marker: '_' })
    } else if tokens[index].ch == '`' {
        // Count the run of consecutive backticks.
        let run_len = backtick_run_len(tokens, index);
        // A backtick run is only a valid opener if it is NOT immediately
        // followed by another backtick (no double-counting).
        if run_len > 0 {
            Some(Delimiter::CodeMarkdown { run_len })
        } else {
            None
        }
    } else {
        None
    }
}

/// Returns the length of the consecutive backtick run starting at `index`.
pub(crate) fn backtick_run_len(tokens: &[CharToken], index: usize) -> usize {
    let mut len = 0;
    while index + len < tokens.len() && tokens[index + len].ch == '`' {
        len += 1;
    }
    // A backtick run is only valid if it's not immediately preceded by an
    // additional backtick (the run must start at `index`).
    if index > 0 && tokens[index - 1].ch == '`' {
        return 0;
    }
    len
}

/// 定界串的完整游程长度（`index` 可以落在游程中间）。
pub(crate) fn emphasis_run_length(tokens: &[CharToken], index: usize) -> usize {
    let ch = tokens[index].ch;
    let mut start = index;
    while start > 0 && tokens[start - 1].ch == ch {
        start -= 1;
    }
    let mut end = index;
    while end + 1 < tokens.len() && tokens[end + 1].ch == ch {
        end += 1;
    }
    end - start + 1
}

/// CommonMark 的「rule of 3」：一对 `*`/`_` 定界串里只要有一侧既能开又能闭，
/// 两串长度之和是 3 的倍数、又不同时是 3 的倍数时禁止配对。
/// 少了这条，`**a*b**` 里的单星号会和收尾串的前半配成斜体，`*a**b*` 会配成
/// 两段斜体——界面读法与 CommonMark / 导出都不一致。
pub(crate) fn emphasis_pair_blocked_by_rule_of_three(
    tokens: &[CharToken],
    open_index: usize,
    close_index: usize,
) -> bool {
    let Some(open) = tokens.get(open_index) else {
        return false;
    };
    let marker = open.ch;
    if !matches!(marker, '*' | '_') || close_index <= open_index {
        return false;
    }
    let (open_prev, open_next) = emphasis_run_bounds(tokens, open_index);
    let (close_prev, close_next) = emphasis_run_bounds(tokens, close_index);
    let open_can_close = delimiter_can_close(marker, open_prev, open_next);
    let close_can_open = delimiter_can_open(marker, close_prev, close_next);
    if !(open_can_close || close_can_open) {
        return false;
    }
    let open_len = emphasis_run_length(tokens, open_index);
    let close_len = emphasis_run_length(tokens, close_index);
    (open_len + close_len) % 3 == 0 && !(open_len % 3 == 0 && close_len % 3 == 0)
}

/// 一次闭合预扫的结果。`saw_closable` 记录「扫到过右翼可闭合的候选、只是
/// 被 rule-of-3 之类与 opener 相关的判据拒掉」：只有它为假时，后续 opener
/// 才能安全地复用「从这里往后没有闭合」的负结论。
pub(crate) struct ClosingScan {
    pub(crate) found: bool,
    pub(crate) saw_closable: bool,
}

pub(crate) fn scan_closing_delimiter(
    tokens: &[CharToken],
    index: usize,
    delimiter: Delimiter,
) -> ClosingScan {
    let skip = delimiter.token_len();
    let close_str = delimiter.close();

    // For code spans we look for a matching-length backtick run;
    // for emphasis we just scan for the close string.
    if let Delimiter::CodeMarkdown { .. } = delimiter {
        let mut cursor = index + skip;
        while cursor < tokens.len() {
            if tokens[cursor].ch == '`' && backtick_run_len(tokens, cursor) == skip {
                return ClosingScan {
                    found: true,
                    saw_closable: true,
                };
            }

            cursor += 1;
        }
        return ClosingScan {
            found: false,
            saw_closable: false,
        };
    }

    if matches!(
        delimiter,
        Delimiter::SuperscriptMarkdown | Delimiter::SubscriptMarkdown
    ) {
        let marker = match delimiter {
            Delimiter::SuperscriptMarkdown => '^',
            Delimiter::SubscriptMarkdown => '~',
            _ => unreachable!(),
        };
        return match locate_script_close(tokens, index + skip, marker) {
            Some(_) => ClosingScan {
                found: true,
                saw_closable: true,
            },
            // 脚本闭合遇到第一个记号时只因正文不合法就提前返回，不能据此
            // 断言「后面没有闭合」；更晚的 opener 正文更短，仍可能成立。
            None => ClosingScan {
                found: false,
                saw_closable: true,
            },
        };
    }

    let body_start = index + skip;
    let requires_body = emphasis_requires_body(delimiter);
    let mut cursor = body_start;
    let mut saw_closable = false;
    while cursor < tokens.len() {
        if tokens[cursor].ch == '\\'
            && let Some(escaped_len) = escaped_sequence_token_len(tokens, cursor)
        {
            cursor += 1 + escaped_len;
            continue;
        }

        if let Delimiter::CriticMarkup(mark) = delimiter {
            if mark.kind.closes_at(body_start, cursor, |marker| {
                matches_critic_markup_marker(tokens, cursor, marker)
            }) {
                return ClosingScan {
                    found: true,
                    saw_closable: true,
                };
            }
        } else if matches_sequence(tokens, cursor, &close_str) {
            // Emphasis spans must enclose at least one character; a close
            // sitting immediately after the open (e.g. `**` or `*` `*`) is an
            // empty span and is treated as literal text instead.
            if requires_body && cursor == body_start {
                cursor += 1;
                continue;
            }
            // 与 `parse_until` 用同一套闭合判定。否则这里报“有闭合”、正文扫描却拒
            // 绝全部候选（例如 `_a_b` 里的下划线不能闭合），正文就会被输出两次。
            let closable = can_close_emphasis(tokens, cursor);
            saw_closable |= closable;
            if closable && !emphasis_pair_blocked_by_rule_of_three(tokens, index, cursor) {
                return ClosingScan {
                    found: true,
                    saw_closable: true,
                };
            }
            cursor += 1;
            continue;
        }

        #[cfg(test)]
        note_close_scan_step();
        cursor += 1;
    }

    ClosingScan {
        found: false,
        saw_closable,
    }
}

/// Whether `delimiter` requires a non-empty body. Emphasis and strikethrough
/// markers must enclose at least one character; code spans may be empty and
/// script markers already constrain their bodies elsewhere.
pub(crate) fn emphasis_requires_body(delimiter: Delimiter) -> bool {
    matches!(
        delimiter,
        Delimiter::BoldMarkdown { .. }
            | Delimiter::ItalicMarkdown { .. }
            | Delimiter::StrikethroughMarkdown
            | Delimiter::HighlightMarkdown
            | Delimiter::BoldHtml
            | Delimiter::ItalicHtml
            | Delimiter::Underline
    )
}

pub(crate) fn locate_script_close(tokens: &[CharToken], mut cursor: usize, marker: char) -> Option<usize> {
    let body_start = cursor;
    while cursor < tokens.len() {
        if tokens[cursor].ch == '\\'
            && let Some(escaped_len) = escaped_sequence_token_len(tokens, cursor)
        {
            cursor += 1 + escaped_len;
            continue;
        }

        let is_close = if marker == '~' {
            is_single_tilde_delimiter(tokens, cursor)
        } else {
            tokens[cursor].ch == marker
        };
        if is_close {
            return valid_script_body(tokens, body_start, cursor).then_some(cursor);
        }

        cursor += 1;
    }

    None
}

pub(crate) fn valid_script_body(tokens: &[CharToken], start: usize, end: usize) -> bool {
    start < end
        && tokens[start..end]
            .iter()
            .all(|token| token.ch.is_ascii_alphanumeric())
}

pub(crate) fn is_single_tilde_delimiter(tokens: &[CharToken], index: usize) -> bool {
    tokens.get(index).is_some_and(|token| token.ch == '~')
        && index
            .checked_sub(1)
            .and_then(|prev| tokens.get(prev))
            .is_none_or(|token| token.ch != '~')
        && tokens.get(index + 1).is_none_or(|token| token.ch != '~')
}

pub(crate) fn matches_sequence(tokens: &[CharToken], index: usize, sequence: &str) -> bool {
    sequence
        .chars()
        .enumerate()
        .all(|(offset, ch)| tokens.get(index + offset).is_some_and(|t| t.ch == ch))
}

pub(crate) fn matches_critic_markup_marker(tokens: &[CharToken], index: usize, marker: &str) -> bool {
    marker.chars().enumerate().all(|(offset, character)| {
        tokens.get(index + offset).is_some_and(|token| token.ch == character && !token.literal_char)
    })
}

pub(crate) fn annotation_group_at(tokens: &[CharToken], index: usize) -> Option<AnnotationGroupId> {
    if !matches_critic_markup_marker(tokens, index, AnnotationGroupId::PREFIX) {
        return None;
    }
    let tokens = tokens.get(index..index + AnnotationGroupId::MARKER_LEN)?;
    let mut marker = [0; AnnotationGroupId::MARKER_LEN];
    for (token, byte) in tokens.iter().zip(&mut marker) {
        if token.literal_char || !token.ch.is_ascii() {
            return None;
        }
        *byte = token.ch as u8;
    }
    AnnotationGroupId::parse_marker(std::str::from_utf8(&marker).ok()?)
}

/// CommonMark 可转义集的**唯一判据**：全部 ASCII 标点
/// （``!"#$%&'()*+,-./:;<=>?@[\]^_`{|}~``），外加换行——`\` + 行尾是硬换行。
/// 解析（`escaped_sequence_token_len`）与序列化（`backslash_needs_escape`、表格单元格
/// 切分）都从这里取答案；曾各自维护一份窄白名单，才有「`\#` 显示多余反斜杠」「序列化
/// 与解析对同一处写法判断相反」这类报修。
pub(crate) const fn is_commonmark_escapable(ch: char) -> bool {
    ch.is_ascii_punctuation() || matches!(ch, '\n' | '\r')
}

/// 目标字符前面数到奇数个 `\` 时，它才是被转义的—— CommonMark 的「反斜杠自身
/// 也要转义」就靠这条奇偶规则（`\\*` 里那个 `*` 没被转义）。
///
/// 数法两边不一样：行内解析拿的是 `CharToken` 序列，HTML 导出那侧拿的是原始字节串，
/// 但**判断本身只有一句**，所以留在这里一处。曾出现过「一侧改成连续反斜杠按对消
/// 处理、另一侧还是数总数」这种漂移的苗头，同一个写法就会在界面里算转义、
/// 在导出里不算。
pub(crate) const fn backslash_run_escapes(slashes_before: usize) -> bool {
    slashes_before % 2 == 1
}

pub(crate) fn escaped_sequence_token_len(tokens: &[CharToken], index: usize) -> Option<usize> {
    let next_index = index + 1;
    if next_index >= tokens.len() {
        return None;
    }
    // 编辑可见文本时反斜杠是字面字符：两个反斜杠不是"转义的反斜杠"，`\*` 也不吃掉星号。
    if tokens[index].literal_char {
        return None;
    }

    if matches_sequence(tokens, next_index, "</strong>") {
        Some(9)
    } else if matches_sequence(tokens, next_index, "<strong>") {
        Some(8)
    } else if matches_sequence(tokens, next_index, "</em>") {
        Some(5)
    } else if matches_sequence(tokens, next_index, "<em>") {
        Some(4)
    } else if matches_sequence(tokens, next_index, "</u>") {
        Some(4)
    } else if matches_sequence(tokens, next_index, "<u>") {
        Some(3)
    } else if is_commonmark_escapable(tokens[next_index].ch) {
        Some(1)
    } else {
        None
    }
}

/// 序列化只在 `escaped` 标出的位置写反斜杠——那些是**源码本就带着**的转义
/// （可见文本里「源码用反斜杠换来的字面记号」的字节偏移，升序）。
///
/// 缓冲区是事实源：未编辑块的序列化必须逐字节还原用户写法，裸的 `*`/`~`/`_`
/// 不许被洗成 `\*`/`\~`/`\_`——多出的反斜杠会让「块 markdown ↔ 缓冲区字节」
/// 的对齐整体漂移（搜索高亮、选区落点全部错位）。重新解析同一段
/// 原文得到的仍是同一棵树：当时的定界符读法就是原文的读法。用户新敲的字面
/// 记号同理保持原样（仍是语法候选，补齐配对才成强调）。
/// 裸反斜杠写回时是否要转义成 `\\`：只有当后面跟着的字符会开启一次转义
/// （重新解析会把这个反斜杠吃掉，用户的 `\\` 缩成 `\`、`\*` 丢星号）才需要。
/// 判据与 `escaped_sequence_token_len` 同源（`is_commonmark_escapable`），两端不许各写一份。
/// `C:\Users`、`a\b` 这类后面跟普通字符的反斜杠保持原样，字节不动。
/// 片段末尾的反斜杠看不见下一个片段的首字符（链接的 `[`、别的片段的 `*`），
/// 保守起见转义。
///
/// 链接 title 的写回转义（`escape_link_title`）也调这里：title 以 `"` 收口，
/// 末尾的裸 `\` 会把收口引号一起吃掉，与正文片段末尾同一条保守答案。
pub(crate) fn backslash_needs_escape(text: &str, index: usize) -> bool {
    match text[index + 1..].chars().next() {
        None => true,
        Some(next) => is_commonmark_escapable(next),
    }
}

pub(crate) fn escape_literal_text(text: &str, escaped: &[u32]) -> String {
    let mut output = String::with_capacity(text.len());
    let mut index = 0usize;
    let mut escaped_iter = escaped.iter().copied();
    let mut next_escaped = escaped_iter.next();
    while index < text.len() {
        let ch = text[index..].chars().next().unwrap();
        if next_escaped == Some(index as u32) {
            output.push('\\');
            next_escaped = escaped_iter.next();
        } else if ch == '\\' && backslash_needs_escape(text, index) {
            output.push('\\');
        }
        output.push(ch);
        index += ch.len_utf8();
    }
    output
}

/// 代码片段（行内 code）的空白填充规则，与映射版本一致。
pub(crate) fn escape_code_span_text(text: &str) -> String {
    let needs_padding = !text.is_empty()
        && !text.chars().all(|ch| ch == ' ')
        && (text.starts_with([' ', '`']) || text.ends_with([' ', '`']));
    if !needs_padding {
        return text.to_string();
    }
    let mut markdown = String::with_capacity(text.len() + 2);
    markdown.push(' ');
    markdown.push_str(text);
    markdown.push(' ');
    markdown
}

pub(crate) fn escape_literal_text_with_offset_map(
    text: &str,
    escaped: &[u32],
) -> InlineMarkdownOffsetMap {
    let mut markdown = String::with_capacity(text.len());
    let mut visible_to_markdown = vec![0; text.len() + 1];
    let mut markdown_to_visible = vec![0];
    let mut index = 0usize;
    let mut escaped_iter = escaped.iter().copied();
    let mut next_escaped = escaped_iter.next();

    while index < text.len() {
        let ch = text[index..].chars().next().unwrap();
        // 多字节字符的内部字节槽也要填上同一映射值：这张表按字节索引，内部槽
        // 留在初始化的 0 上，反查会把光标/高亮打到段首。code span 版本按字节
        // 恒等填充无洞，两份口径必须一致。
        for slot in &mut visible_to_markdown[index..index + ch.len_utf8()] {
            *slot = markdown.len();
        }
        let start = markdown.len();
        if next_escaped == Some(index as u32) {
            markdown.push('\\');
            next_escaped = escaped_iter.next();
        } else if ch == '\\' && backslash_needs_escape(text, index) {
            markdown.push('\\');
        }
        markdown.push(ch);
        markdown_to_visible.resize(markdown.len() + 1, index);
        for local in start..markdown.len() {
            markdown_to_visible[local] = index;
        }
        index += ch.len_utf8();
    }
    visible_to_markdown[text.len()] = markdown.len();
    markdown_to_visible[markdown.len()] = text.len();

    InlineMarkdownOffsetMap {
        markdown,
        visible_to_markdown,
        markdown_to_visible,
    }
}

pub(crate) fn escape_code_span_text_with_offset_map(text: &str) -> InlineMarkdownOffsetMap {
    let needs_padding = !text.is_empty()
        && !text.chars().all(|ch| ch == ' ')
        && (text.starts_with([' ', '`']) || text.ends_with([' ', '`']));
    let leading_padding = usize::from(needs_padding);

    let mut markdown = String::new();
    if needs_padding {
        markdown.push(' ');
    }
    markdown.push_str(text);
    if needs_padding {
        markdown.push(' ');
    }

    let mut visible_to_markdown = vec![0; text.len() + 1];
    for (visible, markdown_offset) in visible_to_markdown.iter_mut().enumerate() {
        *markdown_offset = leading_padding + visible;
    }

    let content_start = leading_padding;
    let content_end = leading_padding + text.len();
    let mut markdown_to_visible = vec![0; markdown.len() + 1];
    for (markdown_offset, visible) in markdown_to_visible.iter_mut().enumerate() {
        *visible = if markdown_offset <= content_start {
            0
        } else if markdown_offset >= content_end {
            text.len()
        } else {
            markdown_offset - content_start
        };
    }

    InlineMarkdownOffsetMap {
        markdown,
        visible_to_markdown,
        markdown_to_visible,
    }
}

