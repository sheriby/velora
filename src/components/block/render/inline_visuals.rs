use crate::components::document_image::document_image;
use super::*;

impl Block {
    pub(crate) fn on_html_details_toggle_mouse_down(
        &mut self,
        _: &MouseDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.html_details_open = !self.html_details_open;
        cx.stop_propagation();
        cx.notify();
    }

    pub(crate) fn render_image_content(
        &self,
        runtime: &ImageRuntime,
        max_width: Length,
        max_height: Pixels,
        placeholder_height: Pixels,
        theme: &std::sync::Arc<Theme>,
        strings: &std::sync::Arc<I18nStrings>,
    ) -> AnyElement {
        let fit_container_width = self.image_runtime().is_some() && !self.is_table_cell();
        let scale = if self.image_runtime().is_some() {
            self.image_width_factor
        } else {
            1.0
        };
        let width_scale = scale * if fit_container_width {
            VISUAL_BLOCK_WIDTH_RATIO
        } else {
            1.0
        };
        let max_width = match max_width {
            Length::Definite(DefiniteLength::Absolute(AbsoluteLength::Pixels(width))) => {
                (width * width_scale).into()
            }
            Length::Definite(DefiniteLength::Absolute(AbsoluteLength::Rems(width))) => {
                rems(width.0 * width_scale).into()
            }
            Length::Definite(DefiniteLength::Fraction(width)) => relative(width * width_scale).into(),
            Length::Auto => Length::Auto,
        };
        let max_height = max_height * scale;
        let placeholder_height = placeholder_height * scale;
        let c = &theme.colors;
        let d = &theme.dimensions;
        let t = &theme.typography;
        let source = runtime.resolved_source.clone();
        let placeholder_theme = std::sync::Arc::clone(theme);
        let loading_theme = std::sync::Arc::clone(theme);
        let placeholder_strings = std::sync::Arc::clone(strings);
        let loading_strings = std::sync::Arc::clone(strings);
        let runtime_for_fallback = runtime.clone();
        let runtime_for_loading = runtime.clone();

        let image = match source {
            ImageResolvedSource::Local(path) => document_image(path),
            ImageResolvedSource::Remote(uri) => document_image(uri),
        }
        .debug_selector(|| "image-content".to_string())
        .when(fit_container_width, |this| this.w_full())
        .max_w(relative(1.0))
        .when(max_height > px(0.0), |this| this.max_h(max_height))
        .object_fit(ObjectFit::Contain)
        .with_fallback(move || {
            // 失败提示按内容收紧，不能继承正常图片铺满容器的宽度。
            div()
                .min_w(px(0.0))
                .flex()
                .justify_center()
                .child(render_image_placeholder(
                    &runtime_for_fallback,
                    relative(1.0).into(),
                    placeholder_height,
                    &placeholder_theme,
                    &placeholder_strings,
                ))
                .into_any_element()
        })
        .with_loading(move || {
            render_loading_placeholder(
                &runtime_for_loading,
                relative(1.0).into(),
                placeholder_height,
                &loading_theme,
                &loading_strings,
            )
        });

        let mut container = div()
            .w_full()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(d.image_caption_gap))
            .child(
                div()
                    .w(relative(width_scale))
                    .min_w(px(0.0))
                    .max_w(max_width)
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(image),
            );

        if let Some(title) = runtime
            .title
            .as_ref()
            .filter(|title| !title.trim().is_empty())
        {
            container = container.child(
                div()
                    .w_full()
                    .text_center()
                    .text_size(px(t.code_size))
                    .text_color(c.image_caption_text)
                    .child(SharedString::from(title.clone())),
            );
        }

