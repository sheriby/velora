use super::*;

#[cfg(test)]
pub(crate) mod scan_probe {
    thread_local! { static BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
    pub(crate) fn reset() { BYTES.set(0); }
    pub(crate) fn add(bytes: usize) { BYTES.set(BYTES.get() + bytes); }
    pub(crate) fn bytes() -> usize { BYTES.get() }
}

pub(crate) struct ListMarker {
    pub(crate) kind: BlockKind,
    pub(crate) indent_columns: usize,
    pub(crate) content_indent_columns: usize,
    /// 记号的写法（`+`/`*`/`-`、`.`/`)`），块记录带着它才能显示与序列化都不改用户的原文。
    pub(crate) style: ListMarkerStyle,
    /// 有序项在原文里写下的那个数（`5. 一` 的 5）。无序项为 `None`。
    /// 带着它，界面才不至于把「从 5 起跳」的一族数回 1；序列化也照它落笔。
    pub(crate) numbered_start: Option<usize>,
    pub(crate) text: String,
}


pub(crate) fn line_is_setext_heading_content(line: &str) -> bool {
    let Some(content) = BlockKind::strip_code_fence_indent(line) else {
        return false;
    };
    !content.trim().is_empty()
        && !content.starts_with('\t')
        && !content.contains('\n')
        && BlockKind::parse_atx_heading_line(content).is_none()
        && !BlockKind::parse_separator_line(content)
        && parse_list_marker(content).is_none()
        && !is_quote_start(content)
        && parse_opening_fence(content).is_none()
        && !is_display_math_start(content)
        && !is_block_html_start(content)
        && !is_reference_definition_start(content)
        && !is_footnote_definition_start(content)
}

pub(crate) fn collect_html_fallback_region(lines: &[String], start: usize) -> usize {
    let mut index = start + 1;
    while index < lines.len() {
        if lines[index].trim().is_empty()
            || looks_like_root_block_start(lines, index)
            || parse_standalone_image(&lines[index]).is_some()
        {
            break;
        }
        index += 1;
    }
    index
}

#[derive(Default)]
pub(crate) struct InlineCodeState {
    pub(crate) pending_run: Option<usize>,
    escaped_next: bool,
}

impl InlineCodeState {
    pub(crate) fn consume(&mut self, text: &str) {
        #[cfg(test)]
        scan_probe::add(text.len());
        let mut characters = text.chars().peekable();
        while let Some(character) = characters.next() {
            if self.escaped_next {
                self.escaped_next = false;
                continue;
            }
            if self.pending_run.is_none() && character == '\\' {
                self.escaped_next = true;
                continue;
            }
            if character != '`' { continue; }
            let mut length = 1;
            while characters.peek() == Some(&'`') {
                characters.next();
                length += 1;
            }
            if self.pending_run == Some(length) {
                self.pending_run = None;
            } else if self.pending_run.is_none() {
                self.pending_run = Some(length);
            }
        }
    }
}

#[derive(Clone, Copy, Default)]
struct FenceSuffix {
    backtick: usize,
    tilde: usize,
}

pub(crate) struct MarkdownLookahead {
    backtick_lines: std::collections::HashMap<usize, Vec<usize>>,
    fence_suffix_max: Vec<FenceSuffix>,
}

impl MarkdownLookahead {
    pub(crate) fn new(lines: &[String]) -> Self {
        let mut backtick_lines = std::collections::HashMap::<usize, Vec<usize>>::new();
        for (index, line) in lines.iter().enumerate() {
            #[cfg(test)]
            scan_probe::add(line.len());
            // 后文查询沿用字面游程；转义只影响段落已经读到的前缀状态。
            let mut characters = line.chars().peekable();
            while let Some(character) = characters.next() {
                if character != '`' { continue; }
                let mut length = 1;
                while characters.peek() == Some(&'`') {
                    characters.next();
                    length += 1;
                }
                let occurrences = backtick_lines.entry(length).or_default();
                if occurrences.last() != Some(&index) {
                    occurrences.push(index);
                }
            }
        }
        let mut maximum = FenceSuffix::default();
        let mut fence_suffix_max = vec![maximum];
        for line in lines.iter().rev() {
            #[cfg(test)]
            scan_probe::add(line.len());
            if let Some((marker, length)) = BlockKind::closing_code_fence_run(line) {
                match marker {
                    '`' => maximum.backtick = maximum.backtick.max(length),
                    '~' => maximum.tilde = maximum.tilde.max(length),
                    _ => {}
                }
            }
            fence_suffix_max.push(maximum);
        }
        fence_suffix_max.reverse();
        Self { backtick_lines, fence_suffix_max }
    }

    /// 同长反引号游程是否在 `line..before` 之间出现：空行豁免要先确认闭合同一段落内
    /// 真的存在，别让下一个根块（列表/标题/围栏）之后的反引号影响当前段落的断行。
    pub(crate) fn has_backtick_after_before(
        &self,
        length: usize,
        line: usize,
        before: usize,
    ) -> bool {
        self.backtick_lines.get(&length).is_some_and(|occurrences| {
            let next = occurrences.partition_point(|index| *index < line);
            occurrences.get(next).is_some_and(|index| *index < before)
        })
    }

