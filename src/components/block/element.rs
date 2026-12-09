pub(super) use std::cell::{Cell, RefCell};

thread_local! {
    static MEASURE_COUNT: Cell<usize> = const { Cell::new(0) };
}
pub(super) use std::ops::Range;
pub(super) use std::rc::Rc;

pub(super) use gpui::FontSizedTextRun as TextRun;
pub(super) use gpui::*;

pub(super) use super::{
    Block, BlockKind, InlineFootnoteHit, InlineLinkHit, ShapeMemoEntry, ShapeMemoKey,
    code_highlight_color, code_highlight_font_decoration,
};
pub(super) use crate::components::HtmlCssColor;
pub(super) use crate::theme::{ThemeColors, ThemeManager};

const SOURCE_LINE_NUMBER_MIN_DIGITS: usize = 2;
const SOURCE_LINE_NUMBER_GAP: f32 = 16.0;
const SOURCE_LINE_NUMBER_DIGIT_WIDTH_RATIO: f32 = 0.62;

pub(crate) fn prose_line_breaks(text: &str) -> Vec<usize> {
    use icu_segmenter::options::{LineBreakOptions, LineBreakStrictness, LineBreakWordOption};
    use icu_segmenter::{LineSegmenter, LineSegmenterBorrowed};
    static SEGMENTER: std::sync::OnceLock<LineSegmenterBorrowed<'static>> =
        std::sync::OnceLock::new();
    let segmenter = SEGMENTER.get_or_init(|| {
        let mut options = LineBreakOptions::default();
        options.strictness = Some(LineBreakStrictness::Strict);
        options.word_option = Some(LineBreakWordOption::Normal);
        LineSegmenter::new_dictionary(options)
    });
    segmenter.segment_str(text).collect()
}

fn prose_spacing(
    text: &str,
    code_ranges: &[Range<usize>],
    letter_spacing: Pixels,
    code_gap: Pixels,
    autospace: Pixels,
    marked_range: Option<Range<usize>>,
) -> Vec<(usize, Pixels)> {
    use unicode_segmentation::UnicodeSegmentation;
    let is_han = |c: char| matches!(c, '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{323af}');
    let is_latin = |c: char| c.is_ascii_alphanumeric() || matches!(c, '\u{00c0}'..='\u{024f}');
    let mut ranges = code_ranges.iter().peekable();
    let mut previous: Option<(char, Option<usize>)> = None;
    let mut spacing = Vec::new();
    for (index, grapheme) in text.grapheme_indices(true) {
        while ranges.peek().is_some_and(|range| range.end <= index) {
            ranges.next();
        }
        let code = ranges
            .peek()
            .filter(|range| range.contains(&index))
            .map(|range| range.start);
        let character = grapheme.chars().next().unwrap();
        if let Some((before, previous_code)) = previous {
            let mut gap = px(0.0);
            if previous_code != code {
                if previous_code.is_some() {
                    gap += code_gap;
                }
                if code.is_some() {
                    gap += code_gap;
                }
            }
            if previous_code.is_none()
                && code.is_none()
                && !before.is_whitespace()
                && !character.is_whitespace()
            {
                gap += letter_spacing;
            }
            // 输入法预编辑的拼音是临时文本：它和两侧已上屏文字之间不是真正
            // 的「中文/英文」边界，加上 autospacing 会让拼音看起来和正文断开。
            let at_marked_edge = marked_range
                .as_ref()
                .is_some_and(|range| index == range.start || index == range.end);
            if !at_marked_edge
                && !(previous_code.is_some() && code.is_some())
                && ((is_han(before) && is_latin(character))
                    || (is_latin(before) && is_han(character)))
            {
                gap += autospace;
            }
            if gap > px(0.0) {
                spacing.push((index, gap));
            }
        }
        previous = Some((character, code));
    }
    if previous.is_some_and(|(_, code)| code.is_some()) {
        spacing.push((text.len(), code_gap));
    }
    spacing
}

