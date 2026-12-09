use super::*;

impl BlockTextElement {
    pub fn new(input: Entity<Block>, is_placeholder: bool) -> Self {
        Self {
            input,
            plain_display: false,
            is_placeholder,
            placeholder_text: None,
            placeholder_color: None,
        }
    }

    pub fn plain_display(input: Entity<Block>) -> Self {
        Self { plain_display: true, ..Self::new(input, false) }
    }

    pub fn with_placeholder(
        input: Entity<Block>,
        is_placeholder: bool,
        placeholder_text: SharedString,
        placeholder_color: Option<Hsla>,
    ) -> Self {
        Self {
            input,
            plain_display: false,
            is_placeholder,
            placeholder_text: Some(placeholder_text),
            placeholder_color,
        }
    }
}

/// Prepared text layout and paint geometry for one `BlockTextElement` frame.
pub struct PrepaintState {
    accessible: Option<super::accessible_text::AccessibleText>,
    lines: std::sync::Arc<Vec<std::sync::Arc<WrappedLine>>>,
    source_line_numbers: std::sync::Arc<Vec<ShapedLine>>,
    source_line_number_gutter_width: Pixels,
    /// (源行下标, 是否展开)：paint 时按行顶画指示符。
    long_line_markers: Vec<(usize, bool)>,
    cursor: Option<PaintQuad>,
    /// vim 块状光标：画在文字下方，字形保持原色。
    vim_block_cursor: bool,
    /// 当前行高亮（光标所在视觉行全宽，最底层）。
    current_line: Vec<PaintQuad>,
    /// 括号匹配高亮（成对两个字符的小底色）。
    bracket_highlights: Vec<PaintQuad>,
    selection: Vec<PaintQuad>,
    code_backgrounds: Vec<PaintQuad>,
    /// 标记文本 `==x==` 的底色（画在文案下方，不加内边距）。
    mark_backgrounds: Vec<PaintQuad>,
    search_highlights: Vec<PaintQuad>,
    line_height: Pixels,
    hitbox: Hitbox,
}