    pub(super) fn matching_fence(&self, lines: &[String], start: usize, opener: &FenceInfo, line_base: usize) -> Option<usize> {
        let maximum = self.fence_suffix_max.get(line_base + start + 1)?;
        let available = match opener.ch { '`' => maximum.backtick, '~' => maximum.tilde, _ => 0 };
        if available < opener.len { return None; }
        // 首个合法闭合决定边界；继续寻找后续开栏会吞并相邻块（#58）。
        lines.iter().enumerate().skip(start + 1).find_map(|(index, line)| {
            #[cfg(test)]
            scan_probe::add(line.len());
            is_closing_fence(line, opener).then_some(index)
        })
    }
}

pub(crate) fn parse_opening_fence(line: &str) -> Option<FenceInfo> {
    BlockKind::parse_code_fence_opening(BlockKind::strip_code_fence_indent(line)?.trim_end())
}

pub(crate) fn is_closing_fence(line: &str, opener: &FenceInfo) -> bool {
    BlockKind::closes_code_fence(line, opener.ch, opener.len)
}

#[cfg(test)]
pub(crate) fn find_matching_closing_fence(
    lines: &[String],
    start_index: usize,
    opener: &FenceInfo,
) -> Option<usize> {
    MarkdownLookahead::new(lines).matching_fence(lines, start_index, opener, 0)
}

pub(crate) fn is_fenced_div_opening(line: &str) -> bool {
    BlockKind::strip_code_fence_indent(line)
        .and_then(|line| line.strip_prefix(":::"))
        .is_some_and(|suffix| !suffix.trim().is_empty())
}

pub(crate) fn is_fenced_div_closing(line: &str) -> bool {
    BlockKind::strip_code_fence_indent(line).is_some_and(|line| line.trim() == ":::")
}

pub(crate) fn collect_fenced_div_end(lines: &[String], start: usize) -> Option<usize> {
    let mut depth = 1usize;
    for (index, line) in lines.iter().enumerate().skip(start + 1) {
        if is_fenced_div_opening(line) {
            depth += 1;
        } else if is_fenced_div_closing(line) {
            depth -= 1;
            if depth == 0 {
                return Some(index + 1);
            }
        }
    }
    None
}

pub(crate) fn is_unsupported_admonition_opening(line: &str) -> bool {
    BlockKind::strip_code_fence_indent(line).is_some_and(|line| {
        let line = line.trim_start();
        line.starts_with("!!!") || line.starts_with("???")
    })
}

pub(crate) fn leading_indent_columns_and_bytes(line: &str) -> (usize, usize) {
    let mut columns = 0usize;
    let mut bytes = 0usize;
    for ch in line.chars() {
        match ch {
            ' ' => {
                columns += 1;
                bytes += 1;
            }
            '\t' => {
                columns += 4 - (columns % 4);
                bytes += 1;
            }
            _ => break,
        }
    }
    (columns, bytes)
}

pub(crate) fn strip_indented_code_prefix(line: &str) -> Option<&str> {
    if let Some(rest) = line.strip_prefix('\t') {
        Some(rest)
    } else {
        line.strip_prefix("    ")
    }
}

pub(crate) fn display_columns(value: &str) -> usize {
    let mut columns = 0usize;
    for ch in value.chars() {
        match ch {
            '\t' => columns += 4 - (columns % 4),
            _ => columns += 1,
        }
    }
    columns
}

pub(crate) fn strip_leading_columns(line: &str, columns: usize) -> Option<&str> {
    if columns == 0 {
        return Some(line);
    }
    if line.trim().is_empty() {
        return Some("");
    }

    let mut consumed_columns = 0usize;
    for (idx, ch) in line.char_indices() {
        let bytes_after_char = idx + ch.len_utf8();
        match ch {
            ' ' => {
                consumed_columns += 1;
            }
            '\t' => {
                consumed_columns += 4 - (consumed_columns % 4);
            }
            _ => break,
        }

        if consumed_columns >= columns {
            return Some(&line[bytes_after_char..]);
        }
    }

    None
}

/// `dedent_lines` 的同款，另外把「这一行的内容在文件那一行里已经让开了几字节」一起算出来。
///
/// 上级容器（引用的 `> `、列表的缩进）剥掉的字节是解析期就知道的事实；带着它递归下去，
/// 块就能把自己每一行的记号宽度记成**文件口径**的绝对值（`BlockRecord::source_line_prefixes`），
/// 位置换算不必事后拿文件行与模型行比。`origins` 短于 `lines` 时缺的部分按 0 算。
pub(crate) fn dedent_lines_with_origins(
    lines: &[String],
    columns: usize,
    origins: &[usize],
) -> (Vec<String>, Vec<usize>) {
    let mut texts = Vec::with_capacity(lines.len());
    let mut moved = Vec::with_capacity(lines.len());
    for (index, line) in lines.iter().enumerate() {
        let inherited = origins.get(index).copied().unwrap_or(0);
        match strip_leading_columns(line, columns) {
            Some(dedented) => {
                moved.push(inherited + (line.len() - dedented.len()));
                texts.push(dedented.to_string());
            }
            None => {
                moved.push(inherited);
                texts.push(line.clone());
            }
        }
    }
    (texts, moved)
}

pub(crate) fn dedent_lines(lines: &[String], columns: usize) -> Vec<String> {
    lines
        .iter()
        .map(|line| {
            strip_leading_columns(line, columns)
                .unwrap_or(line.as_str())
                .to_string()
        })
        .collect()
}

/// Whether a line opens a list item, using the same oracle the importer uses
/// when it decides whether a blank run continues the current list.
///
/// The serializer needs it for a not-yet-built tail: the separator before the
/// tail follows the same list-group rule as the separator before a parsed root.
pub(crate) fn line_is_list_marker(line: &str) -> bool {
    parse_list_marker(line).is_some()
}

pub(crate) fn parse_list_marker(line: &str) -> Option<ListMarker> {
    let (indent_columns, indent_bytes) = leading_indent_columns_and_bytes(line);
    let rest = &line[indent_bytes..];

    if let Some(marker) = rest.chars().next()
        && matches!(marker, '-' | '*' | '+')
    {
        if BlockKind::parse_separator_line(line) {
            return None;
        }
        let after_marker = &rest[marker.len_utf8()..];
        // 记号后没有空白也可以是列表项：CommonMark 允许空项（记号直接到行尾，
        // 如单独一行 `-`）。记号后跟着别的内容而没有空白时仍是普通文本。
        let (separator_len, text) = match after_marker.chars().next() {
            Some(ch @ (' ' | '\t')) => {
                let text = after_marker.strip_prefix(' ').or_else(|| after_marker.strip_prefix('\t'))?;
                (ch.len_utf8(), text)
            }
            None => (0, ""),
            Some(_) => return None,
        };
        let (kind, text, task_box) =
            if let Some((box_char, prefix_len)) = BlockKind::parse_task_list_item_prefix(text) {
                (
                    BlockKind::TaskListItem {
                        checked: box_char != ' ',
                    },
                    text[prefix_len..].to_string(),
                    (box_char != ' ').then_some(box_char),
                )
            } else {
                (BlockKind::BulletedListItem, text.to_string(), None)
            };
        return Some(ListMarker {
            kind,
            indent_columns,
            // 空项没有正文可对齐：内容缩进取「记号 + 一个空格」的规范值。
            content_indent_columns: if separator_len == 0 {
                display_columns(&line[..indent_bytes + marker.len_utf8()]) + 1
            } else {
                display_columns(&line[..indent_bytes + marker.len_utf8() + separator_len])
            },
            style: ListMarkerStyle {
                bullet: Some(marker),
                delimiter: None,
                task_box,
            },
            numbered_start: None,
            text,
        });
    }

    let (digit_len, marker_len, text) = parse_ordered_list_marker(rest)?;
    let delimiter = match rest.as_bytes().get(digit_len) {
        Some(b'.') => '.',
        Some(b')') => ')',
        _ => return None,
    };
    Some(ListMarker {
        kind: BlockKind::NumberedListItem,
        indent_columns,
        content_indent_columns: if marker_len == 1 {
            display_columns(&line[..indent_bytes + digit_len + 1]) + 1
        } else {
            display_columns(&line[..indent_bytes + digit_len + marker_len])
        },
        style: ListMarkerStyle {
            bullet: None,
            delimiter: Some(delimiter),
            task_box: None,
        },
        numbered_start: rest[..digit_len].parse::<usize>().ok(),
        text: text.to_string(),
    })
}

pub(crate) fn parse_ordered_list_marker(rest: &str) -> Option<(usize, usize, &str)> {
    let digit_len = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if !(1..=9).contains(&digit_len) {
        return None;
    }

    let marker = *rest.as_bytes().get(digit_len)?;
    if !matches!(marker, b'.' | b')') {
        return None;
    }

    // 记号后没有空白也可以是空项（单独一行 `1.`）；有分隔符才要求它存在，
    // 记号后跟着别的内容时按普通文本处理。
    let separator = rest.as_bytes().get(digit_len + 1).copied();
    match separator {
        Some(b' ' | b'\t') => Some((digit_len, 2, &rest[digit_len + 2..])),
        None => Some((digit_len, 1, "")),
        Some(_) => None,
    }
}

pub(crate) fn strip_one_quote_level(line: &str) -> Option<String> {
    let leading_spaces = line.bytes().take_while(|b| *b == b' ').count();
    if leading_spaces > 3 {
        return None;
    }

    let rest = &line[leading_spaces..];
    if !rest.starts_with('>') {
        return None;
    }

    Some(
        rest[1..]
            .strip_prefix(' ')
            .unwrap_or(&rest[1..])
            .to_string(),
    )
}

pub(crate) fn is_quote_start(line: &str) -> bool {
    let trimmed_end = line.trim_end();
    let leading_spaces = trimmed_end.bytes().take_while(|b| *b == b' ').count();
    leading_spaces <= 3 && trimmed_end[leading_spaces..].starts_with('>')
}

pub(crate) fn is_reference_definition_start(line: &str) -> bool {
    let trimmed_end = line.trim_end();
    let leading_spaces = trimmed_end.bytes().take_while(|b| *b == b' ').count();
    if leading_spaces > 3 {
        return false;
    }

    let rest = &trimmed_end[leading_spaces..];
    let Some(label_end) = rest.find("]:") else {
        return false;
    };
    rest.starts_with('[') && label_end > 1
}

pub(crate) fn is_footnote_definition_start(line: &str) -> bool {
    let trimmed_end = line.trim_end();
    let leading_spaces = trimmed_end.bytes().take_while(|b| *b == b' ').count();
    if leading_spaces > 3 {
        return false;
    }

    let rest = &trimmed_end[leading_spaces..];
    let Some(label_end) = rest.find("]:") else {
        return false;
    };
    rest.starts_with("[^") && label_end > 2
}

pub(crate) fn is_reference_definition_title_continuation(line: &str) -> bool {
    crate::components::markdown::references::is_reference_definition_title_continuation(line)
}

pub(crate) fn is_block_html_start(line: &str) -> bool {
    parse_html_block_start(line).is_some()
}

pub(crate) fn collect_closed_html_comment_region(lines: &[String], start: usize) -> Option<usize> {
    match parse_html_block_start(&lines[start])? {
        HtmlBlockStart::Comment => {}
        HtmlBlockStart::Tag { .. } => return None,
    }

    if lines[start].contains("-->") {
        return Some(start + 1);
    }

    let mut index = start + 1;
    while index < lines.len() {
        if lines[index].contains("-->") {
            return Some(index + 1);
        }
        index += 1;
    }

    None
}

pub(crate) fn collect_block_html_region(lines: &[String], start: usize) -> usize {
    match parse_html_block_start(&lines[start]) {
        Some(HtmlBlockStart::Comment) => collect_closed_html_comment_region(lines, start)
            .unwrap_or_else(|| collect_html_fallback_region(lines, start)),
        Some(HtmlBlockStart::Tag {
            self_closing,
            closes_same_line,
            ..
        }) if self_closing || closes_same_line => start + 1,
        Some(HtmlBlockStart::Tag { name, .. })
            if is_raw_text_html_tag(&name) || is_html_container_tag(&name) =>
        {
            collect_raw_text_html_region(lines, start, &name)
        }
        // CommonMark HTML block kinds 6 and 7 end at the next blank line.
        Some(HtmlBlockStart::Tag { .. }) | None => collect_markdown_html_region(lines, start),
    }
}

/// CommonMark HTML block kind 1: the region runs to the matching end tag, and
/// blank lines inside it do not end the block.
pub(crate) fn collect_raw_text_html_region(lines: &[String], start: usize, name: &str) -> usize {
    let mut index = start + 1;
    while index < lines.len() {
        if parse_html_close_tag_name(&lines[index]).is_some_and(|close| close == name) {
            return index + 1;
        }
        index += 1;
    }
    collect_html_fallback_region(lines, start)
}

/// HTML blocks that end at the next blank line. A standalone image line also
/// ends the region so it stays a native image block.
pub(crate) fn collect_markdown_html_region(lines: &[String], start: usize) -> usize {
    let mut index = start + 1;
    while index < lines.len() {
        if lines[index].trim().is_empty() || parse_standalone_image(&lines[index]).is_some() {
            break;
        }
        index += 1;
    }
    index
}

/// `[foo]:` 这种「标签后面什么都没跟」的未完成定义：规范允许目的地写在下一行。
fn reference_definition_label_unfinished(line: &str) -> bool {
    let trimmed_end = line.trim_end();
    let leading_spaces = trimmed_end.bytes().take_while(|b| *b == b' ').count();
    if leading_spaces > 3 {
        return false;
    }

    let rest = &trimmed_end[leading_spaces..];
    let Some(label_end) = rest.find("]:") else {
        return false;
    };
    rest.starts_with('[') && rest[label_end + 2..].trim().is_empty()
}

pub(crate) fn collect_reference_definition_region(lines: &[String], start: usize) -> usize {
    let mut index = start + 1;
    while index < lines.len() && is_reference_definition_title_continuation(&lines[index]) {
        index += 1;
    }
    // URL 换行写法：`]:` 后面什么都不跟时，目的地可以写在下一行。不并进去的话
    // 那一行掉给根循环当正文段落，用户看到一个突兀的 `/url`；标题续行接着收。
    if index == start + 1
        && reference_definition_label_unfinished(&lines[start])
        && lines
            .get(index)
            .is_some_and(|next| crate::components::markdown::references::valid_reference_target_line(next))
        && !looks_like_root_block_start(lines, index)
    {
        index += 1;
        while index < lines.len() && is_reference_definition_title_continuation(&lines[index]) {
            index += 1;
        }
    }
    index
}

pub(crate) fn collect_footnote_definition_region(lines: &[String], start: usize) -> usize {
    let mut index = start + 1;
    while index < lines.len() {
        let line = &lines[index];
        if line.trim().is_empty() {
            index += 1;
            continue;
        }

        let (indent_columns, _) = leading_indent_columns_and_bytes(line);
        if indent_columns > 0 {
            index += 1;
            continue;
        }

        break;
    }
    index
}

pub(crate) fn is_display_math_start(line: &str) -> bool {
    crate::components::latex::starts_display_math_block(line)
}

/// `$$` 起始行、允许任意缩进。
///
/// 人们常把公式写在列表项或缩进块里（Windows 上 Typora 粘过来的文档尤其多），
/// 这类行的缩进可能是 4 个空格或制表符；`is_display_math_start` 只认 ≤3 空格，
/// 于是整块公式会掉进「4 空格缩进代码块」分支、原样显示成代码。
pub(crate) fn is_display_math_start_at_any_indent(line: &str) -> bool {
    line.trim_start().starts_with("$$")
}




pub(crate) fn collect_display_math_region(lines: &[String], start: usize) -> usize {
    // 两端都 trim：调用方可能带着任意缩进过来（`  $$` / `    $$`），
    // 只去掉尾部空白会把缩进当成「同一行里有第二个 `$$`」。
    let opener = lines[start].trim();
    if opener != "$$"
        && opener.get(2..).is_some_and(|rest| {
            crate::components::latex::split_display_math_closing_line(rest).is_some()
        })
    {
        return start + 1;
    }

    let mut index = start + 1;
    while index < lines.len() {
        if crate::components::latex::split_display_math_closing_line(&lines[index]).is_some() {
            return index + 1;
        }

        if lines[index].trim().is_empty() {
            let mut lookahead = index + 1;
            while lookahead < lines.len() && lines[lookahead].trim().is_empty() {
                lookahead += 1;
            }

            // 空行后面那行有关闭符时（关闭后还可跟文字），它结束当前区域
            // （`$$\n\n$$`、以及在公式里空一行都是这种形状），继续往后扫。
            let closes_this_region = lines.get(lookahead).is_some_and(|line| {
                crate::components::latex::split_display_math_closing_line(line).is_some()
            });
            let region_ends = lookahead >= lines.len()
                || (!closes_this_region && looks_like_root_block_start(lines, lookahead));
            if region_ends {
                // 空行段还给接缝：根级空行逻辑按「保留 run-1 + 分隔 1」恰好逐字节
                // 还原；划进块的话序列化端接缝再补一行，往返凭空多一个空行。
                return index;
            }
        }

        index += 1;
    }

    lines.len()
}

pub(crate) fn parse_html_block_start(line: &str) -> Option<HtmlBlockStart> {
    let rest = BlockKind::strip_code_fence_indent(line)?.trim_end();
    if rest.starts_with("<!--") {
        return Some(HtmlBlockStart::Comment);
    }

    let tagged = rest.strip_prefix('<')?;
    let closing = tagged.starts_with('/');
    let tagged = tagged.strip_prefix('/').unwrap_or(tagged);

    let name_len = tagged
        .chars()
        .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '-')
        .count();
    if name_len == 0 {
        return None;
    }