/// 在整块文本已排版的各行上复现渲染期的水平间距：行内代码两侧的 `code_gap`、
/// 相邻非空白字形间的 `letter_spacing`、中西文边界的 autospacing。折行前调用，
/// 行宽随间距增长。`marked_range` 是显示文本坐标下的输入法预编辑区，其两侧
/// 边界不参与 autospacing。
///
/// 表格列宽测量与正文渲染必须走同一条管线：测量不加间距，水位法钉在
/// 「测量内容宽 + 余量」上的列，渲染时因间距变宽必然 mid-word 折行。
pub(crate) fn add_render_spacing(
    lines: &mut [WrappedLine],
    code_ranges: &[Range<usize>],
    letter_spacing: Pixels,
    code_gap: Pixels,
    font_size: Pixels,
    marked_range: Option<&Range<usize>>,
) {
    let mut line_start = 0;
    for line in lines.iter_mut() {
        let line_end = line_start + line.len();
        let ranges: Vec<_> = code_ranges
            .iter()
            .filter(|range| range.start < line_end && line_start < range.end)
            .map(|range| {
                range.start.saturating_sub(line_start)..range.end.min(line_end) - line_start
            })
            .collect();
        let marked_range = marked_range.filter(|range| !range.is_empty()).and_then(|range| {
            let start = range.start.max(line_start);
            let end = range.end.min(line_end);
            (start < end).then_some(start - line_start..end - line_start)
        });
        let spacing = prose_spacing(
            &line.text,
            &ranges,
            letter_spacing,
            code_gap,
            font_size * 0.25,
            marked_range,
        );
        line.add_horizontal_spacing(&spacing);
        line_start += line.len() + 1;
    }
}

fn inline_code_background_bounds(
    segment: Bounds<Pixels>,
    baseline: Pixels,
    ascent: Pixels,
    descent: Pixels,
    padding: Point<Pixels>,
) -> Bounds<Pixels> {
    Bounds::from_corners(
        point(
            segment.left() - padding.x,
            (segment.top() + baseline - ascent - padding.y).max(segment.top() + px(1.0)),
        ),
        point(
            segment.right() + padding.x,
            (segment.top() + baseline + descent + padding.y).min(segment.bottom() - px(1.0)),
        ),
    )
}

pub(crate) fn source_line_count(text: &str) -> usize {
    text.split('\n').count().max(1)
}

pub(crate) fn source_line_number_gutter_width(line_count: usize, font_size: Pixels) -> Pixels {
    let digits = line_count
        .max(1)
        .to_string()
        .len()
        .max(SOURCE_LINE_NUMBER_MIN_DIGITS);
    // 箭头占独立的一字宽槽；所有源码块都预留，避免长行出现或展开时正文横跳。
    px(digits as f32 * f32::from(font_size) * SOURCE_LINE_NUMBER_DIGIT_WIDTH_RATIO)
        + px(SOURCE_LINE_NUMBER_GAP)
        + font_size
        + px(4.0)
}

fn source_gutter_columns(text_left: Pixels, font_size: Pixels) -> (Pixels, Pixels) {
    let marker_left = text_left - px(SOURCE_LINE_NUMBER_GAP / 2.0) - font_size;
    (marker_left - px(4.0), marker_left)
}

pub(crate) fn source_text_bounds(bounds: Bounds<Pixels>, gutter_width: Pixels) -> Bounds<Pixels> {
    if gutter_width <= px(0.0) {
        return bounds;
    }

    let max_gutter = (f32::from(bounds.size.width) - 1.0).max(0.0);
    let gutter_width = px(f32::from(gutter_width).min(max_gutter));
    Bounds::new(
        point(bounds.origin.x + gutter_width, bounds.origin.y),
        size(
            (bounds.size.width - gutter_width).max(px(1.0)),
            bounds.size.height,
        ),
    )
}

pub(crate) fn source_line_number_tops(lines: &[std::sync::Arc<WrappedLine>], line_height: Pixels) -> Vec<Pixels> {
    let mut tops = Vec::with_capacity(lines.len());
    let mut y = Pixels::default();
    for line in lines {
        tops.push(y);
        y += wrapped_line_height(line, line_height);
    }
    tops
}

