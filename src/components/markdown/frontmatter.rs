//! YAML front matter 的共享解析。
//!
//! 编辑器的属性卡渲染与 HTML 导出（GitHub 风格 key/value 表）共用同一套
//! 行解析，保证「编辑器里看到什么」和「导出写了什么」来自同一份数据。
//! 刻意不做完整 YAML 解析：front matter 展示只承担一眼能读的元数据概览，
//! 编辑与保存始终针对原始字节。

fn is_front_matter_fence_line(line: &str) -> bool {
    line.trim_end_matches(['\r', '\n']) == "---"
}

/// YAML 属性之间以及块标量内部可以留空行。跨空行时核对属性形状，避免把后文的水平线当成关闭围栏。
pub(crate) fn front_matter_closing_line(
    mut lines: impl Iterator<Item = impl AsRef<str>>,
) -> Option<usize> {
    if !is_front_matter_fence_line(lines.next()?.as_ref()) {
        return None;
    }
    let mut saw_blank = false;
    let mut has_internal_blank = false;
    let mut saw_property = false;
    let mut metadata_only = true;
    for (index, line) in lines.enumerate() {
        let line = line.as_ref();
        if is_front_matter_fence_line(line) {
            return (!has_internal_blank || (saw_property && metadata_only)).then_some(index + 1);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            saw_blank = true;
            continue;
        }
        has_internal_blank |= saw_blank;
        if ignored_metadata_line(trimmed) {
            continue;
        }
        if front_matter_property(line).is_some() {
            saw_property = true;
        } else if !saw_property || !(line.starts_with([' ', '\t']) || trimmed.starts_with("- ")) {
            metadata_only = false;
        }
        if has_internal_blank && !metadata_only {
            return None;
        }
    }
    None
}

fn front_matter_property(line: &str) -> Option<(&str, &str)> {
    if line.starts_with([' ', '\t']) {
        return None;
    }
    let line = line.trim_end();
    // 链接与时间里的冒号也是正文。只有块映射的分隔冒号可以把水平线之间的文字认作属性。
    for (offset, _) in line.match_indices(':') {
        let value = line.get(offset + 1..)?;
        if !value.is_empty() && !value.starts_with([' ', '\t']) {
            continue;
        }
        let key = line.get(..offset)?.trim_end();
        if let Some(quote) = key.chars().next().filter(|ch| matches!(ch, '\'' | '"')) {
            if let Some(quoted) = key.strip_prefix(quote)?.strip_suffix(quote) {
                return Some((quoted, value));
            }
            continue;
        }
        if key.is_empty() || key.starts_with(['[', '{', '#']) || key.starts_with("- ") {
            return None;
        }
        return Some((key, value));
    }
    None
}

fn ignored_metadata_line(trimmed: &str) -> bool {
    trimmed == "---" || trimmed == "..." || trimmed.starts_with('#')
}

/// 剥掉文档开头的 `---` 围栏对，返回围栏内的 YAML 主体。
/// 围栏不完整（没有关闭行）时原样返回。
pub(crate) fn front_matter_body(raw: &str) -> String {
    let body = raw
        .strip_prefix("---\r\n")
        .or_else(|| raw.strip_prefix("---\n"))
        .unwrap_or(raw);
    let body = body
        .strip_suffix("\r\n---")
        .or_else(|| body.strip_suffix("\n---"))
        .unwrap_or(body);
    body.to_string()
}

/// 把 YAML 主体解析成顶层 key → 值列表：
/// - 顶层 `key: value` 开新行；value 为空时由后续缩进行/列表项填充；
/// - 列表项（`- x`）与缩进续行并入上一个 key 的值列表。
pub(crate) fn parse_front_matter_rows(body: &str) -> Vec<(String, Vec<String>)> {
    let mut rows: Vec<(String, Vec<String>)> = Vec::new();
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // YAML 文档标记与注释不是上一项的值：把它们填进属性卡会显示成
        // 由分隔符/注释文本组成的假值行。
        if ignored_metadata_line(trimmed) {
            continue;
        }
        if let Some((key, value)) = front_matter_property(line) {
            let mut values = Vec::new();
            let value = value.trim();
            // YAML 块标量指示符（>、|、>-、|+ …）本身不是内容，跳过，
            // 让后续缩进行充当值——否则属性面板会渲染出一个孤零零的 ">"。
            if !value.is_empty() && !is_block_scalar_indicator(value) {
                values.push(value.to_string());
            }
            rows.push((key.trim().to_string(), values));
            continue;
        }
        let value = trimmed.strip_prefix("- ").unwrap_or(trimmed).trim();
        if !value.is_empty()
            && let Some(row) = rows.last_mut()
        {
            row.1.push(value.to_string());
        }
    }
    rows
}