        container.into_any_element()
    }

    pub(crate) fn render_math_content(
        &mut self,
        theme: &Theme,
        editing: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let raw = self
            .record
            .raw_fallback
            .clone()
            .unwrap_or_else(|| self.display_text().to_string());

        let content = match self.render_math_source(&raw, theme, editing, cx) {
            Some(content) => {
                if editing && self.math_edit_preview_source.as_deref() != Some(raw.as_str()) {
                    self.math_edit_preview_source = Some(raw);
                }
                content
            }
            // 半截命令是正常输入过程，不用错误条替换正在阅读的预览。
            None => {
                let fallback = self.math_edit_preview_source.clone();
                fallback
                    .as_deref()
                    .and_then(|source| self.render_math_source(source, theme, true, cx))
                    .unwrap_or_else(|| div().into_any_element())
            }
        };
        let container = div().w_full();
        let container = if let Some(ordinal) = self.math_ordinal {
            let label = format!("({ordinal})");
            // 两侧留等宽槽，编号靠右且不改变公式的居中位置。
            let gutter_width = px(theme.typography.text_size * label.len().max(4) as f32 * 0.65);
            container
                .flex()
                .items_center()
                .child(div().w(gutter_width).flex_shrink_0())
                .child(div().flex_1().min_w(px(0.0)).child(content))
                .child(
                    div()
                        .debug_selector(move || format!("math-block-number-{ordinal}"))
                        .w(gutter_width)
                        .flex_shrink_0()
                        .text_right()
                        .text_size(px(theme.typography.text_size))
                        .text_color(theme.colors.text_default)
                        .child(SharedString::from(label)),
                )
        } else {
            container.child(content)
        };
        container
            // 输入几何只属于源码卡片，阅读态的命中区域包含公式与编号。
            .when(!editing, |this| this.child(Self::block_bounds_recorder(cx)))
            .into_any_element()
    }

    fn render_math_source(
        &mut self,
        raw: &str,
        theme: &Theme,
        editing: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let c = &theme.colors;
        let d = &theme.dimensions;
        let t = &theme.typography;
        let Some(segments) = crate::components::latex::parse_display_math_segments(raw) else {
            if editing {
                return None;
            }
            return Some(
                div()
                    .w_full()
                    .text_size(px(t.text_size))
                    .line_height(relative(t.text_line_height))
                    .text_color(c.text_default)
                    .child(SharedString::from(raw.to_string()))
                    .into_any_element(),
            );
        };

        // 分段渲染整个源码跨度：公式归公式，`$$` 前后的文字照常显示（旧实现只取
        // 第一个公式体，闭合 `$$` 之后的内容被解析器丢掉，cases/03-formula-tail.md）。
        //
        // 文字段每帧都要重走一遍行内 Markdown 解析，而源码不变时结果恒同：按源码串
        // 缓存可见文本，编辑才重算。
        let text_count = segments
            .iter()
            .filter(|segment| {
                matches!(
                    segment,
                    crate::components::latex::DisplayMathSegment::Text { .. }
                )
            })
            .count();
        let cache_current = self
            .math_text_segment_cache
            .as_ref()
            .is_some_and(|(cached, texts)| cached == raw && texts.len() == text_count);
        if !cache_current {
            let texts: Vec<SharedString> = segments
                .iter()
                .filter_map(|segment| match segment {
                    crate::components::latex::DisplayMathSegment::Text { markdown } => {
                        #[cfg(test)]
                        math_text_probe::note_parse();
                        Some(SharedString::from(
                            crate::components::InlineTextTree::from_markdown(markdown)
                                .visible_text(),
                        ))
                    }
                    _ => None,
                })
                .collect();
            self.math_text_segment_cache = Some((raw.to_string(), texts));
        }
        let text_texts = self
            .math_text_segment_cache
            .as_ref()
            .map(|(_, texts)| texts.as_slice())
            .unwrap_or_default();
        let mut text_index = 0usize;
        let mut content = Vec::new();
        for segment in segments {
            let element = match segment {
                crate::components::latex::DisplayMathSegment::Formula { raw, body } => {
                    let source = crate::components::latex::DisplayMathSource { raw, body };
                    match render_display_math_svg(
                        &source,
                        c.text_default,
                        display_math_font_size(t.text_size),
                    ) {
                        Ok(rendered) => {
                            // 编辑预览同步出图：异步图片换源的首帧没有固有尺寸，
                            // 预览区会塌成编号那一行高，源码卡片整块上下跳。
                            let source: gpui::ImageSource = if editing {
                                crate::components::latex::render_math_preview_image(
                                    &rendered, cx,
                                )
                                .map(gpui::ImageSource::from)
                                .unwrap_or_else(|| rendered.into())
                            } else {
                                rendered.into()
                            };
                            div()
                                .w_full()
                                .flex()
                                .justify_center()
                                .child(
                                    document_image(source)
                                        .debug_selector(|| {
                                            "math-block-rendered-formula".to_string()
                                        })
                                        .max_w(Length::Definite(relative(1.0)))
                                        .max_h(px(if d.image_root_max_height > 0.0 {
                                            d.image_root_max_height
                                        } else {
                                            420.0
                                        }))
                                        .object_fit(ObjectFit::Contain),
                                )
                                .into_any_element()
                        }
                        Err(_) if editing => return None,
                        Err(err) => div()
                            .debug_selector(|| "math-block-render-error".to_string())
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .rounded_sm()
                            .bg(c.source_mode_block_bg)
                            .px(px(d.block_padding_x))
                            .py(px(d.block_padding_y))
                            .text_size(px(t.text_size))
                            .line_height(relative(t.text_line_height))
                            .text_color(c.text_default)
                            .child(SharedString::from(source.raw))
                            .child(
                                div()
                                    .text_size(px(t.code_size))
                                    .text_color(c.dialog_muted)
                                    .child(SharedString::from(format!(
                                        "LaTeX render error: {err}"
                                    ))),
                            )
                            .into_any_element(),
                    }
                }
                crate::components::latex::DisplayMathSegment::Text { .. } => {
                    let visible = text_texts.get(text_index).cloned().unwrap_or_default();
                    text_index += 1;
                    div()
                        .w_full()
                        .text_size(px(t.text_size))
                        .line_height(relative(t.text_line_height))
                        .text_color(c.text_default)
                        .child(visible)
                        .into_any_element()
                }
            };
            content.push(element);
        }

        let container = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(d.block_padding_y.max(4.0)))
            .py(px(d.block_padding_y.max(6.0)))
            .children(content);
        // 跨块选区把这一块整段选上时它是一张图片，没有文字布局可铺高亮：不在这里
        // 补一条底色，选中的公式在屏幕上和没选中一样。
        let container = if self
            .editor_selection_clean_range
            .as_ref()
            .is_some_and(|range| !range.is_empty())
        {
            container
                .bg(c.selection)
                .debug_selector(|| "math-block-selection".to_string())
        } else {
            container
        };
        Some(container.into_any_element())
    }

    pub(crate) fn render_mermaid_content(&self, theme: &Theme, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let c = &theme.colors;
        let d = &theme.dimensions;
        let t = &theme.typography;
        let raw = self
            .record
            .raw_fallback
            .as_deref()
            .unwrap_or_else(|| self.display_text());

        let Some(source) = parse_mermaid_fence_source(raw) else {
            return div()
                .w_full()
                .text_size(px(t.text_size))
                .line_height(relative(t.text_line_height))
                .text_color(c.text_default)
                .child(SharedString::from(raw.to_string()))
                .into_any_element();
        };

        let viewport_width = f32::from(window.viewport_size().width.max(px(1.0)));
        let available_width = effective_image_width(self, viewport_width, d, cx);

        match crate::components::mermaid::request_diagram(&source, available_width, theme.is_dark(), cx.entity_id(), cx) {
            None => div().w_full().py(px(d.block_padding_y)).text_color(c.dialog_muted)
                .child(SharedString::from(raw.to_owned())).into_any_element(),
            Some(Ok(rendered)) => {
                let display_width = rendered.display_width.max(1.0);
                let display_height = rendered.display_height.max(1.0);
                let markdown = source.raw.clone();
                let image = document_image(rendered.image)
                    .debug_selector(|| "mermaid-diagram-image".to_string())
                    .w(px(display_width))
                    .h(px(display_height))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, cx.listener(move |_block, _event, _window, cx| {
                        cx.stop_propagation();
                        cx.emit(BlockEvent::RequestMermaidPreview { markdown: markdown.clone() });
                    }));
                let edit = div()
                    .id(ElementId::Name(format!("mermaid-edit-source-{}", self.record.id).into()))
                    .debug_selector(|| "mermaid-edit-source".into())
                    .absolute().top(px(4.0)).right(px(4.0))
                    .px(px(6.0)).py(px(2.0)).rounded_sm()
                    .bg(c.dialog_surface).text_color(c.dialog_muted)
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, cx.listener(|_block, _event, _window, cx| {
                        cx.stop_propagation();
                        cx.emit(BlockEvent::RequestFocus);
                    }))
                    .child("‹/›");

                div()
                    .w_full()
                    .relative()
                    .py(px(d.block_padding_y.max(6.0)))
                    .child(div().w_full().flex().justify_center().child(image))
                    .when(!self.is_read_only(), |this| this.child(edit))
                    .into_any_element()
            }
            Some(Err(err)) => div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .rounded_sm()
                .bg(c.source_mode_block_bg)
                .px(px(d.block_padding_x))
                .py(px(d.block_padding_y))
                .text_size(px(t.text_size))
                .line_height(relative(t.text_line_height))
                .text_color(c.text_default)
                .child(SharedString::from(raw.to_string()))
                .child(
                    div()
                        .text_size(px(t.code_size))
                        .text_color(c.dialog_muted)
                        .child(SharedString::from(format!("Mermaid render error: {err}"))),
                )
                .into_any_element(),
        }
    }

    pub(crate) fn render_text_or_mixed_inline_visuals(
        &self,
        theme: &std::sync::Arc<Theme>,
        focused: bool,
        is_placeholder: bool,
        placeholder_text: Option<SharedString>,
        placeholder_color: Option<Hsla>,
        text_color: Hsla,
        font_size: f32,
        font_weight: FontWeight,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // 长块护栏（roadmap B12）：未聚焦时整块按源码文本渲染，跳过行内样式
        // 与混合可视元素的逐段布局；聚焦后仍走文本元素以保证可编辑。
        if !focused && !is_placeholder && self.exceeds_long_block_source_limit() {
            return div()
                .id("block-long-source")
                .debug_selector(|| "block-long-source".to_string())
                .w_full()
                .min_w(px(0.0))
                .text_size(px(font_size))
                .line_height(relative(theme.typography.text_line_height))
                .text_align(self.text_align())
                .text_color(text_color)
                .child(SharedString::from(self.display_text().to_string()))
                .into_any_element();
        }

        // Mixed inline visuals are display-only. Once focused, the text element
        // takes over so caret movement, projection markers, and IME ranges stay
        // anchored to editable text rather than rendered SVG/script offsets.
        if focused || is_placeholder || !self.has_mixed_inline_visuals() {
            return match placeholder_text {
                Some(placeholder) => BlockTextElement::with_placeholder(
                    cx.entity(),
                    is_placeholder,
                    placeholder,
                    placeholder_color,
                )
                .into_any_element(),
                None => BlockTextElement::new(cx.entity(), is_placeholder).into_any_element(),
            };
        }

        self.render_mixed_inline_visual_runs(theme, text_color, font_size, font_weight, cx)
    }

    pub(crate) fn render_mixed_inline_visual_runs(
        &self,
        theme: &std::sync::Arc<Theme>,
        base_color: Hsla,
        font_size: f32,
        font_weight: FontWeight,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.render_inline_tree_runs(
            &self.record.title,
            theme,
            base_color,
            font_size,
            font_weight,
            cx,
        )
    }

    pub(crate) fn render_inline_tree_runs(
        &self,
        tree: &crate::components::InlineTextTree,
        theme: &std::sync::Arc<Theme>,
        base_color: Hsla,
        font_size: f32,
        font_weight: FontWeight,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let runs = div()
            .w_full()
            .min_w(px(0.0))
            .flex()
            .flex_wrap()
            .items_center()
            .when(self.text_align() == TextAlign::Center, |this| this.justify_center())
            .gap(px(0.0))
            .text_size(px(font_size))
            .line_height(relative(theme.typography.text_line_height))
            .children(self.render_inline_tree_children(
                tree,
                theme,
                base_color,
                font_size,
                font_weight,
                cx,
            ))
            .child(Self::block_bounds_recorder(cx));
        // 这一段没有文本元素，逐字高亮铺不出来：落在选区里就整块铺一条底色，
        // 否则选中的公式在屏幕上和没选中一样。
        let runs = if self
            .editor_selection_clean_range
            .as_ref()
            .is_some_and(|range| !range.is_empty())
        {
            runs.bg(theme.colors.selection)
        } else {
            runs
        };
        runs.into_any_element()
    }

    /// 把这一块在屏幕上的边界记下来。
    ///
    /// 只画图片的块（未聚焦的公式、带行内公式的段落、表格格子）没有文本元素，
    /// `last_bounds` 与 `last_layout` 都是空的。指针命中测试与表格按格选字都读
    /// `last_bounds`，缺了它这些块在屏幕上占着位置却谁也点不到。
    ///
    /// 绝对定位、不参与 flex 布局，只在 prepaint 里记一个数。
    fn block_bounds_recorder(cx: &Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        canvas(
            // 这个 gpui 里 `Entity::update` 借 `&mut App` 时不返回 Result（实体在这一帧
            // 必然是活的：它正在渲染自己），所以这里不需要处理错误。
            move |bounds, _window, cx| {
                entity.update(cx, |block: &mut Self, _cx| {
                    block.last_bounds = Some(bounds);
                    block.last_layout = None;
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .bottom_0()
    }

    pub(crate) fn render_inline_tree_children(
        &self,
        tree: &crate::components::InlineTextTree,
        theme: &std::sync::Arc<Theme>,
        base_color: Hsla,
        font_size: f32,
        font_weight: FontWeight,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let cache = tree.render_cache();
        let text = cache.visible_text();
        let mut children = Vec::new();
        let mut cursor = 0usize;

        for span in cache.spans() {
            if cursor < span.range.start {
                let fallback_span = crate::components::InlineSpan {
                    range: cursor..span.range.start,
                    style: crate::components::InlineStyle::default(),
                    html_style: None,
                    link: None,
                    footnote: None,
                    math: None,
                };
                children.extend(self.render_inline_text_word_segments(
                    &text[cursor..span.range.start],
                    &fallback_span,
                    theme,
                    base_color,
                    font_size,
                    font_weight,
                    cx,
                ));
            }

            let span_text = &text[span.range.clone()];
            if let Some(math) = span.math.as_ref() {
                children.push(
                    self.render_inline_math_segment(math, span, theme, base_color, font_size, cx),
                );
            } else {
                children.extend(self.render_inline_text_word_segments(
                    span_text,
                    span,
                    theme,
                    base_color,
                    font_size,
                    font_weight,
                    cx,
                ));
            }
            cursor = span.range.end;
        }

        if cursor < text.len() {
            let fallback_span = crate::components::InlineSpan {
                range: cursor..text.len(),
                style: crate::components::InlineStyle::default(),
                html_style: None,
                link: None,
                footnote: None,
                math: None,
            };
            children.extend(self.render_inline_text_word_segments(
                &text[cursor..],
                &fallback_span,
                theme,
                base_color,
                font_size,
                font_weight,
                cx,
            ));
        }

        children
    }

    /// Split a styled text run into wrap-friendly word segments. The mixed
    /// inline-visual layout is a `flex_wrap` row, so a long run rendered as one
    /// element wraps internally and claims the full row width, pushing the next
    /// item (inline math, a script, ...) onto its own line. Emitting one element
    /// per whitespace-delimited word lets the row break between words and keeps
    /// adjacent visuals on the same visual line. Inline code and background
    /// highlights stay a single element so their pill/background is continuous.
    /// `![alt](src)` fragments inside the run are promoted to inline image
    /// widgets, mirroring how table cells render embedded images.
    pub(crate) fn render_inline_text_word_segments(
        &self,
        text: &str,
        span: &crate::components::InlineSpan,
        theme: &std::sync::Arc<Theme>,
        base_color: Hsla,
        font_size: f32,
        font_weight: FontWeight,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let has_background = span
            .html_style
            .is_some_and(|style| style.background_color.is_some());
        let mut segments = Vec::new();
        if promotes_inline_images(text, &span.style) {
            for segment in crate::components::markdown::image::parse_table_cell_inline_images(text)
            {
                match segment {
                    crate::components::markdown::image::TableCellInlineImageSegment::Text(
                        part,
                    ) => self.push_text_word_segments(
                        &part,
                        span,
                        theme,
                        base_color,
                        font_size,
                        font_weight,
                        has_background,
                        &mut segments,
                        cx,
                    ),
                    crate::components::markdown::image::TableCellInlineImageSegment::Image {
                        syntax,
                        ..
                    } => {
                        if let Some(runtime) = self.image_runtime_for_syntax(syntax.clone()) {
                            segments.push(self.render_inline_image_content(
                                &runtime,
                                theme,
                                &cx.global::<crate::i18n::I18nManager>().strings_arc(),
                            ));
                        } else {
                            self.push_text_word_segments(
                                crate::components::markdown::image::unavailable_image_fallback_text(&syntax),
                                span,
                                theme,
                                base_color,
                                font_size,
                                font_weight,
                                has_background,
                                &mut segments,
                                cx,
                            );
                        }
                    }
                }
            }
            return segments;
        }
        self.push_text_word_segments(
            text,
            span,
            theme,
            base_color,
            font_size,
            font_weight,
            has_background,
            &mut segments,
            cx,
        );
        segments
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn push_text_word_segments(
        &self,
        text: &str,
        span: &crate::components::InlineSpan,
        theme: &std::sync::Arc<Theme>,
        base_color: Hsla,
        font_size: f32,
        font_weight: FontWeight,
        has_background: bool,
        segments: &mut Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) {
        if text.is_empty() {
            return;
        }
        for word in inline_word_chunks(text, span.style.code, has_background) {
            segments.push(self.render_inline_text_segment(
                word,
                span,
                theme,
                base_color,
                font_size,
                font_weight,
                cx,
            ));
        }
    }

    pub(crate) fn render_inline_text_segment(
        &self,
        text: &str,
        span: &crate::components::InlineSpan,
        theme: &Theme,
        base_color: Hsla,
        font_size: f32,
        font_weight: FontWeight,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if text.is_empty() {
            return div().into_any_element();
        }

        let mut color = if span.link.is_some() || span.footnote.is_some() {
            theme.colors.text_link
        } else if span.style.code
            || (span.style.bold && !matches!(self.kind(), BlockKind::Heading { .. }))
        {
            theme.colors.text_link
        } else {
            base_color
        };
        if let Some(style) = span.html_style
            && let Some(html_color) = style.color
        {
            color = html_css_color_to_hsla(html_color, color);
        }

        let script_offset = match span.style.script {
            InlineScript::Normal => 0.0,
            InlineScript::Superscript => -font_size * 0.28,
            InlineScript::Subscript => font_size * 0.22,
        };
        let display_font_size = inline_display_font_size(
            span,
            font_size,
            crate::config::EditorSettings::scaled_font_sizes(cx).1,
            crate::config::EditorSettings::scaled_font_sizes(cx).0,
        );

        let mut element = div()
            .min_w(px(0.0))
            .text_size(px(display_font_size))
            .line_height(relative(theme.typography.text_line_height))
            .text_color(color)
            .font_weight(if span.style.bold {
                FontWeight::BOLD
            } else if span.style.code {
                if font_weight < FontWeight::MEDIUM { FontWeight::MEDIUM } else { font_weight }
            } else {
                font_weight
            })
            .child(SharedString::from(text.to_string()));

        if span.style.code {
            element = element.font(font(
                crate::config::EditorSettings::fonts(cx).code_family.clone(),
            ));
        }

        if script_offset != 0.0 {
            element = element.relative().top(px(script_offset));
        }

        // 装饰位与文本 run 路径同源（`InlineStyle::text_decoration`），必须在
        // 链接/脚注的提前 return 之前应用：排在后面时这两个分支永远拿不到
        // 下划线，判据里的 link/footnote 形同虚设。漏了斜体与删除线时，聚焦
        // 前后外观也会跳变。
        let decoration = span
            .style
            .text_decoration(span.link.is_some(), span.footnote.is_some(), false);
        if decoration.underline {
            element = element.underline();
        }
        if decoration.italic {
            element = element.italic();
        }
        if decoration.strikethrough {
            element = element.line_through();
        }

        // 悬停预览（roadmap C8/C9）：脚注显示脚注标签；链接显示目标与
        // 存在性。tooltip 闭包仅在悬停时执行，存在性检查零常驻开销。
        if let Some(footnote) = span.footnote.as_ref() {
            let footnote_id = footnote.id.clone();
            let strings = cx.global::<I18nManager>().strings().clone();
            let seg_id = ("hover-footnote", segment_hash(text, span.range.start));
            let tooltip_text =
                hover_preview_label(Some(&footnote_id), "", None, &strings);
            return element
                .id(seg_id)
                .tooltip(move |_, cx| {
                    cx.new(|_| HoverPreviewTooltip {
                        label: tooltip_text.clone().into(),
                    })
                    .into()
                })
                .into_any_element();
        } else if let Some(link) = span.link.as_ref() {
            let open_target = link.open_target.clone();
            let base_dir = self.image_base_dir().map(std::path::Path::to_path_buf);
            let seg_id = ("hover-link", segment_hash(text, span.range.start));
            return element
                .id(seg_id)
                .tooltip(move |_, cx| {
                    // 标签（含存在性 stat）只在悬停那一拍算，渲染期零开销
                    // ——与上方注释的承诺一致。
                    let strings = cx.global::<I18nManager>().strings().clone();
                    let label =
                        hover_preview_label(None, &open_target, base_dir.as_deref(), &strings);
                    cx.new(|_| HoverPreviewTooltip { label: label.into() }).into()
                })
                .into_any_element();
        }

        if span.style.code {
            element = element
                .rounded(px(theme.dimensions.code_bg_radius))
                .px(px(theme.dimensions.code_bg_pad_x))
                .py(px(theme.dimensions.code_bg_pad_y))
                .bg(theme.colors.code_bg);
        }
        // 标记文本 `==x==`：只铺底色，不加内边距，避免和同一行里的普通文字错位。
        if span.style.highlight {
            element = element.bg(theme.colors.mark_bg);
        }
        if let Some(style) = span.html_style
            && let Some(background) = style.background_color
        {
            element = element
                .rounded(px(3.0))
                .px(px(2.0))
                .bg(html_css_color_to_hsla(background, color));
        }

        // This run renders as plain (non-interactive) text, so a link inside a
        // mixed inline-visual block (alongside math or a script) would otherwise
        // have no way to be followed. Attach the open-link handlers directly to
        // the segment; they act only on Cmd/Ctrl+click so a plain click still
        // falls through and focuses the block for editing. The wrapper element
        // gates the hand cursor on that same modifier, matching the normal-text
        // path where links render through `BlockTextElement`.
        // `[[wikilink]]` 词渲染为链接样式；与同块普通链接同一口径，只有
        // Cmd/Ctrl+click 才打开/创建目标，普通单击落回编辑——否则想点进词里
        // 放光标、或拖选结束停在词上的那一下释放，都会直接跳走。
        if span.link.is_none()
            && !span.style.code
            && let Some(target) = wikilink_target(text)
        {
            let wikilink_color = theme.colors.text_link;
            let element = element
                .debug_selector(|| "inline-wikilink-segment".to_string())
                .text_color(wikilink_color)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |_block, event: &MouseDownEvent, _window, cx| {
                        if event.modifiers.secondary() {
                            cx.stop_propagation();
                            cx.emit(BlockEvent::RequestOpenWikilink {
                                target: target.clone(),
                            });
                        }
                    }),
                );
            return LinkFollowCursor {
                child: element.into_any_element(),
            }
            .into_any_element();
        }

        if let Some(link) = span.link.clone() {
            let element = element
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(Self::on_rendered_link_mouse_down),
                )
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(move |block, event: &MouseUpEvent, _window, cx| {
                        if event.modifiers.secondary() {
                            block.open_rendered_link(&link, cx);
                        }
                    }),
                );
            return LinkFollowCursor {
                child: element.into_any_element(),
            }
            .into_any_element();
        }

        element.into_any_element()
    }
}