    let name = &tagged[..name_len];
    let suffix = &tagged[name_len..];
    let next = suffix.chars().next()?;
    if !matches!(next, '>' | ' ' | '\t' | '/') {
        return None;
    }

    if closing {
        // Only the CommonMark block-level names open a block; other closing
        // tags stay inline text. A closing tag never wraps following lines.
        return is_block_level_html_tag(name).then(|| HtmlBlockStart::Tag {
            name: name.to_ascii_lowercase(),
            self_closing: true,
            closes_same_line: true,
        });
    }

    Some(HtmlBlockStart::Tag {
        name: name.to_string(),
        self_closing: rest.ends_with("/>") || is_html_void_block_tag(name),
        closes_same_line: rest.contains(&format!("</{name}>")),
    })
}

pub(crate) fn is_html_void_block_tag(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().as_str(), "br" | "hr" | "img")
}

pub(crate) fn parse_html_close_tag_name(line: &str) -> Option<String> {
    let rest = BlockKind::strip_code_fence_indent(line)?.trim_end();
    let tagged = rest.strip_prefix("</")?;
    let name_len = tagged
        .chars()
        .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '-')
        .count();
    if name_len == 0 {
        return None;
    }

    let name = &tagged[..name_len];
    let suffix = &tagged[name_len..];
    let next = suffix.chars().next()?;
    if !matches!(next, '>' | ' ' | '\t') {
        return None;
    }

    Some(name.to_string())
}