pub(crate) fn build_text_runs(
    input: &Block,
    display_text: &SharedString,
    base_run: &TextRun,
    underline_thickness: Pixels,
    link_color: Hsla,
    code_text: Hsla,
    show_inline_code_backgrounds: bool,
    code_font_family: &str,
    code_font_size: Pixels,
    highlight_bg: Hsla,
) -> Vec<TextRun> {
    #[cfg(test)]
    probe::note_text_runs_build();
    let spans = input.inline_spans();
    let mut boundaries = vec![0, display_text.len()];
    for span in spans {
        boundaries.push(span.range.start);
        boundaries.push(span.range.end);
    }
    if let Some(marked_range) = input.marked_range.as_ref() {
        boundaries.push(marked_range.start);
        boundaries.push(marked_range.end);
    }
    boundaries.sort_unstable();
    boundaries.dedup();

    let marked_range = input.marked_range.as_ref();
    let mut runs = Vec::new();
    let mut span_idx = 0usize;
    for boundary_pair in boundaries.windows(2) {
        let start = boundary_pair[0];
        let end = boundary_pair[1];
        if start >= end {
            continue;
        }

        // Spans are stored in ascending order and boundaries are sorted, so
        // we can advance a single index instead of re-scanning per boundary.
        while span_idx < spans.len() && spans[span_idx].range.end <= start {
            span_idx += 1;
        }
        let active_span = spans
            .get(span_idx)
            .filter(|span| span.range.start <= start && start < span.range.end);

        let inline_style = active_span.map(|s| s.style).unwrap_or_default();
        let html_style = active_span.and_then(|s| s.html_style);
        let is_link = active_span.map(|s| s.link.is_some()).unwrap_or(false);
        let is_footnote = active_span.map(|s| s.footnote.is_some()).unwrap_or(false);
        let is_marked = marked_range
            .map(|range| start < range.end && range.start < end)
            .unwrap_or(false);

        let mut font = base_run.font.clone();
        if inline_style.code {
            font.family = SharedString::from(code_font_family.to_string());
            if show_inline_code_backgrounds && font.weight < FontWeight::MEDIUM {
                font.weight = FontWeight::MEDIUM;
            }
        }
        if inline_style.bold && font.weight < FontWeight::BOLD {
            font.weight = FontWeight::BOLD;
        }
        let decoration = inline_style.text_decoration(is_link, is_footnote, is_marked);
        if decoration.italic {
            font.style = FontStyle::Italic;
        }

        let mut run_color = if is_link || is_footnote {
            link_color
        } else if inline_style.code && show_inline_code_backgrounds {
            code_text
        } else if inline_style.bold
            && !input.is_source_raw_mode()
            && !matches!(input.kind(), BlockKind::Heading { .. })
        {
            link_color
        } else {
            base_run.color
        };
        if let Some(style) = html_style
            && let Some(color) = style.color
        {
            run_color = html_css_color_to_hsla(color, run_color);
        }
        let underline = decoration.underline.then_some(UnderlineStyle {
            color: Some(run_color),
            thickness: underline_thickness,
            wavy: false,
        });
        let strikethrough = decoration
            .strikethrough
            .then_some(StrikethroughStyle {
                color: Some(run_color),
                thickness: underline_thickness,
            });

        // Inline code is painted as separate rounded fragments below the text.
        let mut background_color = base_run.background_color;
        if inline_style.has_highlight_background() {
            background_color = Some(highlight_bg);
        }
        if let Some(style) = html_style
            && let Some(color) = style.background_color
        {
            background_color = Some(html_css_color_to_hsla(color, run_color));
        }

        runs.push(TextRun {
            run: gpui::TextRun {
                len: end - start,
                font,
                color: run_color,
                background_color,
                underline,
                strikethrough,
                // 行内代码跟随「代码块字体大小」设置（显示态与编辑态
                // 必须同字号，否则点击进入编辑的瞬间字号会跳变）。
            },
            font_size: inline_style.code.then_some(code_font_size),
        });
    }

    if runs.is_empty() {
        vec![base_run.clone()]
    } else {
        runs
    }
}

fn html_css_color_to_hsla(color: HtmlCssColor, current_color: Hsla) -> Hsla {
    match color {
        HtmlCssColor::CurrentColor => current_color,
        HtmlCssColor::Rgba(color) => Hsla::from(Rgba {
            r: color.red as f32 / 255.0,
            g: color.green as f32 / 255.0,
            b: color.blue as f32 / 255.0,
            a: color.alpha.clamp(0.0, 1.0),
        }),
    }
}