impl IntoElement for BlockTextElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for BlockTextElement {
    type RequestLayoutState = Rc<RefCell<Option<std::sync::Arc<Vec<std::sync::Arc<WrappedLine>>>>>>;
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        Some(("body-text", self.input.entity_id()).into())
    }

    fn a11y_role(&self) -> Option<gpui::accesskit::Role> {
        Some(gpui::accesskit::Role::MultilineTextInput)
    }

    fn a11y_synthetic_children(&mut self, prepaint: &mut PrepaintState, builder: &mut gpui::A11ySubtreeBuilder) {
        if let Some(accessible) = &mut prepaint.accessible { accessible.build(builder); }
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let theme = cx.global::<ThemeManager>().current_arc();
        let input = self.input.read(cx);
        let shared_text = input.shared_display_text();
        let is_placeholder = self.is_placeholder;
        let show_inline_code_backgrounds = !self.plain_display && !input.is_source_raw_mode();
        let show_source_line_numbers = input.show_source_line_numbers();
        let source_line_count = source_line_count(shared_text.as_ref());
        let plain_display = self.plain_display;
        let wrap_prose = !plain_display && !is_placeholder
            && !input.is_source_raw_mode()
            && (input.kind() == BlockKind::Paragraph || input.kind().is_list_item());
        let code_ranges: Vec<_> = if plain_display {
            Vec::new()
        } else {
            input.inline_spans().iter().filter(|span| span.style.code)
                .map(|span| span.range.clone()).collect()
        };
        // 输入法预编辑区（拼音）是临时文本，渲染间距要能认出它的边界。
        let marked_range = input.marked_range.clone();
        let space_prose =
            !plain_display && !is_placeholder && !input.is_source_raw_mode() && !input.kind().is_code_block();
        let style = window.text_style();

        let (display_text, text_color): (SharedString, Hsla) = if is_placeholder {
            (
                self.placeholder_text
                    .clone()
                    .unwrap_or_else(|| theme.placeholders.empty_editing.clone().into()),
                self.placeholder_color
                    .unwrap_or(theme.colors.text_placeholder),
            )
        } else {
            (shared_text, style.color)
        };

        let run = TextRun {
            run: gpui::TextRun {
                len: display_text.len(),
                font: style.font(),
                color: text_color,
                background_color: None,
                underline: None,
                strikethrough: None,
            },
            font_size: None,
        };

        let font_size = style.font_size.to_pixels(window.rem_size());
        let letter_spacing = font_size * theme.typography.text_letter_spacing;
        let code_gap = px(theme.dimensions.code_bg_pad_x) + font_size * 0.125;
        // `line_height` 里那份代码字号脱离 runs 直接算：run 构建已挪进
        // shape 备忘未命中的那一趟（闭包内），命中的帧不能为它白建一遍 runs。
        // 与 runs 上实际盖的值同源——build_text_runs 只给非空行内代码 span 盖
        // `Some(代码字号)`，代码块管线与占位符都不盖。
        let font_prefs = crate::config::EditorSettings::scaled_fonts(cx);
        // 行内代码字号按「本块正文 / 段落字号」缩放：标题里正文被放大了，代码不跟着走
        // 就会在 H1/H2 里变成一小撮（报修）。行高与 runs 上的字号取同一个值。
        // 只有真带行内代码的块才付这份保底：代码字号设置大于正文字号时，
        // 拿 code_size × 1.35 当所有块的行高会把整篇正文一起抬高。
        let code_size = px(crate::components::block::render::inline_code_font_size(
            font_prefs.code_size as f32,
            f32::from(font_size),
            crate::config::EditorSettings::scaled_font_sizes(cx).0,
        ));
        #[cfg(test)]
        probe::note_inline_code_size(code_size);
        let line_height = if code_ranges.is_empty() {
            window.line_height()
        } else {
            window.line_height().max(code_size * 1.35)
        };
        let source_line_start = input.source_line_start();
        // 栏宽按全文档基准算（整篇总行数），分块上下才右对齐；基准没挂上时
        // 退回块内口径。
        let gutter_width_basis = match input.source_line_gutter_basis() {
            0 => source_line_start + source_line_count,
            basis => basis,
        };
        let source_line_number_gutter_width = show_source_line_numbers
            .then(|| source_line_number_gutter_width(gutter_width_basis, font_size))
            .unwrap_or(px(0.0));

        // P3：shape 备忘键。任何影响 shape 结果的输入都进键：文本代数、
        // 换行宽、基准字号、字体（偏好 + 主题排版）、主题（run 颜色烘焙）。
        use std::hash::{Hash, Hasher};
        let mut fingerprint_hasher = std::hash::DefaultHasher::new();
        font_prefs.markdown_family.hash(&mut fingerprint_hasher);
        font_prefs.markdown_size.hash(&mut fingerprint_hasher);
        font_prefs.code_family.hash(&mut fingerprint_hasher);
        font_prefs.code_size.hash(&mut fingerprint_hasher);
        let style_font = style.font();
        style_font.family.hash(&mut fingerprint_hasher);
        style_font.weight.hash(&mut fingerprint_hasher);
        style_font.style.hash(&mut fingerprint_hasher);
        let font_fingerprint = fingerprint_hasher.finish();
        // 主题指纹用代数不用指针：theme Arc 是局部变量，释放后地址会被同
        // 尺寸分配复用，指针键相等就会用旧主题烘焙的颜色画新主题的文本。
        let theme_fingerprint = cx.global::<ThemeManager>().current_theme_generation();
        let memo_key_base = ShapeMemoKey {
            generation: input.display_generation(),
            render_generation: input.render_generation(),
            marked_range: input
                .marked_range
                .as_ref()
                .map(|range| (range.start, range.end)),
            highlight_generation: input.highlight_generation(),
            wrap_width: None,
            plain_display,
            wrap_prose,
            space_prose,
            font_size: f32::from(font_size).to_bits(),
            font_fingerprint,
            theme_fingerprint,
            long_line_wrap_generation: input.long_line_wrap_generation(),
        };
        let cached_memo = input.shape_memo_entry();
        let input_entity = self.input.clone();
        // runs 惰性构建要带进闭包的小份输入（theme Arc 与 display_text 已捕获）。
        let base_run = run;
        let underline_thickness = px(theme.dimensions.underline_thickness);
        let show_code_backgrounds = show_inline_code_backgrounds;
        let is_placeholder_block = is_placeholder;
        // 长行折叠计划（带行号的源码块才有）：决定布局宽度语义与按行 shape。
        let long_line_plan = if !is_placeholder && input.long_line_folding_enabled() {
            Some(input_entity.update(cx, |block, _block_cx| block.long_line_plan()))
        } else {
            None
        };

        let shared_lines: Rc<RefCell<Option<std::sync::Arc<Vec<std::sync::Arc<WrappedLine>>>>>> =
            Rc::new(RefCell::new(None));
        let shared_lines_clone = shared_lines.clone();

        let mut layout_style = Style::default();
        if long_line_plan.is_some() {
            // 长行不换行：块宽保持容器宽，超出部分由外层 overflow_hidden
            // 裁切显示（定版：不允许横向滚动）。
            layout_style.min_size.width = relative(1.).into();
        } else {
            layout_style.size.width = relative(1.).into();
            layout_style.min_size.width = px(0.0).into();
            layout_style.max_size.width = relative(1.).into();
        }

        let layout_id = window.request_measured_layout(
            layout_style,
            move |known_dimensions, available_space, window, closure_cx| {
                let wrap_width = known_dimensions.width.or(match available_space.width {
                    AvailableSpace::Definite(x) => Some(x),
                    AvailableSpace::MinContent => Some(px(1.0)),
                    AvailableSpace::MaxContent => Some(window.viewport_size().width.max(px(1.0))),
                });
                let text_wrap_width =
                    wrap_width.map(|width| (width - source_line_number_gutter_width).max(px(1.0)));

                let mut key = memo_key_base;
                key.wrap_width = text_wrap_width.map(|width| f32::from(width).to_bits());
                // P3：min-content 测量（≈1px 宽）会让整块文本按每字符一行
                // 病态换行（53KB → 数万行）。最小宽度对布局无意义（块宽由
                // centered_width 固定），直接返回保守下界，跳过 shape。
                if text_wrap_width.is_some_and(|width| width <= px(2.0)) {
                    let estimate_lines = display_text.split('\n').count().max(1) as f32;
                    return Size::new(px(1.0), px(estimate_lines * f32::from(line_height)));
                }
                if let Some(memo) = cached_memo.as_ref()
                    && memo.key == key
                {
                    // P3：键命中，跳过 build_text_runs 产物与 shape_text。
                    let lines = memo.lines.clone();
                    let mut total_size: Size<Pixels> = Size::default();
                    for line in lines.iter() {
                        let ls = line.size(line_height);
                        total_size.height += ls.height;
                        total_size.width = total_size.width.max(ls.width);
                    }
                    total_size.width += source_line_number_gutter_width;
                    *shared_lines_clone.borrow_mut() = Some(lines);
                    return total_size;
                }
                // P3：runs 只在备忘未命中时构建——命中帧连 build_text_runs
                // 的产物都不该再付（此前它建在闭包外，每帧每挂载块白做一遍）。
                let runs: Vec<TextRun> = if is_placeholder_block || plain_display {
                    vec![base_run.clone()]
                } else {
                    let fonts = crate::config::EditorSettings::scaled_fonts(closure_cx);
                    input_entity.read_with(closure_cx, |block, _| {
                        // 代码块与带高亮语言的源码分块（markdown 源码）走高亮管线；
                        // 其余按 markdown 行内样式上色。
                        if block.kind().is_code_block() || block.code_highlight_result().is_some() {
                            build_code_text_runs(
                                block,
                                &display_text,
                                &base_run,
                                underline_thickness,
                                &theme.colors,
                                &fonts.code_family,
                            )
                        } else {
                            build_text_runs(
                                block,
                                &display_text,
                                &base_run,
                                underline_thickness,
                                theme.colors.text_link,
                                theme.colors.text_link,
                                show_code_backgrounds,
                                &fonts.code_family,
                                code_size,
                                theme.colors.mark_bg,
                            )
                        }
                    })
                };
                // 有超长行时按行 shape：折叠的超长行不换行（单行占一个
                // WrappedLine 条目，块高度不再爆炸，超出部分裁切显示），
                // 其余行照常按容器宽换行。没有超长行时保持整块一次 shape
                // 的原路径。
                let uniform_color = match runs.as_slice() {
                    [run] if run.run.underline.is_none() && run.run.strikethrough.is_none()
                        && run.run.background_color.is_none() => Some(run.run.color),
                    _ => None,
                };
                let uniform_style = match runs.as_slice() {
                    [run] if !space_prose && !wrap_prose && !is_placeholder_block
                        && marked_range.is_none() && run.font_size.is_none()
                        && long_line_plan.as_ref().is_none_or(|plan| plan.long_lines.is_empty())
                        && display_text.contains('\n') => {
                            let mut style = run.run.clone();
                            style.len = 0;
                            Some(style)
                        }
                    _ => None,
                };
                let reused = uniform_style.as_ref().and_then(|style| {
                    let memo = cached_memo.as_ref()?;
                    if memo.uniform_style.as_ref() != Some(style) || memo.key.wrap_width != key.wrap_width
                        || memo.key.font_size != key.font_size || memo.key.theme_fingerprint != key.theme_fingerprint {
                        return None;
                    }
                    reshape_uniform_lines(&display_text, style, &memo.lines, font_size, text_wrap_width, window)
                });
                let lines = if let Some(lines) = reused {
                    lines
                } else {
                    let mut lines: Vec<WrappedLine> = if let Some(plan) = long_line_plan
                        .as_ref()
                        .filter(|plan| !plan.long_lines.is_empty())
                    {
                        let expanded = input_entity.update(closure_cx, |block, _block_cx| {
                            block.expanded_long_lines.clone()
                        });
                        let mut all_lines = Vec::with_capacity(plan.ranges.len());
                        for (line_idx, range) in plan.ranges.iter().enumerate() {
                            let line_src = &display_text[range.clone()];
                            let collapsed_long =
                                plan.is_long(line_idx) && !expanded.contains(&line_idx);
                            let (shaped_text, line_runs, line_wrap_width) = if collapsed_long {
                                let char_count = line_src.chars().count();
                                let cut_end = if char_count > crate::components::LONG_LINE_DISPLAY_CHARS
                                {
                                    line_src
                                        .char_indices()
                                        .nth(crate::components::LONG_LINE_DISPLAY_CHARS)
                                        .map(|(offset, _)| offset)
                                        .unwrap_or(line_src.len())
                                } else {
                                    line_src.len()
                                };
                                let mut line_runs =
                                    slice_runs_for_range(&runs, range.start..range.start + cut_end);
                                let shaped_text = if cut_end < line_src.len() {
                                    let marker =
                                        format!(" ⋯⋯（本行共 {char_count} 字符，已截断；点行号展开）");
                                    // 截断提示沿用行尾样式，保证 marker 字节有 run 覆盖，
                                    // 否则 shape_text 会把没有 run 的尾部直接丢掉。
                                    if let Some(last) = line_runs.last() {
                                        let mut marker_run = last.clone();
                                        marker_run.len = marker.len();
                                        line_runs.push(marker_run);
                                    }
                                    format!("{}{marker}", &line_src[..cut_end])
                                } else {
                                    line_src.to_string()
                                };
                                (shaped_text, line_runs, None)
                            } else {
                                (
                                    line_src.to_string(),
                                    slice_runs_for_range(&runs, range.clone()),
                                    text_wrap_width,
                                )
                            };
                            // 空源行 shape 不出条目会破坏「layout 行 ↔ 源行」
                            // 一一对应，用单个空格兜底（宽度贡献可忽略，索引
                            // 映射走原始行范围表，不受影响）。
                            let shaped_text = if shaped_text.is_empty() {
                                " ".to_string()
                            } else {
                                shaped_text
                            };
                            match window.text_system().shape_text_with_font_sizes(
                                shaped_text.into(),
                                font_size,
                                &line_runs,
                                line_wrap_width,
                                None,
                            ) {
                                Ok(line) => {
                                    debug_assert!(
                                        line.len() <= 1,
                                        "按行 shape 每个源行应恰好产出一条 WrappedLine"
                                    );
                                    all_lines.extend(line);
                                }
                                Err(error) => {
                                    eprintln!(
                                        "按行排版失败（第 {line_idx} 行，{} 字节）：{error}",
                                        line_src.len()
                                    );
                                    let estimate_lines = plan.ranges.len().max(1) as f32;
                                    return Size::new(
                                        px(1.0),
                                        px(estimate_lines * f32::from(line_height)),
                                    );
                                }
                            }
                        }
                        all_lines
                    } else {
                        match window.text_system().shape_text_with_font_sizes(
                            display_text.clone(),
                            font_size,
                            &runs,
                            text_wrap_width,
                            None,
                        ) {
                            Ok(lines) => {
                                #[cfg(test)]
                                probe::SHAPED_LINES.set(probe::SHAPED_LINES.get() + lines.len());
                                lines.into_vec()
                            }
                            Err(error) => {
                                eprintln!(
                                    "整块排版失败（{} 字节，换行宽 {wrap_width:?}）：{error}",
                                    display_text.len()
                                );
                                let estimate_lines = display_text.split('\n').count().max(1) as f32;
                                return Size::new(
                                    px(1.0),
                                    px(estimate_lines * f32::from(line_height)),
                                );
                            }
                        }
                    };
                    if space_prose {
                        add_render_spacing(
                            &mut lines,
                            &code_ranges,
                            letter_spacing,
                            code_gap,
                            font_size,
                            marked_range.as_ref(),
                        );
                    }
                    for line in lines.iter_mut() {
                        if wrap_prose || space_prose {
                            if line
                                .wrap_width
                                .is_some_and(|width| line.unwrapped_layout.width > width)
                            {
                                use unicode_segmentation::UnicodeSegmentation;
                                let emergency_breaks: Vec<_> = line
                                    .text
                                    .grapheme_indices(true)
                                    .map(|(index, _)| index)
                                    .collect();
                                line.wrap_at_boundaries(
                                    &prose_line_breaks(&line.text),
                                    &emergency_breaks,
                                );
                            }
                        }
                    }
                    lines.into_iter().map(std::sync::Arc::new).collect()
                };
                let mut total_size: Size<Pixels> = Size::default();
                for line in lines.iter() {
                    let ls = line.size(line_height);
                    total_size.height += ls.height;
                    total_size.width = total_size.width.max(ls.width);
                }
                total_size.width += source_line_number_gutter_width;
                let lines = std::sync::Arc::new(lines);
                // 立即写入备忘：同一次布局内 taffy 可能多次 measure，
                // 迟写会让每次 measure 都重新 shape。
                input_entity.update(closure_cx, |block, _block_cx| {
                    block.set_shape_memo(ShapeMemoEntry {
                        key,
                        uniform_style,
                        uniform_color,
                        lines: lines.clone(),
                    });
                });
                *shared_lines_clone.borrow_mut() = Some(lines);
                total_size
            },
        );

        (layout_id, shared_lines)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let theme = cx.global::<ThemeManager>().current_arc();
        let input = self.input.read(cx);
        let editor_selection_display_range = input
            .editor_selection_display_range()
            .filter(|range| !range.is_empty());
        let selected_range = editor_selection_display_range
            .clone()
            .unwrap_or_else(|| input.selected_range.clone());
        let accessible = window.is_a11y_active().then(|| super::accessible_text::AccessibleText::new(input, selected_range.clone()));
        let cursor = input.cursor_offset();
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let code_size = crate::components::block::render::inline_code_font_size(
            crate::config::EditorSettings::scaled_font_sizes(cx).1,
            f32::from(font_size),
            crate::config::EditorSettings::scaled_font_sizes(cx).0,
        );
        // 与 request_layout 同一条判据：只有带行内代码的块才容纳代码字号。
        let has_inline_code = !self.plain_display && input.inline_spans().iter().any(|span| span.style.code);
        let line_height = if has_inline_code {
            window.line_height().max(px(code_size) * 1.35)
        } else {
            window.line_height()
        };
        let focused = input.focus_handle.is_focused(window);
        let show_inline_code_backgrounds = !self.plain_display && !input.is_source_raw_mode();
        let show_source_line_numbers = input.show_source_line_numbers();

        // 预绘制可以因布局复用再次进入，排版结果必须一直保留到本帧结束。
        let lines = request_layout.borrow().clone().unwrap_or_default();
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        // 与 request_layout 一致：栏宽按全文档基准（整篇总行数），分块对齐。
        let gutter_width_basis = match input.source_line_gutter_basis() {
            0 => lines.len().max(1) + input.source_line_start() - 1,
            basis => basis,
        };
        let source_line_number_gutter_width = show_source_line_numbers
            .then(|| source_line_number_gutter_width(gutter_width_basis, font_size))
            .unwrap_or(px(0.0));
        let text_bounds = source_text_bounds(bounds, source_line_number_gutter_width);
        let source_line_numbers = if show_source_line_numbers {
            let run_color = theme.colors.dialog_muted;
            let line_start = input.source_line_start();
            let line_count = lines.len().max(1);
            let style_font = style.font();
            let mut font_hasher = std::hash::DefaultHasher::new();
            {
                use std::hash::Hash as _;
                style_font.family.hash(&mut font_hasher);
                style_font.weight.hash(&mut font_hasher);
                style_font.style.hash(&mut font_hasher);
            }
            let font_fingerprint = {
                use std::hash::Hasher as _;
                font_hasher.finish()
            };
            let key = crate::components::block::runtime::SourceLineNumberCacheKey {
                line_start,
                line_count,
                font_size_bits: f32::from(font_size).to_bits(),
                font_fingerprint,
                theme_generation: cx.global::<ThemeManager>().current_theme_generation(),
            };
            let cached = input
                .source_line_number_cache
                .borrow()
                .as_ref()
                .filter(|(cached_key, _)| *cached_key == key)
                .map(|(_, numbers)| numbers.clone());
            match cached {
                Some(numbers) => numbers,
                None => {
                    #[cfg(test)]
                    input
                        .source_line_number_shapes
                        .set(input.source_line_number_shapes.get() + line_count as u64);
                    let numbers = std::sync::Arc::new(
                        (line_start..line_start + line_count)
                            .map(|line_number| {
                                let label = line_number.to_string();
                                window.text_system().shape_line_with_font_sizes(
                                    SharedString::from(label.clone()),
                                    font_size,
                                    &[TextRun {
                                        run: gpui::TextRun {
                                            len: label.len(),
                                            font: style.font(),
                                            color: run_color,
                                            background_color: None,
                                            underline: None,
                                            strikethrough: None,
                                        },
                                        font_size: None,
                                    }],
                                    None,
                                )
                            })
                            .collect::<Vec<_>>(),
                    );
                    *input.source_line_number_cache.borrow_mut() = Some((key, numbers.clone()));
                    numbers
                }
            }
        } else {
            std::sync::Arc::new(Vec::new())
        };

        let long_line_markers = input
            .long_line_plan
            .as_ref()
            .map(|(_, plan)| {
                plan.long_lines
                    .iter()
                    .map(|&line_idx| (line_idx, input.expanded_long_lines.contains(&line_idx)))
                    .collect()
            })
            .unwrap_or_default();

        let cursor_opacity = input.cursor_opacity();
        let cursor_color = {
            let mut c = theme.colors.cursor;
            c.a *= cursor_opacity;
            c
        };
        let cursor_width = theme.dimensions.cursor_width;
        let selection_color = theme.colors.selection;
        let text_align = input.text_align();
        // 光标高度比字形略高一点（约 1.2 字号），但不超出整行行高。
        let block_cursor_width = font_size * 0.5;
        let caret_height = (font_size * 1.2).min(line_height);
        let caret_top = (line_height - caret_height) / 2.0;

        let (current_line_quads, selection_quads, bracket_quads, cursor_quad) =
            if (focused || editor_selection_display_range.is_some()) && !lines.is_empty() {
                if self.is_placeholder {
                    // Placeholder: cursor after the placeholder text
                    let layout = &lines[0];
                    let origin_x = aligned_line_left(layout, text_bounds, text_align);
                    let cursor_pos = layout
                        .position_for_index(0, line_height)
                        .unwrap_or_default();
                    let block = input.vim_block_caret;
                    let color = if block {
                        super::vim_block_cursor_color(
                            theme.colors.selection,
                            theme.colors.text_default,
                            cursor_opacity,
                        )
                    } else {
                        cursor_color
                    };
                    let width = if block {
                        block_cursor_width
                    } else {
                        px(cursor_width)
                    };
                    (
                        Vec::new(),
                        Vec::new(),
                        Vec::new(),
                        Some(fill(
                            Bounds::new(
                                point(
                                    origin_x + cursor_pos.x,
                                    text_bounds.top() + cursor_pos.y + caret_top,
                                ),
                                size(width, caret_height),
                            ),
                            color,
                        )),
                    )
                } else if selected_range.is_empty() && !input.is_read_only() {
                    // No selection: current-line wash + bracket pair + cursor.
                    let text = input.display_text();
                    let shared_ranges = input.shared_hard_line_ranges();
                    let cursor_bounds = cursor_bounds_for_offset(
                        &lines,
                        text_bounds,
                        line_height,
                        shared_ranges.as_slice(),
                        cursor,
                        text_align,
                        px(cursor_width),
                    );
                    // 当前行高亮：光标所在视觉行全宽一条（无选区时才有意义）。
                    let current_line = cursor_bounds
                        .map(|bounds| {
                            fill(
                                Bounds::new(
                                    point(text_bounds.left(), bounds.origin.y),
                                    size(text_bounds.size.width, bounds.size.height),
                                ),
                                theme.colors.current_line_bg,
                            )
                        })
                        .into_iter()
                        .collect();
                    let bracket_highlights = matching_bracket_pair(&text, cursor)
                        .map(|(open_offset, close_offset)| {
                            [open_offset, close_offset]
                                .into_iter()
                                .filter_map(|offset| {
                                    cursor_bounds_for_offset(
                                        &lines,
                                        text_bounds,
                                        line_height,
                                        shared_ranges.as_slice(),
                                        offset,
                                        text_align,
                                        px(cursor_width.max(1.0)),
                                    )
                                })
                                .map(|bounds| fill(bounds, theme.colors.matching_bracket_bg))
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    (
                        current_line,
                        Vec::new(),
                        bracket_highlights,
                        cursor_bounds.map(|bounds| {
                            // vim 普通/可视/替换模式：光标画成块（盖住整字素）。
                            let mut bounds = bounds;
                            if input.vim_block_caret {
                                let mut expanded = false;
                                let next = input.next_boundary(cursor);
                                if next > cursor {
                                    if let Some(next_bounds) = cursor_bounds_for_offset(
                                        &lines,
                                        text_bounds,
                                        line_height,
                                        shared_ranges.as_slice(),
                                        next,
                                        text_align,
                                        px(1.0),
                                    ) {
                                        if next_bounds.origin.y == bounds.origin.y
                                            && next_bounds.left() > bounds.left()
                                        {
                                            bounds.size.width = next_bounds.left() - bounds.left();
                                            expanded = true;
                                        }
                                    }
                                }
                                if !expanded {
                                    bounds.size.width = block_cursor_width;
                                }
                            }
                            bounds.origin.y += caret_top;
                            bounds.size.height = caret_height;
                            let color = if input.vim_block_caret {
                                super::vim_block_cursor_color(
                                    theme.colors.selection,
                                    theme.colors.text_default,
                                    cursor_opacity,
                                )
                            } else {
                                cursor_color
                            };
                            fill(bounds, color)
                        }),
                    )
                } else {
                    let shared_ranges = input.shared_hard_line_ranges();
                    let quads = range_segment_bounds(
                        &lines,
                        text_bounds,
                        line_height,
                        shared_ranges.as_slice(),
                        selected_range,
                        text_align,
                    )
                    .into_iter()
                    .map(|bounds| fill(bounds, selection_color))
                    .collect();
                    (Vec::new(), quads, Vec::new(), None)
                }
            } else {
                (Vec::new(), Vec::new(), Vec::new(), None)
            };

        // Compute code-span background quads with rounded corners and padding.
        let mut code_quads = Vec::new();
        if show_inline_code_backgrounds && !self.is_placeholder {
            let shared_ranges = input.shared_hard_line_ranges();
            let code_color = theme.colors.code_bg;
            let pad_x = px(theme.dimensions.code_bg_pad_x);
            let pad_y = px(theme.dimensions.code_bg_pad_y);
            let radius = px(theme.dimensions.code_bg_radius);
            for span in input.inline_spans() {
                if !span.style.code || span.range.is_empty() {
                    continue;
                }
                for segment in range_segment_bounds(
                    &lines,
                    text_bounds,
                    line_height,
                    shared_ranges.as_slice(),
                    span.range.clone(),
                    text_align,
                ) {
                    // 「这一格片段落在哪条排版行 / 哪条 run 带字体尺寸」都由运行期
                    // 模式决定，切模式的那一帧可能对不上：对不上就这一格不画底色。
                    let Some((line_idx, _)) =
                        wrapped_line_for_y(&lines, line_height, segment.top() - text_bounds.top())
                    else {
                        continue;
                    };
                    let layout = &lines[line_idx];
                    let row_idx = ((segment.top()
                        - text_bounds.top()
                        - wrapped_line_top(&lines, line_height, line_idx))
                        / line_height) as usize;
                    let row_end = wrap_boundary_offset(layout, row_idx).unwrap_or(layout.len());
                    let end = span
                        .range
                        .end
                        .saturating_sub(shared_ranges[line_idx].start)
                        .min(row_end);
                    let Some(code_run) = layout.runs().iter().find(|run| run.font_size.is_some())
                    else {
                        continue;
                    };
                    let Some(code_size) = code_run.font_size else {
                        continue;
                    };
                    let code_ascent = cx.text_system().ascent(code_run.font_id, code_size);
                    let code_descent =
                        px(f32::from(cx.text_system().descent(code_run.font_id, code_size)).abs());
                    let baseline =
                        (line_height - layout.ascent() - layout.descent()) / 2.0 + layout.ascent();
                    let mut quad_bounds = inline_code_background_bounds(
                        segment,
                        baseline,
                        code_ascent,
                        code_descent,
                        point(pad_x, pad_y),
                    );
                    quad_bounds.size.width -= layout.spacing_before(end);
                    code_quads.push({
                        let mut q = fill(quad_bounds, code_color);
                        q.corner_radii = Corners::all(radius);
                        q
                    });
                }
            }
        }

        // 标记文本 `==x==`：GPUI 的 paint_line 不消费 run 上的 background_color，
        // 与行内代码一样必须自己算四边形；否则正文里根本铺不出底色。
        let mut mark_quads = Vec::new();
        if !self.plain_display && !input.is_source_raw_mode() && !self.is_placeholder {
            let shared_ranges = input.shared_hard_line_ranges();
            let mark_color = theme.colors.mark_bg;
            for span in input.inline_spans() {
                if !span.style.has_highlight_background() || span.range.is_empty() {
                    continue;
                }
                for segment in range_segment_bounds(
                    &lines,
                    text_bounds,
                    line_height,
                    shared_ranges.as_slice(),
                    span.range.clone(),
                    text_align,
                ) {
                    mark_quads.push(fill(segment, mark_color));
                }
            }
        }

        // In-document search matches (roadmap B2): translucent quads under
        // the text, computed like selection segments. 活动命中用更深的
        // search_active_highlight_bg，循环跳转时能看出当前在哪一个。
        let mut search_highlights = Vec::new();
        {
            let highlight_color = theme.colors.search_highlight_bg;
            let active_color = theme.colors.search_active_highlight_bg;
            let active_range = input.search_active_range.clone();
            let shared_ranges = input.shared_hard_line_ranges();
            for range in &input.search_highlight_ranges {
                let is_active = active_range.as_ref().is_some_and(|active| active == range);
                let color = if is_active {
                    active_color
                } else {
                    highlight_color
                };
                for segment in range_segment_bounds(
                    &lines,
                    text_bounds,
                    line_height,
                    shared_ranges.as_slice(),
                    range.clone(),
                    text_align,
                ) {
                    let mut quad = fill(segment, color);
                    quad.corner_radii = Corners::all(px(2.0));
                    search_highlights.push(quad);
                }
            }
        }

        let vim_block_cursor = input.vim_block_caret;
        if !self.is_placeholder && !input.is_source_raw_mode() {
            // 和点击使用同一份排版几何。透明命中区挂 GPUI 的延时提示，
            // 不替换正文元素，也不接管选择或链接点击。
            use crate::components::block::render::{InlineHoverTarget, inline_reference_tooltip};
            let mask = window.content_mask();
            let mut references = input.inline_spans().iter().filter_map(|span| {
                InlineHoverTarget::for_span(span).map(|target| (span.range.clone(), target))
            }).peekable();
            let hard_ranges = references.peek().map(|_| input.shared_hard_line_ranges());
            let references: Vec<_> = references.collect();
            for (range, target) in references {
                let Some(hard_ranges) = &hard_ranges else { break; };
                for (line, segment) in range_segment_bounds(
                    &lines, text_bounds, line_height, hard_ranges, range.clone(), text_align,
                ).into_iter().enumerate() {
                    let segment = segment.intersect(&mask.bounds);
                    if segment.is_empty() {
                        continue;
                    }
                    let block = self.input.clone();
                    let target = target.clone();
                    let id = SharedString::from(format!("inline-reference-{}-{line}", range.start));
                    let mut trigger = div().id(id)
                        .w(segment.size.width)
                        .h(segment.size.height)
                        .tooltip(move |_, cx| inline_reference_tooltip(&block, &target, cx))
                        .into_any_element();
                    trigger.layout_as_root(
                        size(AvailableSpace::Definite(segment.size.width), AvailableSpace::Definite(segment.size.height)),
                        window, cx,
                    );
                    window.defer_draw(trigger, segment.origin, 0, Some(mask));
                }
            }
        }

        PrepaintState {
            accessible,
            lines,
            source_line_numbers,
            source_line_number_gutter_width,
            long_line_markers,
            cursor: cursor_quad,
            vim_block_cursor,
            current_line: current_line_quads,
            bracket_highlights: bracket_quads,
            selection: selection_quads,
            code_backgrounds: code_quads,
            mark_backgrounds: mark_quads,
            search_highlights,
            line_height,
            hitbox,
        }
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(accessible) = &prepaint.accessible { accessible.register(&self.input, id, bounds, window, cx); }
        let (focus_handle, hovering_link) = {
            let input = self.input.read(cx);
            let text_bounds = source_text_bounds(bounds, prepaint.source_line_number_gutter_width);
            let hovering_link = !self.is_placeholder
                && !input.is_source_raw_mode()
                && prepaint.hitbox.is_hovered(window)
                && link_at_position(
                    input,
                    &prepaint.lines,
                    text_bounds,
                    prepaint.line_height,
                    window.mouse_position(),
                )
                .is_some();
            (input.focus_handle.clone(), hovering_link)
        };

        if hovering_link {
            // 悬停在链接上就显示小手，提示可点击；Cmd/Ctrl+点击仍由
            // `on_mouse_up` 负责跟随链接。
            window.set_cursor_style(CursorStyle::PointingHand, &prepaint.hitbox);
        }

        if focus_handle.is_focused(window) {
            let text_bounds = source_text_bounds(bounds, prepaint.source_line_number_gutter_width);
            window.handle_input(
                &focus_handle,
                ElementInputHandler::new(text_bounds, self.input.clone()),
                cx,
            );
        }

        // Paint code backgrounds behind text.
        for code_bg in prepaint.code_backgrounds.drain(..) {
            window.paint_quad(code_bg);
        }

        // Search matches sit above code backgrounds and below the selection.
        for highlight in prepaint.search_highlights.drain(..) {
            window.paint_quad(highlight);
        }

        // 当前行高亮垫底，选区叠上，括号匹配再上（都在文本之下）。
        for line_wash in prepaint.current_line.drain(..) {
            window.paint_quad(line_wash);
        }

        // 标记文本的荧光底色压在行高亮之上、选区之下，才不会被绿/灰色行带盖住。
        for mark_background in prepaint.mark_backgrounds.drain(..) {
            #[cfg(test)]
            probe::note_mark_background_quad(mark_background.bounds);
            window.paint_quad(mark_background);
        }

        for selection in prepaint.selection.drain(..) {
            window.paint_quad(selection);
        }

        for bracket in prepaint.bracket_highlights.drain(..) {
            window.paint_quad(bracket);
        }

        if focus_handle.is_focused(window)
            && !self.input.read(cx).is_read_only()
            && prepaint.vim_block_cursor
            && let Some(cursor) = prepaint.cursor.take()
        {
            window.paint_quad(cursor);
        }

        let line_height = prepaint.line_height;
        let lines = std::mem::take(&mut prepaint.lines);
        let text_align = self.input.read(cx).text_align();
        let text_bounds = source_text_bounds(bounds, prepaint.source_line_number_gutter_width);
        let line_number_tops = if prepaint.source_line_numbers.is_empty() && prepaint.long_line_markers.is_empty() {
            Vec::new()
        } else {
            source_line_number_tops(&lines, line_height)
        };
        let clip = window.content_mask().bounds;
        let uniform_color = self.input.read(cx).shape_memo.as_ref()
            .filter(|memo| std::sync::Arc::ptr_eq(&memo.lines, &lines))
            .and_then(|memo| memo.uniform_color);
        let font_size = window.text_style().font_size.to_pixels(window.rem_size());
        let (number_right, marker_left) = source_gutter_columns(text_bounds.left(), font_size);
        let line_numbers = prepaint.source_line_numbers.clone();
        for (line_number, y_offset) in line_numbers.iter().zip(line_number_tops.iter()) {
            let top = bounds.top() + *y_offset;
            if top > clip.bottom() + line_height { break; }
            if top + line_height < clip.top() - line_height { continue; }
            let line_number_width = line_number.x_for_index(line_number.len());
            line_number
                .paint(
                    point(
                        number_right - line_number_width,
                        bounds.origin.y + *y_offset,
                    ),
                    line_height,
                    gpui::TextAlign::Left,
                    None,
                    window,
                    cx,
                )
                .ok();
        }

        if !prepaint.long_line_markers.is_empty() {
            let marker_color = cx
                .global::<ThemeManager>()
                .current_arc()
                .colors
                .text_placeholder;
            for (line_idx, expanded) in &prepaint.long_line_markers {
                let Some(y_top) = line_number_tops.get(*line_idx) else {
                    continue;
                };
                let icon = if *expanded {
                    "icon/workspace/chevron-down.svg"
                } else {
                    "icon/workspace/chevron-right.svg"
                };
                let marker_bounds = Bounds::new(
                    point(
                        marker_left,
                        bounds.top() + *y_top + (line_height - font_size) / 2.0,
                    ),
                    size(font_size, font_size),
                );
                if let Err(error) = window.paint_svg(
                    marker_bounds,
                    icon.into(),
                    None,
                    TransformationMatrix::default(),
                    marker_color,
                    cx,
                ) {
                    eprintln!("绘制长行折叠箭头失败：{error}");
                }
            }
        }

        let mut y_offset = Pixels::default();
        for line in lines.iter() {
            let top = text_bounds.top() + y_offset;
            if top > clip.bottom() + line_height { break; }
            y_offset += wrapped_line_height(line, line_height);
            if text_bounds.top() + y_offset < clip.top() - line_height { continue; }
            #[cfg(test)]
            probe::PAINTED_LINES.set(probe::PAINTED_LINES.get() + 1);
            if line.wrap_boundaries.len() >= 64 && line_height > px(0.0) && let Some(color) = uniform_color {
                if let Err(error) = paint_uniform_wrapped_rows(line, point(text_bounds.left(), top), line_height,
                    text_align, text_bounds, clip, color, window, cx) {
                    eprintln!("绘制可见软折行失败：{error}");
                }
                continue;
            }
            #[cfg(test)]
            probe::PAINTED_GLYPHS.set(probe::PAINTED_GLYPHS.get() + line.unwrapped_layout.runs.iter().map(|run| run.glyphs.len()).sum::<usize>());
            line.paint(
                point(text_bounds.left(), top),
                line_height,
                text_align,
                Some(text_bounds),
                window,
                cx,
            )
            .ok();
        }

        if focus_handle.is_focused(window)
            && !self.input.read(cx).is_read_only()
            && !prepaint.vim_block_cursor
            && let Some(cursor) = prepaint.cursor.take()
        {
            window.paint_quad(cursor);
        }

        let hovering_long_line = self.input.update(cx, |input, _cx| {
            input.last_layout = Some(lines.clone());
            input.last_bounds = Some(text_bounds);
            input.last_line_height = line_height;
            input.last_gutter_width = prepaint.source_line_number_gutter_width;
            input.long_line_at_gutter(window.mouse_position()).is_some()
        });
        if hovering_long_line && prepaint.hitbox.is_hovered(window) {
            window.set_cursor_style(CursorStyle::PointingHand, &prepaint.hitbox);
        }
    }
}


/// 每条硬行独立换行。前缀和后缀用实际文本核对，换行插入和合并也能保留未改行的几何。
fn reshape_uniform_lines(
    text: &str,
    style: &gpui::TextRun,
    previous: &[std::sync::Arc<WrappedLine>],
    font_size: Pixels,
    wrap_width: Option<Pixels>,
    window: &Window,
) -> Option<Vec<std::sync::Arc<WrappedLine>>> {
    let current: Vec<_> = text.split('\n').collect();
    let prefix = current.iter().zip(previous).take_while(|(line, old)| **line == old.text.as_ref()).count();
    let suffix = current[prefix..].iter().rev().zip(previous[prefix..].iter().rev())
        .take_while(|(line, old)| **line == old.text.as_ref()).count();
    let mut lines = Vec::with_capacity(current.len());
    lines.extend_from_slice(&previous[..prefix]);
    let changed = &current[prefix..current.len() - suffix];
    if !changed.is_empty() {
        let changed = changed.join("\n");
        let mut run = style.clone();
        run.len = changed.len();
        let shaped = match window.text_system().shape_text(changed.into(), font_size, &[run], wrap_width, None) {
            Ok(shaped) => shaped,
            Err(error) => {
                eprintln!("局部排版失败，重新整块排版：{error}");
                return None;
            }
        };
        #[cfg(test)]
        probe::SHAPED_LINES.set(probe::SHAPED_LINES.get() + shaped.len());
        lines.extend(shaped.into_iter().map(std::sync::Arc::new));
    }
    lines.extend_from_slice(&previous[previous.len() - suffix..]);
    Some(lines)
}

/// 字形和断行取自命中测试使用的同一份整形结果，仅把可见视觉行送入标准 GPUI 绘制器。
fn paint_uniform_wrapped_rows(
    line: &WrappedLine,
    origin: Point<Pixels>,
    height: Pixels,
    align: TextAlign,
    bounds: Bounds<Pixels>,
    clip: Bounds<Pixels>,
    color: Hsla,
    window: &mut Window,
    cx: &mut App,
) -> anyhow::Result<()> {
    let layout = &line.unwrapped_layout;
    let row_count = line.wrap_boundaries.len() + 1;
    let start = (((clip.top() - origin.y) / height).floor().max(0.0) as usize).saturating_sub(1);
    let end = ((((clip.bottom() - origin.y) / height).ceil().max(0.0) as usize) + 1).min(row_count);
    let boundary = |row: usize| {
        row.checked_sub(1)
            .and_then(|index| line.wrap_boundaries.get(index))
            .copied()
    };
    let glyph_x = |boundary: gpui::WrapBoundary| {
        layout
            .runs
            .get(boundary.run_ix)?
            .glyphs
            .get(boundary.glyph_ix)
            .map(|glyph| glyph.position.x)
    };
    for row in start..end {
        let first = boundary(row).unwrap_or(gpui::WrapBoundary {
            run_ix: 0,
            glyph_ix: 0,
        });
        let next = boundary(row + 1);
        let base = if row == 0 {
            px(0.)
        } else {
            glyph_x(first).unwrap_or_default()
        };
        let width = next.and_then(glyph_x).unwrap_or(layout.width) - base;
        let last_run = next.map_or(layout.runs.len(), |last| last.run_ix.saturating_add(1));
        let mut runs = Vec::new();
        for (relative_index, run) in layout
            .runs
            .get(first.run_ix..last_run)
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            let index = first.run_ix + relative_index;
            let from = if index == first.run_ix {
                first.glyph_ix
            } else {
                0
            };
            let to = next
                .filter(|end| end.run_ix == index)
                .map_or(run.glyphs.len(), |end| end.glyph_ix);
            let Some(slice) = run.glyphs.get(from..to).filter(|glyphs| !glyphs.is_empty()) else {
                continue;
            };
            let mut glyphs = slice.to_vec();
            for glyph in &mut glyphs {
                glyph.position.x -= base;
            }
            #[cfg(test)]
            probe::PAINTED_GLYPHS.set(probe::PAINTED_GLYPHS.get() + glyphs.len());
            runs.push(gpui::ShapedRun {
                font_id: run.font_id,
                font_size: run.font_size,
                glyphs,
            });
        }
        let visible = gpui::LineLayout {
            ascent: layout.ascent,
            descent: layout.descent,
            font_size: layout.font_size,
            len: layout.len,
            width,
            runs,
        };
        let decoration = gpui::DecorationRun {
            len: layout.len.min(u32::MAX as usize) as u32,
            color,
            underline: None,
            strikethrough: None,
            background_color: None,
        };
        visible.paint(
            point(origin.x, origin.y + height * row as f32),
            height,
            align,
            Some(bounds.size.width),
            &[decoration],
            window,
            cx,
        )?;
    }
    Ok(())
}