pub(crate) fn collect_quote_raw_region(lines: &[String], start: usize) -> usize {
    let mut index = start;
    while index < lines.len() {
        let line = &lines[index];
        if line.trim().is_empty() || !is_quote_start(line) {
            break;
        }
        index += 1;
    }
    index
}

/// 引用区域最后一行是否停在一个未闭合的段落上，从而允许下一行不带记号地
/// 懒续。末行可能还在嵌套引用或列表项里（`> > foo`、`> - foo`）：逐层剥掉
/// 容器记号，只看最内层是不是段落内容。围栏、表格、HTML、定义行这类块级
/// 起点都不算。
pub(crate) fn quote_region_ends_in_open_paragraph(lines: &[String]) -> bool {
    let Some(last) = lines.iter().rev().find(|line| !line.trim().is_empty()) else {
        return false;
    };
    let Some(last) = BlockKind::strip_code_fence_indent(last) else {
        return false;
    };
    let mut current = last.to_string();
    loop {
        let text = current.trim_end();
        if text.is_empty() || text.starts_with('\t') {
            return false;
        }
        if let Some(rest) = text.strip_prefix('>') {
            current = rest.strip_prefix(' ').unwrap_or(rest).to_string();
            continue;
        }
        if parse_opening_fence(text).is_some()
            || is_block_html_start(text)
            || is_footnote_definition_start(text)
            || is_reference_definition_start(text)
            || is_root_table_candidate_line(text)
            || is_display_math_start(text)
            || BlockKind::parse_atx_heading_line(text).is_some()
            || BlockKind::parse_separator_line(text)
        {
            return false;
        }
        if let Some(marker) = parse_list_marker(text) {
            if marker.text.trim().is_empty() {
                return false;
            }
            current = marker.text;
            continue;
        }
        return quote_paragraph_continues(&[current.clone()], 0);
    }
}