fn build_code_text_runs(
    input: &Block,
    display_text: &SharedString,
    base_run: &TextRun,
    underline_thickness: Pixels,
    colors: &ThemeColors,
    code_font_family: &str,
) -> Vec<TextRun> {
    #[cfg(test)]
    probe::note_text_runs_build();
    let highlight_spans = input
        .code_highlight_result()
        .map(|r| r.spans.as_slice())
        .unwrap_or(&[]);
    // 数学块聚焦编辑的是 LaTeX 源码：整块等宽。代码块与源码
    // 分块的 base run 已由调用方换成代码字体，只有数学块还需要这里补。
    let force_code_font = input.kind() == BlockKind::MathBlock;
    let mut boundaries = vec![0, display_text.len()];
    for span in highlight_spans {
        boundaries.push(span.range.start);
        boundaries.push(span.range.end);
    }
    if let Some(marked_range) = input.marked_range.as_ref() {
        boundaries.push(marked_range.start);
        boundaries.push(marked_range.end);
    }
    boundaries.sort_unstable();
    boundaries.dedup();

    let marked_range = input.marked_range.as_ref();
    let mut runs = Vec::new();
    let mut span_idx = 0usize;
    for boundary_pair in boundaries.windows(2) {
        let start = boundary_pair[0];
        let end = boundary_pair[1];
        if start >= end {
            continue;
        }

        let is_marked = marked_range
            .map(|range| start < range.end && range.start < end)
            .unwrap_or(false);
        while span_idx < highlight_spans.len() && highlight_spans[span_idx].range.end <= start {
            span_idx += 1;
        }
        let active_highlight = highlight_spans
            .get(span_idx)
            .filter(|span| span.range.start <= start && start < span.range.end);
        let run_color = active_highlight
            .map(|span| code_highlight_color(colors, span.class))
            .unwrap_or(base_run.color);

        let mut font = base_run.font.clone();
        if force_code_font {
            font.family = SharedString::from(code_font_family.to_string());
        }
        let mut highlighted_strikethrough = false;
        let mut highlighted_underline = false;
        if let Some(span) = active_highlight {
            let (bold, italic, strike, underline) = code_highlight_font_decoration(span.class);
            if bold && font.weight < FontWeight::BOLD {
                font.weight = FontWeight::BOLD;
            }
            if italic {
                font.style = FontStyle::Italic;
            }
            highlighted_strikethrough = strike;
            highlighted_underline = underline;
        }

        runs.push(TextRun {
            run: gpui::TextRun {
                len: end - start,
                font,
                color: run_color,
                background_color: base_run.background_color,
                underline: (is_marked || highlighted_underline).then_some(UnderlineStyle {
                    color: Some(run_color),
                    thickness: underline_thickness,
                    wavy: false,
                }),
                strikethrough: highlighted_strikethrough.then_some(StrikethroughStyle {
                    color: Some(run_color),
                    thickness: underline_thickness,
                }),
            },
            font_size: None,
        });
    }

    if runs.is_empty() {
        vec![base_run.clone()]
    } else {
        runs
    }
}

/// Compute byte ranges of each hard-line (`\n`-separated) segment in the
/// visible text.  Index `i` in the returned Vec corresponds to the `i`-th
/// WrappedLine produced by `shape_text`.
pub(super) fn hard_line_ranges(text: &str) -> Vec<Range<usize>> {
    #[cfg(test)]
    probe::note_build();
    let mut ranges = Vec::new();
    let mut start = 0;
    for (idx, _) in text.match_indices('\n') {
        ranges.push(start..idx);
        start = idx + 1;
    }
    ranges.push(start..text.len());
    ranges
}

/// 形状探针：整块行表的构建次数。一次派发（一次命中测试、一帧 prepaint）
/// 只准造一张表，行内 span 数再多也只造一张。thread-local：并行测试各数各的。
#[cfg(test)]
mod probe {
    use super::Pixels;
    use std::cell::Cell;
    thread_local! {
        pub(super) static SHAPED_LINES: Cell<usize> = const { Cell::new(0) };
        pub(super) static PAINTED_GLYPHS: Cell<usize> = const { Cell::new(0) };
        pub(super) static PAINTED_LINES: Cell<usize> = const { Cell::new(0) };
        static HARD_LINE_RANGE_BUILDS: Cell<u64> = const { Cell::new(0) };
        static TEXT_RUNS_BUILDS: Cell<u64> = const { Cell::new(0) };
        static INLINE_CODE_SIZE: Cell<Option<Pixels>> = const { Cell::new(None) };
        static MARK_BACKGROUND_QUADS: Cell<u64> = const { Cell::new(0) };
        static LAST_MARK_BACKGROUND: Cell<Option<super::Bounds<Pixels>>> = const { Cell::new(None) };
    }
    pub(super) fn note_build() {
        HARD_LINE_RANGE_BUILDS.with(|counter| counter.set(counter.get() + 1));
    }
    pub(super) fn builds() -> u64 {
        HARD_LINE_RANGE_BUILDS.with(|counter| counter.get())
    }
    pub(crate) fn note_text_runs_build() {
        TEXT_RUNS_BUILDS.with(|counter| counter.set(counter.get() + 1));
    }
    pub(crate) fn text_runs_builds() -> u64 {
        TEXT_RUNS_BUILDS.with(|counter| counter.get())
    }
    /// 最近一次排版里行内代码用的字号：标题里的缩放只能在排版那一趟看出来，
    /// 用例靠它钉住「调用点传的是本块正文字号，不是 1 倍」。
    pub(crate) fn note_inline_code_size(size: Pixels) {
        INLINE_CODE_SIZE.with(|slot| slot.set(Some(size)));
    }
    pub(crate) fn inline_code_size() -> Option<Pixels> {
        INLINE_CODE_SIZE.with(|slot| slot.get())
    }
    pub(super) fn note_mark_background_quad(bounds: super::Bounds<Pixels>) {
        MARK_BACKGROUND_QUADS.with(|counter| counter.set(counter.get() + 1));
        LAST_MARK_BACKGROUND.with(|slot| slot.set(Some(bounds)));
    }
    pub(crate) fn mark_background_quads() -> u64 {
        MARK_BACKGROUND_QUADS.with(|counter| counter.get())
    }
    pub(crate) fn last_mark_background() -> Option<super::Bounds<Pixels>> {
        LAST_MARK_BACKGROUND.with(|slot| slot.get())
    }
}