/// `>`/`|` 加可选的 `+`/`-`/数字修饰（如 `>-`、`|2`）是 YAML 块标量指示符。
fn is_block_scalar_indicator(value: &str) -> bool {
    let mut chars = value.chars();
    matches!(chars.next(), Some('|') | Some('>'))
        && chars.all(|ch| matches!(ch, '+' | '-' | '0'..='9'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_lines_keep_front_matter_properties_and_block_scalars() {
        for metadata in [
            "title: 标题\n\ntags: [x]",
            "description: |\n  第一段\n\n  第二段",
        ] {
            let source = format!("---\n{metadata}\n---\n正文");
            assert_eq!(front_matter_closing_line(source.lines()), Some(1 + metadata.lines().count()));
        }
        for source in [
            "---\n\n# 标题\n---",
            "---\n普通段落\n\n标签: 后文\n---",
            "---\ntitle: 标题\n\n普通段落\n---",
        ] {
            assert_eq!(front_matter_closing_line(source.lines()), None, "{source}");
        }
    }

    #[test]
    fn prose_colons_between_rules_do_not_open_front_matter() {
        for line in ["[官网](https://example.org)", "https://example.org", "12:30 开会", "[官网]: https://example.org"] {
            let source = format!("---\n\n# 资料\n\n{line}\n\n---\n\n正文");
            assert_eq!(front_matter_closing_line(source.lines()), None, "{line}");
        }
        let source = "---\n\n\"文档: 标题\": 示例\n更新日期:\t2026-12-12\n地址: https://example.org\n---";
        assert_eq!(front_matter_closing_line(source.lines()), Some(5));
        let rows = parse_front_matter_rows(&front_matter_body(source));
        assert_eq!(rows[0].0, "文档: 标题");
        assert_eq!(rows[0].1, ["示例"]);
    }

    #[test]
    fn front_matter_body_strips_fences_both_newline_styles() {
        assert_eq!(front_matter_body("---\nname: x\n---"), "name: x");
        assert_eq!(front_matter_body("---\r\nname: x\r\n---"), "name: x");
        assert_eq!(front_matter_body("name: x"), "name: x");
    }

    #[test]
    fn parse_front_matter_rows_skips_document_markers_and_comments() {
        let body = "name: x\n---\n...\n# note\nnext: y";
        assert_eq!(
            parse_front_matter_rows(body),
            vec![
                ("name".to_string(), vec!["x".to_string()]),
                ("next".to_string(), vec!["y".to_string()]),
            ],
            "YAML 文档标记与注释被当成了上一个 key 的值"
        );
    }

    #[test]
    fn parse_front_matter_rows_groups_scalars_lists_and_nested_lines() {
        let body = "name: agent\ntemperature: 0.1\ntools:\n  write: true\nskills:\n  - a\n  - b";
        let rows = parse_front_matter_rows(body);

        assert_eq!(rows[0], ("name".into(), vec!["agent".into()]));
        assert_eq!(rows[1], ("temperature".into(), vec!["0.1".into()]));
        assert_eq!(
            rows[2],
            ("tools".into(), vec!["write: true".into()])
        );
        assert_eq!(
            rows[3],
            ("skills".into(), vec!["a".into(), "b".into()])
        );
    }

    #[test]
    fn parse_front_matter_rows_skips_stray_lines_before_any_key() {
        assert!(parse_front_matter_rows("- orphan\nkey: v")[0].0 == "key");
    }

    #[test]
    fn parse_front_matter_rows_drops_block_scalar_indicators() {
        let body = "argument-hint: >\n  输入格式: \"生成算子\"\n  参数: npu";
        let rows = parse_front_matter_rows(body);

        assert_eq!(rows[0].0, "argument-hint");
        assert_eq!(
            rows[0].1,
            vec!["输入格式: \"生成算子\"", "参数: npu"],
            "块标量指示符 > 不应出现在值里"
        );
    }
}