/// 引用里剥掉一层 `>` 之后，这一行能不能作为普通段落内容续下去。
/// `build_native_quote_block` 的段落回退循环与引用区域的懒续行判定共用这一份
/// 判据——两边各写一份必然漂移。
pub(crate) fn quote_paragraph_continues(lines: &[String], index: usize) -> bool {
    let line = &lines[index];
    !(line.trim().is_empty()
        || is_quote_start(line)
        || parse_list_marker(line).is_some()
        || parse_opening_fence(line).is_some()
        || strip_indented_code_prefix(line).is_some()
        || quote_content_starts_unsupported(lines, index))
}

pub(crate) fn quote_content_starts_unsupported(lines: &[String], index: usize) -> bool {
    let line = &lines[index];
    is_block_html_start(line)
        || is_footnote_definition_start(line)
        || is_reference_definition_start(line)
        || is_root_table_candidate_line(line)
        || is_display_math_start(line)
        || BlockKind::parse_atx_heading_line(line).is_some()
        || BlockKind::parse_separator_line(line)
        || lines
            .get(index + 1)
            .and_then(|next| BlockKind::parse_setext_underline(next))
            .filter(|_| line_is_setext_heading_content(line))
            .is_some()
}

pub(crate) fn collect_unsupported_quote_region(lines: &[String], start: usize) -> Option<usize> {
    if start >= lines.len() {
        return None;
    }

    let line = &lines[start];
    if is_block_html_start(line) {
        return Some(collect_block_html_region(lines, start));
    }
    if is_footnote_definition_start(line) {
        return Some(collect_footnote_definition_region(lines, start));
    }
    if is_reference_definition_start(line) {
        return Some(collect_reference_definition_region(lines, start));
    }
    if is_root_table_candidate_line(line) {
        return Some(collect_root_table_candidate_region(lines, start));
    }
    if is_display_math_start(line) {
        return Some(collect_display_math_region(lines, start));
    }
    if BlockKind::parse_atx_heading_line(line).is_some() || BlockKind::parse_separator_line(line) {
        return Some(start + 1);
    }
    if lines
        .get(start + 1)
        .and_then(|next| BlockKind::parse_setext_underline(next))
        .filter(|_| line_is_setext_heading_content(line))
        .is_some()
    {
        return Some((start + 2).min(lines.len()));
    }

    None
}

pub(crate) fn collect_list_item_region(lines: &[String], start: usize, marker_indent_columns: usize) -> usize {
    let mut index = start + 1;
    let mut pending_blank_lines = 0usize;
    while index < lines.len() {
        let line = &lines[index];
        if line.trim().is_empty() {
            pending_blank_lines += 1;
            index += 1;
            continue;
        }

        if parse_list_marker(line)
            .is_some_and(|marker| marker.indent_columns <= marker_indent_columns)
        {
            return index.saturating_sub(pending_blank_lines);
        }

        if parse_list_marker(line).is_some() {
            pending_blank_lines = 0;
            index += 1;
            continue;
        }

        let (indent_columns, _) = leading_indent_columns_and_bytes(line);
        if indent_columns <= marker_indent_columns && BlockKind::parse_separator_line(line) {
            return index.saturating_sub(pending_blank_lines);
        }
        if indent_columns > marker_indent_columns || pending_blank_lines == 0 {
            pending_blank_lines = 0;
            index += 1;
            continue;
        }

        return index.saturating_sub(pending_blank_lines);
    }
    index
}