/// 光标处的括号匹配：光标前一个字符优先（贴着括号），其次光标处字符；
/// 返回 (开括号偏移, 闭括号偏移)。扫描限深且带步数上限（`MAX_BRACKET_SCAN`），
/// 防止超长行上每次按键全行扫描。
/// vim 块状光标取主题选区色，并向正文色靠拢，保证在明暗主题上都能看见；
/// 画在文字下方，字形保持原色。
pub(crate) fn vim_block_cursor_color(selection: Hsla, text: Hsla, opacity: f32) -> Hsla {
    let mut color = selection;
    color.l = (selection.l + (text.l - selection.l) * 0.35).clamp(0.0, 1.0);
    color.a *= opacity;
    color
}

pub(crate) fn matching_bracket_pair(text: &str, cursor: usize) -> Option<(usize, usize)> {
    const MAX_BRACKET_SCAN: usize = 8192;
    const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];

    let cursor = cursor.min(text.len());
    let before = text[..cursor].chars().next_back();
    let at = text[cursor..].chars().next();

    #[derive(PartialEq)]
    enum Dir {
        Forward,
        Backward,
    }

    // 方向判定：贴着开括号（光标在其右，或光标处就是开括号）向后匹配；
    // 贴着闭括号（光标在其后，或光标处就是闭括号）向前匹配。
    let (start, ch, dir) = match before {
        Some(c) if PAIRS.iter().any(|(open, _)| *open == c) => {
            (cursor - c.len_utf8(), c, Dir::Forward)
        }
        Some(c) if PAIRS.iter().any(|(_, close)| *close == c) => {
            (cursor - c.len_utf8(), c, Dir::Backward)
        }
        _ => match at {
            Some(c) if PAIRS.iter().any(|(open, _)| *open == c) => (cursor, c, Dir::Forward),
            Some(c) if PAIRS.iter().any(|(_, close)| *close == c) => (cursor, c, Dir::Backward),
            _ => return None,
        },
    };

    let (open, close) = if dir == Dir::Forward {
        *PAIRS.iter().find(|(open, _)| *open == ch)?
    } else {
        let (open, close) = *PAIRS.iter().find(|(_, close)| *close == ch)?;
        (open, close)
    };

    match dir {
        Dir::Forward => {
            let mut depth = 0usize;
            let mut scanned = 0usize;
            for (offset, c) in text[start..].char_indices() {
                if scanned > MAX_BRACKET_SCAN {
                    return None;
                }
                scanned += c.len_utf8();
                if c == open {
                    depth += 1;
                } else if c == close {
                    depth -= 1;
                    if depth == 0 {
                        return Some((start, start + offset));
                    }
                }
            }
            None
        }
        Dir::Backward => {
            // start 是闭括号；向前找配对开括号。
            let head = &text[..=start];
            let mut depth = 0usize;
            let mut scanned = 0usize;
            for (offset, c) in head.char_indices().rev() {
                if scanned > MAX_BRACKET_SCAN {
                    return None;
                }
                scanned += c.len_utf8();
                if c == close {
                    depth += 1;
                } else if c == open {
                    depth -= 1;
                    if depth == 0 {
                        return Some((offset, start));
                    }
                }
            }
            None
        }
    }
}

/// 把整块文本的 `TextRun` 切出 `[range]` 字节段（按行 shape 用）：run 的 len
/// 以字节计且必须覆盖传入文本全长，否则 shape_text 会丢弃没有 run 覆盖的尾部。
pub(super) fn slice_runs_for_range(runs: &[TextRun], range: Range<usize>) -> Vec<TextRun> {
    let mut sliced = Vec::new();
    let mut cursor = 0usize;
    for run in runs {
        let run_start = cursor;
        let run_end = run_start + run.len;
        cursor = run_end;
        if run_end <= range.start {
            continue;
        }
        if run_start >= range.end {
            break;
        }
        let lo = run_start.max(range.start);
        let hi = run_end.min(range.end);
        if hi > lo {
            let mut clipped = run.clone();
            clipped.len = hi - lo;
            sliced.push(clipped);
        }
    }
    sliced
}

