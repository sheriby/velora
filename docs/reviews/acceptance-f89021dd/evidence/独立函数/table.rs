mod base{pub fn collect_root_table_candidate_region(lines: &[String], start: usize) -> usize {
    collect_table_candidate_region(lines, start)
}
pub fn collect_table_candidate_region(lines: &[String], start: usize) -> usize {
    let mut index = start + 1;
    while index < lines.len() && is_table_candidate_line(&lines[index]) {
        index += 1;
    }
    index
}
pub fn is_table_candidate_line(line: &str) -> bool {
    strip_table_indent(line)
        .map(str::trim_end)
        .is_some_and(|rest| rest.starts_with('|'))
}
fn strip_table_indent(line: &str) -> Option<&str> {
    let indent = line.bytes().take_while(|b| *b == b' ').count();
    (indent <= 3).then_some(&line[indent..])
}pub(crate) const fn is_commonmark_escapable(ch: char) -> bool {
    ch.is_ascii_punctuation() || matches!(ch, '\n' | '\r')
}}
mod candidate{pub fn collect_root_table_candidate_region(lines: &[String], start: usize) -> usize {
    collect_table_candidate_region(lines, start)
}
pub fn collect_table_candidate_region(lines: &[String], start: usize) -> usize {
    if let Some(end) = valid_table_end(lines, start, 1) {
        return end;
    }
    let mut index = start + 1;
    while index < lines.len() && is_table_candidate_line(&lines[index]) {
        index += 1;
    }
    index
}
pub fn is_table_candidate_line(line: &str) -> bool {
    strip_table_indent(line)
        .map(str::trim_end)
        .is_some_and(|rest| rest.starts_with('|'))
}
fn strip_table_indent(line: &str) -> Option<&str> {
    let indent = line.bytes().take_while(|b| *b == b' ').count();
    (indent <= 3).then_some(&line[indent..])
}
fn valid_table_end(lines: &[String], start: usize, min_columns: usize) -> Option<usize> {
    let header = split_table_cells(lines.get(start)?)?;
    if header.len() < min_columns {
        return None;
    }
    if !is_delimiter_row(lines.get(start + 1)?, header.len()) {
        return None;
    }

    let mut end = start + 2;
    while end < lines.len()
        && !lines[end].trim().is_empty()
        && !pipeless_table_stops_at(lines[end].as_str())
    {
        end += 1;
    }
    Some(end)
}
fn is_delimiter_row(line: &str, columns: usize) -> bool {
    split_table_cells(line).is_some_and(|cells| {
        cells.len() == columns
            && cells
                .iter()
                .all(|cell| parse_alignment_cell(cell).is_some())
    })
}
fn split_table_cells(line: &str) -> Option<Vec<String>> {
    let rest = strip_table_indent(line)?.trim_end();
    if rest.is_empty() {
        return None;
    }
    // Outer pipes are optional (GFM): strip them when present so pipeless rows
    // like `Name | Score` split the same way as `| Name | Score |`.
    let inner = rest.strip_prefix('|').unwrap_or(rest);
    // 行尾是不是外层收尾管道，用同一切分判据判定：手写行 `| a | b \|`
    // 末格以转义竖线收尾（没有外层收尾管道），strip_suffix 会把格内的
    // `\|` 剥掉、丢一个字符。
    let inner = match cell_separator_positions(inner).last() {
        Some(&position) if position + 1 == inner.len() => &inner[..position],
        _ => inner,
    };

    let mut cells = Vec::new();
    let mut cursor = 0usize;
    for position in cell_separator_positions(inner) {
        cells.push(inner[cursor..position].trim().to_string());
        cursor = position + 1;
    }
    cells.push(inner[cursor..].trim().to_string());
    Some(cells)
}
pub(crate) fn cell_separator_positions(text: &str) -> Vec<usize> {
    let chars = text.chars().collect::<Vec<_>>();
    let byte_offsets = chars
        .iter()
        .scan(0usize, |offset, ch| {
            let current = *offset;
            *offset += ch.len_utf8();
            Some(current)
        })
        .collect::<Vec<_>>();
    let is_punctuation = |index: usize| -> bool {
        chars
            .get(index)
            .is_some_and(|ch| is_commonmark_escapable(*ch))
    };

    let mut separators = Vec::new();
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\\' if is_punctuation(index + 1) => {
                index += 2;
            }
            '`' => {
                let mut run_end = index;
                while run_end < chars.len() && chars[run_end] == '`' {
                    run_end += 1;
                }
                let run_len = run_end - index;
                match find_closing_backtick_run(&chars, run_end, run_len) {
                    Some(close_start) => {
                        // 代码段整体跳过：段内不认转义、竖线不是分隔符。
                        index = close_start + run_len;
                    }
                    None => {
                        index = run_end;
                    }
                }
            }
            '|' => {
                separators.push(byte_offsets[index]);
                index += 1;
            }
            _ => {
                index += 1;
            }
        }
    }
    separators
}
fn find_closing_backtick_run(chars: &[char], mut start: usize, run_len: usize) -> Option<usize> {
    while start < chars.len() {
        if chars[start] == '`' {
            let mut end = start;
            while end < chars.len() && chars[end] == '`' {
                end += 1;
            }
            if end - start == run_len {
                return Some(start);
            }
            start = end;
            continue;
        }
        start += 1;
    }
    None
}
fn parse_alignment_cell(cell: &str) -> Option<TableColumnAlignment> {
    let trimmed = cell.trim();
    let left = trimmed.starts_with(':');
    let right = trimmed.ends_with(':');
    let mut core = trimmed;
    if left {
        core = &core[1..];
    }
    if right && !core.is_empty() {
        core = &core[..core.len() - 1];
    }
    // GFM asks for one hyphen per delimiter cell, with at most one optional
    // colon on either end. Demanding three hyphens made valid tables render as
    // plain text: `htmd` writes `| ---- | --- | -- |` when it converts an HTML
    // table, and `|:--|:--:|` headers are common in hand-written Markdown.
    if core.is_empty() || !core.chars().all(|ch| ch == '-') {
        return None;
    }

    Some(match (left, right) {
        (true, true) => TableColumnAlignment::Center,
        (false, true) => TableColumnAlignment::Right,
        (true, false) => TableColumnAlignment::Left,
        (false, false) => TableColumnAlignment::Default,
    })
}
pub enum TableColumnAlignment {
    /// No explicit alignment marker (`---`). Renders left, but stays distinct
    /// from [`Left`](Self::Left) so an unmarked column is not silently rewritten
    /// with a leading colon on the next serialize.
    Default,
    /// Explicit left alignment (`:---`).
    Left,
    /// Center-aligned cells (`:---:`).
    Center,
    /// Right-aligned cells (`---:`).
    Right,
}
fn pipeless_table_stops_at(line: &str) -> bool {
    // 缩进按列折算（空格 1 列、制表符补到 4 的倍数）：`\tcode` 是缩进代码块，
    // 必须与块解析的「最多 3 列」同一条口径，只数空格会把 tab 行吞成表格数据。
    let mut indent_columns = 0usize;
    let mut indent_bytes = 0usize;
    for ch in line.chars() {
        match ch {
            ' ' => indent_columns += 1,
            '\t' => indent_columns += 4 - (indent_columns % 4),
            _ => break,
        }
        indent_bytes += ch.len_utf8();
    }
    if indent_columns > 3 {
        return true;
    }
    let rest = &line[indent_bytes..];
    if rest.is_empty() {
        return false;
    }
    if rest.starts_with('>') {
        return true;
    }
    if rest.starts_with("```") || rest.starts_with("~~~") {
        return true;
    }
    if let Some(after_hash) = rest.strip_prefix('#') {
        if after_hash.is_empty() || after_hash.starts_with([' ', '\t']) {
            return true;
        }
    }
    if matches!(rest.chars().next(), Some('-' | '*' | '_')) {
        let marker = rest.chars().next().unwrap_or('-');
        let count = rest.chars().take_while(|ch| *ch == marker).count();
        if count >= 3 && rest[count..].trim().is_empty() {
            return true;
        }
    }
    if let Some(marker) = rest.chars().next()
        && matches!(marker, '-' | '*' | '+')
        && rest[marker.len_utf8()..].starts_with([' ', '\t'])
    {
        return true;
    }
    let digit_len = rest.bytes().take_while(|byte| byte.is_ascii_digit()).count();
    if digit_len > 0
        && rest[digit_len..].starts_with(['.', ')'])
        && rest[digit_len + 1..].starts_with([' ', '\t'])
    {
        return true;
    }
    false
}pub(crate) const fn is_commonmark_escapable(ch: char) -> bool {
    ch.is_ascii_punctuation() || matches!(ch, '\n' | '\r')
}}
fn main(){for s in ["## 正文","###### 标题","<div>正文</div>","普通正文","# 标题","_ _ _"]{ let doc=format!("|a|b|\n|-|-|\n|c|d|\n{s}"); let lines=doc.lines().map(str::to_owned).collect::<Vec<_>>(); let end=pulldown_cmark::Parser::new_ext(&doc,pulldown_cmark::Options::ENABLE_TABLES).into_offset_iter().find_map(|(e,r)| matches!(e,pulldown_cmark::Event::End(pulldown_cmark::TagEnd::Table)).then_some(doc[..r.end].lines().count())); println!("{s} main {} HEAD {} export {:?}",base::collect_root_table_candidate_region(&lines,0),candidate::collect_root_table_candidate_region(&lines,0),end); }}