pub(crate) fn looks_like_root_block_start(lines: &[String], index: usize) -> bool {
    let line = &lines[index];
    if line.trim().is_empty() {
        return true;
    }

    parse_opening_fence(line).is_some()
        || is_block_html_start(line)
        || is_footnote_definition_start(line)
        || is_reference_definition_start(line)
        || strip_indented_code_prefix(line).is_some()
        || parse_list_marker(line).is_some()
        || is_quote_start(line)
        || BlockKind::parse_atx_heading_line(line).is_some()
        || BlockKind::parse_separator_line(line)
        || lines
            .get(index + 1)
            .and_then(|next| BlockKind::parse_setext_underline(next))
            .filter(|_| line_is_setext_heading_content(line))
            .is_some()
        || is_root_table_candidate_line(line)
        || is_display_math_start(line)
}

pub(crate) fn attach_child_blocks(
    parent: &Entity<crate::editor::Block>,
    children: Vec<Entity<crate::editor::Block>>,
    cx: &mut Context<Editor>,
) {
    if children.is_empty() {
        return;
    }

    parent.update(cx, move |parent, _cx| {
        parent.children.extend(children);
    });
}

/// 列表项的子块：把它**前面那段空行**在文件里占的字节记到块上，再挂上去。
///
/// 位置换算把兄弟块之间的接缝一律算成「一个换行」，可项的正文与续段之间在文件里隔着空行
/// （`- 外甲` 空一行 `  内乙`）：少算那几位，续段的起点就抬到上一行的换行上（实测在续段
/// 块首打一个字，字写进了那个空行）。空行每一行的字节 = 上级容器已经让开的（`origins`）
/// 加上这一行剩下的，再加上它自己的换行——都是这里当场看得见的事实。
pub(crate) fn attach_item_child(
    parent: &Entity<crate::editor::Block>,
    children: Vec<Entity<crate::editor::Block>>,
    lines: &[String],
    origins: &[usize],
    at: usize,
    blank_lines: usize,
    cx: &mut Context<Editor>,
) {
    if blank_lines > 0 && at >= blank_lines {
        let separator = (at - blank_lines..at)
            .map(|line| {
                origins.get(line).copied().unwrap_or(0) + lines[line].len() + 1
            })
            .sum::<usize>();
        if let Some(first) = children.first() {
            first.update(cx, |child, _cx| {
                child.record.source_separator_bytes = separator as u32;
            });
        }
    }
    attach_child_blocks(parent, children, cx);
}

pub(crate) fn build_code_block(
    cx: &mut Context<Editor>,
    language: Option<SharedString>,
    content: String,
) -> Entity<crate::editor::Block> {
    Editor::new_block(
        cx,
        BlockRecord::new(
            BlockKind::CodeBlock { language },
            InlineTextTree::plain(content),
        ),
    )
}

pub(crate) fn collect_fenced_code_block(
    cx: &mut Context<Editor>,
    lines: &[String],
    start: usize,
    origins: &[usize],
    lookahead: &MarkdownLookahead,
    line_base: usize,
) -> Option<(Entity<crate::editor::Block>, usize)> {
    let fence = parse_opening_fence(&lines[start])?;
    let closing_index = lookahead.matching_fence(lines, start, &fence, line_base)?;
    if is_mermaid_info_string(fence.language.as_ref().map(|language| language.as_ref())) {
        let raw = lines[start..=closing_index].join("\n");
        return Some((
            Editor::new_block(cx, BlockRecord::mermaid(raw)),
            closing_index + 1,
        ));
    }

    // Length is known: closing_index - (start + 1). slice.to_vec()
    // allocates the exact capacity in one shot, vs Vec::new() + while-push
    // which doubles the buffer 2-3 times for any non-trivial code block.
    let code_lines = lines[start + 1..closing_index].to_vec();
    let block = build_code_block(cx, fence.language.clone(), code_lines.join("\n"));
    // 每一行让开几字节 = 上级容器吃掉的（`origins`）+ 本行没剥的东西（内容行就是
    // 切片里那一行，原样进模型）；开闭两行的缩进是 `strip_fence_indent` 当场知道的。
    let prefixes: Vec<u32> = (start + 1..closing_index)
        .map(|at| (origins.get(at).copied().unwrap_or(0)) as u32)
        .collect();
    // 开闭两行的缩进按**文件那一行**记：上级容器已经吃掉的（`origins`）要一起算进去，
    // 否则挂在列表项里的围栏报出来的宽度少几位，核对不上就交回按文件量那条路。
    let open_indent = origins.get(start).copied().unwrap_or(0)
        + lines[start].len()
        - BlockKind::strip_code_fence_indent(&lines[start]).unwrap_or("").len();
    let close_indent = origins.get(closing_index).copied().unwrap_or(0)
        + lines[closing_index].len()
        - BlockKind::strip_code_fence_indent(&lines[closing_index]).unwrap_or("").len();
    block.update(cx, |block, _cx| {
        block.record.source_line_prefixes = prefixes;
        block.record.source_fence_lines = Some((open_indent as u32, close_indent as u32));
    });

    Some((block, closing_index + 1))
}