/// Map a flat visible-text offset to `(line_index, offset_within_line)`.
///
/// 行表的 end 严格递增（相邻行 `end_i < start_{i+1}`），「第一个 end >= offset
/// 的行」用二分找；换行边界上的偏移归上一行行尾——与旧线性扫逐偏移等价
/// （守卫见 element/tests 的对拍用例），长块里每次查找从 O(行数) 降为
/// O(log 行数)。
pub(super) fn line_index_for_offset(ranges: &[Range<usize>], offset: usize) -> (usize, usize) {
    let clamped = offset.min(ranges.last().map(|r| r.end).unwrap_or(0));
    let index = ranges.partition_point(|range| range.end < clamped);
    match ranges.get(index) {
        Some(range) => (index, clamped.saturating_sub(range.start)),
        // clamped 已被夹到最后一条行的 end，只有空表才走得到这里。
        None => (0, 0),
    }
}

pub(crate) fn aligned_line_left(
    line: &WrappedLine,
    bounds: Bounds<Pixels>,
    align: TextAlign,
) -> Pixels {
    let slack = (bounds.size.width - line.width()).max(px(0.0));
    match align {
        TextAlign::Left => bounds.left(),
        TextAlign::Center => bounds.left() + slack / 2.0,
        TextAlign::Right => bounds.left() + slack,
    }
}

pub(crate) fn wrapped_line_height(line: &WrappedLine, line_height: Pixels) -> Pixels {
    line.size(line_height).height
}

pub(super) fn wrapped_line_top(
    lines: &[std::sync::Arc<WrappedLine>],
    line_height: Pixels,
    line_idx: usize,
) -> Pixels {
    lines.iter().take(line_idx).fold(px(0.0), |height, line| {
        height + wrapped_line_height(line, line_height)
    })
}

pub(super) fn wrapped_line_for_y(
    lines: &[std::sync::Arc<WrappedLine>],
    line_height: Pixels,
    relative_y: Pixels,
) -> Option<(usize, Pixels)> {
    if lines.is_empty() {
        return None;
    }

    let mut top = px(0.0);
    for (line_idx, line) in lines.iter().enumerate() {
        let height = wrapped_line_height(line, line_height);
        if relative_y < top + height || line_idx + 1 == lines.len() {
            return Some((line_idx, (relative_y - top).max(px(0.0))));
        }
        top += height;
    }

    Some((lines.len() - 1, px(0.0)))
}

fn wrap_boundary_offset(line: &WrappedLine, wrap_idx: usize) -> Option<usize> {
    let boundary = line.wrap_boundaries().get(wrap_idx)?;
    let run = line.unwrapped_layout.runs.get(boundary.run_ix)?;
    let glyph = run.glyphs.get(boundary.glyph_ix)?;
    Some(glyph.index)
}

fn wrapped_row_offsets(line: &WrappedLine) -> Vec<usize> {
    let mut offsets = Vec::with_capacity(line.wrap_boundaries().len() + 2);
    offsets.push(0);
    for wrap_idx in 0..line.wrap_boundaries().len() {
        if let Some(offset) = wrap_boundary_offset(line, wrap_idx) {
            offsets.push(offset.min(line.len()));
        }
    }
    offsets.push(line.len());
    offsets.dedup();
    offsets
}

/// 软换行后某个行内偏移所属视觉行的区间（行内坐标）。折行边界归下一行，
/// 与 `position_for_offset` 的 `prefer_next_wrap_start` 同一口径；行尾落在
/// 最后一段的右端点上时归最后一段。
pub(crate) fn wrapped_row_range_for_offset(
    line: &WrappedLine,
    offset: usize,
) -> Option<(usize, usize)> {
    if line.wrap_boundaries().is_empty() {
        return None;
    }
    let offsets = wrapped_row_offsets(line);
    let offset = offset.min(line.len());
    for pair in offsets.windows(2) {
        if offset >= pair[0] && offset < pair[1] {
            return Some((pair[0], pair[1]));
        }
    }
    offsets.windows(2).last().map(|pair| (pair[0], pair[1]))
}

fn wrapped_row_origin_x(
    line: &WrappedLine,
    bounds: Bounds<Pixels>,
    align: TextAlign,
    row_start: usize,
    row_end: usize,
) -> Pixels {
    let row_width =
        line.unwrapped_layout.x_for_index(row_end) - line.unwrapped_layout.x_for_index(row_start);
    let align_width = line.width();
    let slack = (align_width - row_width).max(px(0.0));
    let line_left = aligned_line_left(line, bounds, align);
    match align {
        TextAlign::Left => line_left,
        TextAlign::Center => line_left + slack / 2.0,
        TextAlign::Right => line_left + slack,
    }
}