pub(crate) fn collect_indented_code_block(
    cx: &mut Context<Editor>,
    lines: &[String],
    start: usize,
    origins: &[usize],
) -> Option<(Entity<crate::editor::Block>, usize)> {
    let stripped = strip_indented_code_prefix(&lines[start])?;
    // 每一行被缩进记号吃掉几字节：本行剥掉的（`strip_indented_code_prefix` 当场知道）
    // 加上上级容器已经剥掉的（`origins`）。空行整行都是记号。
    let mut prefixes = vec![(origins.get(start).copied().unwrap_or(0)
        + (lines[start].len() - stripped.len())) as u32];
    let mut code_lines = vec![stripped.to_string()];
    let mut code_index = start + 1;
    // 空行要等：只有后面还接着缩进内容，它才算属于这一族。块尾那一串空行是接缝，
    // 吃掉它模型的行数就比文件多一行（解析期那份账一核对就作废），渲染上还多一个空档。
    let mut pending_blanks: Vec<u32> = Vec::new();
    while code_index < lines.len() {
        let inherited = origins.get(code_index).copied().unwrap_or(0);
        if let Some(stripped) = strip_indented_code_prefix(&lines[code_index]) {
            for blank in pending_blanks.drain(..) {
                prefixes.push(blank);
                code_lines.push(String::new());
            }
            prefixes.push((inherited + (lines[code_index].len() - stripped.len())) as u32);
            code_lines.push(stripped.to_string());
            code_index += 1;
        } else if lines[code_index].trim().is_empty() {
            pending_blanks.push((inherited + lines[code_index].len()) as u32);
            code_index += 1;
        } else {
            break;
        }
    }
    // 没等到缩进内容的那几行留给接缝。
    code_index -= pending_blanks.len();

    let block = build_code_block(cx, None, code_lines.join("\n"));
    block.update(cx, |block, _cx| {
        block.record.source_line_prefixes = prefixes;
        block.record.code_is_indented = true;
    });
    Some((block, code_index))
}

pub(crate) fn raw_block(cx: &mut Context<Editor>, markdown: String) -> Entity<crate::editor::Block> {
    Editor::new_block(cx, BlockRecord::raw_markdown(markdown))
}

pub(crate) fn comment_block(cx: &mut Context<Editor>, markdown: String) -> Entity<crate::editor::Block> {
    Editor::new_block(cx, BlockRecord::comment(markdown))
}

pub(crate) fn html_or_raw_block(cx: &mut Context<Editor>, markdown: String) -> Entity<crate::editor::Block> {
    let document = parse_html_document(&markdown);
    // A stray closing tag parses to an empty document. It stays a block so the
    // source round-trips byte for byte, and `Block::renders_nothing` keeps it
    // out of the rendered view.
    if document.safety == HtmlSafetyClass::RawTextBlock {
        raw_block(cx, markdown)
    } else {
        let mut record = BlockRecord::html(markdown);
        record.html = Some(document);
        Editor::new_block(cx, record)
    }
}

pub(crate) fn math_or_raw_block(cx: &mut Context<Editor>, markdown: String) -> Entity<crate::editor::Block> {
    if parse_display_math_source(&markdown).is_some() {
        Editor::new_block(cx, BlockRecord::math(markdown))
    } else {
        raw_block(cx, markdown)
    }
}

/// 顶格区域的入口：`$$` 行、正文、`$$` 行的经典形状走「模型只存正文」那一支
/// （围栏归结构，见 [`BlockRecord::math_body`]）；其余形状（单行 `$$x^2$$`、闭合行
/// 带尾文、缩进过的写法）整段存原文——那些形状里定界符与正文夹在同一行，
/// 藏起来没有无歧义的落点。
///
/// 容器的子块不用这一支：那边交上来的文本已经剥过容器记号，模型文本与文件行
/// 一一对齐，位置换算靠的正是这份对齐（见 `note_region_line_prefixes`）。
pub(crate) fn math_body_or_raw_block(
    cx: &mut Context<Editor>,
    markdown: String,
) -> Entity<crate::editor::Block> {
    let Some(body) = crate::components::latex::split_display_math_region(&markdown) else {
        return math_or_raw_block(cx, markdown);
    };
    Editor::new_block(cx, BlockRecord::math_body(body))
}

/// 这一块在文件里就是 `lines[region]` 那几行、模型里存的是它们剥掉上级容器记号之后的样子时，
/// 把「每一行让开几字节」记到块上（不变式 23）。
///
/// 这一族形状（HTML、注释、数学、认不出的语法）在模型里存的就是原文，事后**没有记号可剥**
/// 可比——读侧只有解析期这一趟知道上级容器吃掉了多少字节。全零（顶格的块，谁也没剥）就不记，
/// 那份账与不记等价。
pub(crate) fn note_region_line_prefixes(
    block: &Entity<crate::editor::Block>,
    origins: &[usize],
    region: std::ops::Range<usize>,
    cx: &mut Context<Editor>,
) {
    let prefixes = region
        .map(|at| origins.get(at).copied().unwrap_or(0) as u32)
        .collect::<Vec<_>>();
    if prefixes.iter().all(|prefix| *prefix == 0) {
        return;
    }
    block.update(cx, |block, _cx| {
        block.record.source_line_prefixes = prefixes;
    });
}

/// `raw_block` 的容器版：整段原样保留，顺带把每一行让开的字节记下来。
pub(crate) fn raw_block_from_region(
    cx: &mut Context<Editor>,
    lines: &[String],
    origins: &[usize],
    region: std::ops::Range<usize>,
) -> Entity<crate::editor::Block> {
    let block = raw_block(cx, lines[region.clone()].join("\n"));
    note_region_line_prefixes(&block, origins, region, cx);
    block
}

/// `html_or_raw_block` 的容器版。
pub(crate) fn html_or_raw_block_from_region(
    cx: &mut Context<Editor>,
    lines: &[String],
    origins: &[usize],
    region: std::ops::Range<usize>,
) -> Entity<crate::editor::Block> {
    let block = html_or_raw_block(cx, lines[region.clone()].join("\n"));
    note_region_line_prefixes(&block, origins, region, cx);
    block
}

/// `math_or_raw_block` 的容器版（只给「模型里就是这一段」的形状用：数学内容再剥一层缩进的
/// 那种写法每一行对不上文件，别记）。
pub(crate) fn math_or_raw_block_from_region(
    cx: &mut Context<Editor>,
    lines: &[String],
    origins: &[usize],
    region: std::ops::Range<usize>,
) -> Entity<crate::editor::Block> {
    let block = math_or_raw_block(cx, lines[region.clone()].join("\n"));
    note_region_line_prefixes(&block, origins, region, cx);
    block
}

pub(crate) fn collect_comment_block(
    cx: &mut Context<Editor>,
    lines: &[String],
    start: usize,
    origins: &[usize],
) -> Option<(Entity<crate::editor::Block>, usize)> {
    let end = collect_closed_html_comment_region(lines, start)?;
    let block = comment_block(cx, lines[start..end].join("\n"));
    note_region_line_prefixes(&block, origins, start..end, cx);
    Some((block, end))
}

pub(crate) fn native_block(
    cx: &mut Context<Editor>,
    kind: BlockKind,
    markdown: String,
) -> Entity<crate::editor::Block> {
    let title = InlineTextTree::from_markdown_with_critic_markup(
        &markdown, crate::config::EditorSettings::critic_markup(cx),
    );
    let record = BlockRecord::new(kind, title);
    Editor::new_block(cx, record)
}

pub(crate) fn standalone_image_block(cx: &mut Context<Editor>, markdown: String) -> Entity<crate::editor::Block> {
    Editor::new_block(cx, BlockRecord::paragraph(markdown.trim().to_string()))
}

pub(crate) fn is_standalone_image_paragraph(lines: &[String]) -> bool {
    lines.len() == 1 && parse_standalone_image(&lines[0]).is_some()
}

pub(crate) fn starts_with_standalone_image_child_paragraph(lines: &[String]) -> bool {
    if lines.is_empty() || !is_standalone_image_paragraph(&lines[..1]) {
        return false;
    }

    lines.get(1).is_none_or(|next| {
        next.trim().is_empty()
            || parse_list_marker(next).is_some()
            || is_quote_start(next)
            || parse_opening_fence(next).is_some()
            || strip_indented_code_prefix(next).is_some()
            || is_block_html_start(next)
            || is_footnote_definition_start(next)
            || is_reference_definition_start(next)
            || is_root_table_candidate_line(next)
            || is_display_math_start(next)
    })
}

pub(crate) fn append_markdown_to_block(
    block: &Entity<crate::editor::Block>,
    separator: &str,
    markdown: &str,
    cx: &mut Context<Editor>,
) {
    block.update(cx, |block, _cx| {
        let mut title = block.record.title.clone();
        if !separator.is_empty() {
            title.append_tree(InlineTextTree::plain(separator.to_string()));
        }
        title.append_tree(block.inline_tree_from_markdown_with_context(markdown));
        block.record.set_title(title);
        block.sync_edit_mode_from_kind();
        block.sync_render_cache();
    });
}

pub(crate) fn plain_text_paragraph_block(cx: &mut Context<Editor>, text: String) -> Entity<crate::editor::Block> {
    Editor::new_block(cx, BlockRecord::paragraph(text))
}

pub(crate) fn append_quote_separator_children(
    children: &mut Vec<Entity<crate::editor::Block>>,
    count: usize,
    cx: &mut Context<Editor>,
) {
    for _ in 0..count {
        children.push(native_block(cx, BlockKind::Paragraph, String::new()));
    }
}

pub(crate) fn build_native_footnote_definition_block(
    cx: &mut Context<Editor>,
    lines: &[String],
    origins: &[usize],
) -> Option<Entity<crate::editor::Block>> {
    let (id, first_line) = parse_footnote_definition_head(lines.first()?)?;
    let mut body_lines = Vec::new();
    let mut body_origins = Vec::new();
    if !first_line.is_empty() {
        body_origins.push(origins.first().copied().unwrap_or(0) + lines.first()?.trim_end().len() - first_line.len());
        body_lines.push(first_line);
    }

    for (index, line) in lines.iter().enumerate().skip(1) {
        let inherited = origins.get(index).copied().unwrap_or(0);
        if line.trim().is_empty() {
            body_origins.push(inherited + line.len());
            body_lines.push(String::new());
        } else {
            let stripped = strip_leading_columns(line, 4).unwrap_or(line.as_str());
            body_origins.push(inherited + line.len() - stripped.len());
            body_lines.push(stripped.to_string());
        }
    }

    let children =
        Editor::build_blocks_from_lines_with_origins(cx, &body_lines, false, ChunkCursor::WHOLE_DOCUMENT, &body_origins)
            .0;
    // 脚注体里的空行被解析成空段落子块，它们不是内容，只是两段之间的
    // 空隙。把「首段之后」的空段收进下一段的 `source_separator_bytes`
    // （空段数 + 1：首尾两行自己那一个换行不在空段里），序列化与源码映射
    // 才与普通子块用同一把尺。首段之前的空段与尾部空段保持原样。
    let mut kept_children = Vec::with_capacity(children.len());
    let mut pending_blank_children = Vec::new();
    let mut seen_real_child = false;
    for child in children {
        let blank = {
            let child = child.read(cx);
            child.kind() == BlockKind::Paragraph
                && child.record.title.visible_text().is_empty()
                && child.children.is_empty()
        };
        if blank && seen_real_child {
            pending_blank_children.push(child);
            continue;
        }
        if !blank {
            if !pending_blank_children.is_empty() {
                let separators = pending_blank_children.len() as u32 + 1;
                child.update(cx, |child, _cx| {
                    child.record.source_separator_bytes = separators;
                });
                pending_blank_children.clear();
            }
            seen_real_child = true;
        }
        kept_children.push(child);
    }
    kept_children.extend(pending_blank_children);
    let block = Editor::new_block(
        cx,
        BlockRecord::new(BlockKind::FootnoteDefinition, InlineTextTree::plain(id)),
    );
    attach_child_blocks(&block, kept_children, cx);
    Some(block)
}