pub(crate) fn aligned_row_left(
    line: &WrappedLine,
    bounds: Bounds<Pixels>,
    align: TextAlign,
    line_height: Pixels,
    relative_y: Pixels,
) -> Pixels {
    // 每个软换行都有独立的居中留白，光标与命中必须与逐行绘制取同一个起点。
    if align == TextAlign::Left || line.wrap_boundaries().is_empty() {
        return aligned_line_left(line, bounds, align);
    }
    let offsets = wrapped_row_offsets(line);
    let row_index = ((relative_y.max(px(0.0)) / line_height.max(px(1.0))) as usize)
        .min(offsets.len().saturating_sub(2));
    match offsets.get(row_index).zip(offsets.get(row_index + 1)) {
        Some((&start, &end)) => wrapped_row_origin_x(line, bounds, align, start, end),
        None => aligned_line_left(line, bounds, align),
    }
}

pub(super) fn position_for_offset(
    line: &WrappedLine,
    offset: usize,
    line_height: Pixels,
    prefer_next_wrap_start: bool,
) -> Option<Point<Pixels>> {
    let offsets = wrapped_row_offsets(line);
    for row_idx in 0..offsets.len().saturating_sub(1) {
        let row_start = offsets[row_idx];
        let row_end = offsets[row_idx + 1];
        let is_start_of_wrapped_row = prefer_next_wrap_start && row_idx > 0 && offset == row_start;
        if is_start_of_wrapped_row || (offset >= row_start && offset < row_end) {
            let row_start_x = line.unwrapped_layout.x_for_index(row_start);
            let x = line.unwrapped_layout.x_for_index(offset) - row_start_x;
            return Some(point(x, line_height * row_idx as f32));
        }
    }

    line.position_for_index(offset, line_height)
}

pub(super) fn cursor_bounds_for_offset(
    lines: &[std::sync::Arc<WrappedLine>],
    bounds: Bounds<Pixels>,
    line_height: Pixels,
    hard_ranges: &[Range<usize>],
    offset: usize,
    align: TextAlign,
    cursor_width: Pixels,
) -> Option<Bounds<Pixels>> {
    let (line_idx, offset_in_line) = line_index_for_offset(hard_ranges, offset);
    let layout = lines.get(line_idx)?;
    let cursor_pos = position_for_offset(layout, offset_in_line, line_height, true)?;
    let origin_x = aligned_row_left(layout, bounds, align, line_height, cursor_pos.y);
    let y_offset = bounds.top() + wrapped_line_top(lines, line_height, line_idx);
    Some(Bounds::new(
        point(origin_x + cursor_pos.x, y_offset + cursor_pos.y),
        size(cursor_width, line_height),
    ))
}

pub(super) fn range_bounds(
    lines: &[std::sync::Arc<WrappedLine>],
    bounds: Bounds<Pixels>,
    line_height: Pixels,
    hard_ranges: &[Range<usize>],
    range: Range<usize>,
    align: TextAlign,
) -> Option<Bounds<Pixels>> {
    let segments = range_segment_bounds(
        lines,
        bounds,
        line_height,
        &hard_ranges,
        range.clone(),
        align,
    );
    if segments.is_empty() {
        return cursor_bounds_for_offset(
            lines,
            bounds,
            line_height,
            &hard_ranges,
            range.start,
            align,
            px(1.0),
        );
    }

    let mut union = segments[0];
    for segment in segments.iter().skip(1) {
        union = Bounds::from_corners(
            point(
                union.left().min(segment.left()),
                union.top().min(segment.top()),
            ),
            point(
                union.right().max(segment.right()),
                union.bottom().max(segment.bottom()),
            ),
        );
    }
    Some(union)
}

fn range_segment_bounds_for_hard_line(
    lines: &[std::sync::Arc<WrappedLine>],
    bounds: Bounds<Pixels>,
    line_height: Pixels,
    line_idx: usize,
    start_offset: usize,
    end_offset: usize,
    align: TextAlign,
) -> Vec<Bounds<Pixels>> {
    let Some(line) = lines.get(line_idx) else {
        return Vec::new();
    };
    let line_top = bounds.top() + wrapped_line_top(lines, line_height, line_idx);
    let offsets = wrapped_row_offsets(line);
    let mut segments = Vec::new();

    for row_idx in 0..offsets.len().saturating_sub(1) {
        let row_start = offsets[row_idx];
        let row_end = offsets[row_idx + 1];
        let seg_start = start_offset.max(row_start).min(row_end);
        let seg_end = end_offset.min(row_end).max(row_start);
        if seg_start >= seg_end {
            continue;
        }

        let row_start_x = line.unwrapped_layout.x_for_index(row_start);
        let start_x = line.unwrapped_layout.x_for_index(seg_start) - row_start_x;
        let end_x = line.unwrapped_layout.x_for_index(seg_end) - row_start_x;
        let origin_x = wrapped_row_origin_x(line, bounds, align, row_start, row_end);
        let y = line_top + line_height * row_idx as f32;
        segments.push(Bounds::from_corners(
            point(origin_x + start_x, y),
            point(origin_x + end_x, y + line_height),
        ));
    }

    segments
}

/// `hard_ranges` 由调用方造好（`hard_line_ranges(display_text)`）：一次派发
/// （命中测试、一帧 prepaint 的选区/行内代码/搜索高亮）只造一张表，多个
/// span 共用，不再每个 span 重建整块行表。
pub(super) fn range_segment_bounds(
    lines: &[std::sync::Arc<WrappedLine>],
    bounds: Bounds<Pixels>,
    line_height: Pixels,
    hard_ranges: &[Range<usize>],
    range: Range<usize>,
    align: TextAlign,
) -> Vec<Bounds<Pixels>> {
    if range.start >= range.end || lines.is_empty() {
        return Vec::new();
    }

    let (start_line, start_offset) = line_index_for_offset(hard_ranges, range.start);
    let (end_line, end_offset) = line_index_for_offset(hard_ranges, range.end);
    let mut segments = Vec::new();

    for line_idx in start_line..=end_line {
        let hard_range = &hard_ranges[line_idx];
        let line_start = if line_idx == start_line {
            start_offset
        } else {
            0
        };
        let line_end = if line_idx == end_line {
            end_offset
        } else {
            hard_range.len()
        };
        segments.extend(range_segment_bounds_for_hard_line(
            lines,
            bounds,
            line_height,
            line_idx,
            line_start,
            line_end,
            align,
        ));
    }

    segments
}

fn point_inside_bounds(bounds: Bounds<Pixels>, position: Point<Pixels>) -> bool {
    position.x >= bounds.left()
        && position.x < bounds.right()
        && position.y >= bounds.top()
        && position.y < bounds.bottom()
}

pub(crate) fn link_at_position<'a>(
    input: &'a Block,
    lines: &[std::sync::Arc<WrappedLine>],
    bounds: Bounds<Pixels>,
    line_height: Pixels,
    position: Point<Pixels>,
) -> Option<&'a InlineLinkHit> {
    if input.is_source_raw_mode()
        || input.display_text().is_empty()
        || lines.is_empty()
        || position.y < bounds.top()
        || position.y >= bounds.bottom()
    {
        return None;
    }

    let align = input.text_align();
    // 行表按文本代数共享（悬停期间每帧的派发不再各建一张）。
    let hard_ranges = input.shared_hard_line_ranges();

    for span in input.inline_spans() {
        let Some(link) = span.link.as_ref() else {
            continue;
        };
        if span.range.is_empty() {
            continue;
        }

        for link_bounds in range_segment_bounds(
            lines,
            bounds,
            line_height,
            &hard_ranges,
            span.range.clone(),
            align,
        ) {
            if point_inside_bounds(link_bounds, position) {
                return Some(link);
            }
        }
    }

    None
}

pub(crate) fn footnote_at_position<'a>(
    input: &'a Block,
    lines: &[std::sync::Arc<WrappedLine>],
    bounds: Bounds<Pixels>,
    line_height: Pixels,
    position: Point<Pixels>,
) -> Option<&'a InlineFootnoteHit> {
    if input.is_source_raw_mode()
        || input.display_text().is_empty()
        || lines.is_empty()
        || position.y < bounds.top()
        || position.y >= bounds.bottom()
    {
        return None;
    }

    let align = input.text_align();
    let hard_ranges = input.shared_hard_line_ranges();

    for span in input.inline_spans() {
        let Some(footnote) = span.footnote.as_ref() else {
            continue;
        };
        if span.range.is_empty() {
            continue;
        }

        for footnote_bounds in range_segment_bounds(
            lines,
            bounds,
            line_height,
            &hard_ranges,
            span.range.clone(),
            align,
        ) {
            if point_inside_bounds(footnote_bounds, position) {
                return Some(footnote);
            }
        }
    }

    None
}

/// Custom low-level [`Element`] that renders a block's inline-formatted
/// text with selection highlights and a blinking cursor.
///
/// Supports multi-line text (used by code blocks) via hard `\n` breaks.
/// Each `\n` produces a separate `WrappedLine` from the text shaper.
pub(crate) use code_input::*;

mod accessible_text;
mod code_input;
mod text_element;

#[cfg(test)]
mod tests;
