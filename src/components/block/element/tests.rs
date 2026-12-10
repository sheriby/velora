    use super::{
        link_at_position, source_line_number_gutter_width, source_line_number_tops,
        source_text_bounds, vim_block_cursor_color, wrapped_line_height,
    };
    use crate::components::{
        Block, BlockKind, BlockRecord, CodeHighlightClass, InlineTextTree, TableCellPosition,
        code_highlight_color,
    };
    use gpui::{
        AppContext, Bounds, Hsla, Modifiers, MouseButton, MouseDownEvent, Pixels, SharedString,
        TestAppContext, TextAlign, FontSizedTextRun as TextRun, VisualTestContext, font, point, px, rgba, size,
    };

    #[gpui::test]
    async fn audit_plain_body_registers_an_accessibility_element(cx: &mut TestAppContext) {
        use gpui::Element as _;

        let block = cx.new(|cx| {
            Block::with_record(cx, BlockRecord::paragraph("Audit body 76DC 中文 👩🏽‍💻"))
        });
        let body = super::BlockTextElement::new(block, false);
        let positive_control = gpui::text!("可访问的标准 GPUI 文本");
        assert!(positive_control.id().is_some());
        assert!(positive_control.a11y_role().is_some());

        assert!(
            body.id().is_some() && body.a11y_role().is_some(),
            "正文绘制元素需要稳定的 id 和可访问角色，实际 id = {:?}，role = {:?}",
            body.id(),
            body.a11y_role(),
        );
    }

    #[test]
    fn vim_block_cursor_contrasts_with_the_text_color() {
        let selection = Hsla::from(rgba(0xdcecd6ff));
        let text = Hsla::from(rgba(0x000000ff));
        let color = vim_block_cursor_color(selection, text, 0.5);
        assert!(
            color.l < selection.l,
            "浅色主题上块要更深，否则看不出光标"
        );
        assert!((color.a - 0.5).abs() < 1e-6);

        let dark_selection = Hsla::from(rgba(0x2d4868ff));
        let light_text = Hsla::from(rgba(0xffffffff));
        let dark_color = vim_block_cursor_color(dark_selection, light_text, 0.5);
        assert!(
            dark_color.l > dark_selection.l,
            "深色主题上块要更亮，否则看不出光标"
        );
    }

    #[test]
    fn prose_wrapping_preserves_punctuation_and_graphemes() {
        use unicode_segmentation::UnicodeSegmentation;
        let text = "alpha! commas, periods. questions? semicolons; colons: (closing) [bracket] {brace} 中文（右括号）👩‍💻e\u{301} words";
        let breaks = super::prose_line_breaks(text);
        let graphemes: Vec<_> = text.grapheme_indices(true).map(|(ix, _)| ix).collect();
        assert!(!breaks.contains(&1), "普通英文单词内部不应断行");
        for ix in breaks.into_iter().filter(|ix| *ix > 0 && *ix < text.len()) {
            assert!(graphemes.contains(&ix), "不能拆开 emoji 或组合字符");
            let first = text[ix..].chars().next().unwrap();
            assert!(
                !"!！,，.。?？;；:：)]}）】”’".contains(first),
                "成熟断行器也必须应用严格标点禁则：{first:?}"
            );
        }
    }

    #[gpui::test]
    async fn typography_strong_text_uses_each_themes_accent_without_recoloring_headings(
        cx: &mut TestAppContext,
    ) {
        let cx = cx.add_empty_window();
        for theme in [
            crate::theme::Theme::default_theme(),
            crate::theme::Theme::light_theme(),
            crate::theme::Theme::paper_theme(),
            crate::theme::Theme::forest_theme(),
            crate::theme::Theme::midnight_theme(),
            crate::theme::Theme::ink_theme(),
        ] {
            for kind in [BlockKind::Paragraph, BlockKind::Heading { level: 2 }] {
                let block = cx.new(|cx| {
                    Block::with_record(
                        cx,
                        BlockRecord::new(
                            kind,
                            InlineTextTree::from_markdown("**所见即所得** 正文 `代码`"),
                        ),
                    )
                });
                block.read_with(cx, |block, _cx| {
                    let text: SharedString = block.display_text().to_string().into();
                    let base = TextRun { run: gpui::TextRun {
                        len: text.len(),
                        font: font(".SystemUIFont"),
                        color: theme.colors.text_default,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
}, font_size: None };
                    let runs = super::build_text_runs(
                        block,
                        &text,
                        &base,
                        px(1.0),
                        theme.colors.text_link,
                        theme.colors.code_text,
                        true,
                        "Menlo",
                        px(13.0),
                        theme.colors.comment_bg,
                    );
                    let strong = runs.first().expect("粗体文本段");
                    let expected = if matches!(block.kind(), BlockKind::Heading { .. }) {
                        base.color
                    } else {
                        theme.colors.text_link
                    };
                    assert_eq!(
                        strong.color, expected,
                        "{} 的正文粗体应使用强调色，标题保持正文色",
                        theme.name
                    );
                    assert!(strong.font.weight >= gpui::FontWeight::BOLD);
                    assert!(
                        runs.iter().any(|run| run.color == base.color
                            && run.font.weight == gpui::FontWeight::NORMAL)
                    );
                });
            }
        }
    }

    #[test]
    fn builtin_inline_code_backgrounds_add_one_pixel_on_each_side() {
        // 行内代码背景过于贴近字形，内置主题在原有基础上上下左右各加 1px。
        let segment = Bounds::new(point(px(0.0), px(0.0)), size(px(120.0), px(32.0)));
        for (theme, horizontal_padding) in [
            (crate::theme::Theme::default_theme(), 4.0),
            (crate::theme::Theme::light_theme(), 4.0),
            (crate::theme::Theme::paper_theme(), 4.0),
            (crate::theme::Theme::forest_theme(), 3.0),
            (crate::theme::Theme::midnight_theme(), 4.0),
            (crate::theme::Theme::ink_theme(), 4.0),
        ] {
            let dimensions = &theme.dimensions;
            let bounds = super::inline_code_background_bounds(
                segment,
                px(22.0),
                px(13.0),
                px(4.0),
                point(px(dimensions.code_bg_pad_x), px(dimensions.code_bg_pad_y)),
            );
            assert_eq!(
                bounds.left(),
                px(-horizontal_padding),
                "{} 的左右留白",
                theme.name
            );
            assert_eq!(bounds.right(), px(120.0 + horizontal_padding));
            assert_eq!(bounds.top(), px(7.0), "{} 的上方留白", theme.name);
            assert_eq!(bounds.bottom(), px(28.0), "{} 的下方留白", theme.name);
        }
    }

    #[test]
    fn wrapped_inline_code_backgrounds_leave_space_between_rows() {
        let row = Bounds::new(point(px(0.0), px(0.0)), size(px(160.0), px(28.0)));
        let next_row = Bounds::new(point(px(0.0), px(28.0)), row.size);
        let first = super::inline_code_background_bounds(row, px(22.0), px(13.0), px(4.0), point(px(2.0), px(1.0)));
        let second = super::inline_code_background_bounds(next_row, px(22.0), px(13.0), px(4.0), point(px(2.0), px(1.0)));
        assert!(first.bottom() < second.top(), "多行代码背景不能粘连");
        assert!(first.size.height >= px(17.0), "背景必须覆盖代码字形");
        assert!(first.size.height < row.size.height, "背景不能使用整行高度");
    }

    #[test]
    fn prose_spacing_keeps_code_fixed_and_adds_margins_and_autospace() {
        let text = "中文hello文 abc";
        let code = "中文".len().."中文hello".len();
        let spacing =
            super::prose_spacing(text, &[code.clone()], px(0.25), px(4.0), px(4.0), None);
        assert!(spacing.contains(&(code.start, px(8.0))), "代码前应保留 margin/padding 和中西间距");
        assert!(spacing.contains(&(code.end, px(8.0))), "代码后应保留 margin/padding 和中西间距");
        assert!(!spacing.iter().any(|(index, _)| code.start < *index && *index < code.end), "代码内部仍须等宽");
        assert!(spacing.contains(&(text.len() - 1, px(0.25))), "正文应有独立字距");
    }

    #[test]
    fn prose_spacing_skips_autospace_at_ime_marked_boundaries() {
        // 预编辑拼音夹在已上屏汉字之间：两个边界都只留普通字距，否则光标下的
        // 拼音会和正文之间突然多出一大段空隙。
        let text = "中文pinyin文";
        let marked = "中文".len().."中文pinyin".len();
        let spacing = super::prose_spacing(
            text,
            &[],
            px(0.25),
            px(4.0),
            px(4.0),
            Some(marked.clone()),
        );
        let gap_at = |spacing: &[(usize, Pixels)], index: usize| {
            spacing
                .iter()
                .find(|(at, _)| *at == index)
                .map(|(_, gap)| *gap)
                .unwrap_or_default()
        };
        assert_eq!(gap_at(&spacing, marked.start), px(0.25), "预编辑起点不能叠加 autospacing");
        assert_eq!(gap_at(&spacing, marked.end), px(0.25), "预编辑终点不能叠加 autospacing");
        // 同样的文本一旦上屏（没有预编辑区间），中西文边界照常加 autospacing。
        let committed = super::prose_spacing(text, &[], px(0.25), px(4.0), px(4.0), None);
        assert_eq!(
            gap_at(&committed, marked.start),
            px(4.25),
            "非预编辑文本仍应保留中西文 autospacing"
        );
    }

    #[gpui::test]
    async fn prose_spacing_keeps_text_indices_and_hit_testing(cx: &mut TestAppContext) {
        use unicode_segmentation::UnicodeSegmentation;
        let cx = cx.add_empty_window();
        let text = "中文hello世界 abc continuation";
        let mut lines = shaped_lines(text, px(130.0), cx);
        let indices: Vec<_> = lines[0].runs().iter().flat_map(|run| run.glyphs.iter().map(|glyph| glyph.index)).collect();
        let spacing = super::prose_spacing(text, &[], px(0.3), px(4.0), px(4.0), None);
        std::sync::Arc::get_mut(&mut lines[0]).unwrap().add_horizontal_spacing(&spacing);
        let emergency: Vec<_> = text.grapheme_indices(true).map(|(index, _)| index).collect();
        std::sync::Arc::get_mut(&mut lines[0]).unwrap().wrap_at_boundaries(&super::prose_line_breaks(text), &emergency);
        assert_eq!(lines[0].text.as_ref(), text, "排版不应写入空格");
        assert_eq!(indices, lines[0].runs().iter().flat_map(|run| run.glyphs.iter().map(|glyph| glyph.index)).collect::<Vec<_>>());
        for index in indices {
            if lines[0].wrap_boundaries().iter().any(|boundary| lines[0].runs()[boundary.run_ix].glyphs[boundary.glyph_ix].index == index) { continue; }
            let position = lines[0].position_for_index(index, px(28.0)).unwrap();
            assert_eq!(lines[0].closest_index_for_position(position, px(28.0)).unwrap(), index, "字距变化后点击位置必须仍匹配原文");
        }
    }

    fn shaped_lines(
        text: &str,
        width: gpui::Pixels,
        cx: &mut VisualTestContext,
    ) -> Vec<std::sync::Arc<gpui::WrappedLine>> {
        cx.update(|window, _app| {
            window
                .text_system()
                .shape_text_with_font_sizes(
                    text.to_string().into(),
                    px(16.0),
                    &[TextRun { run: gpui::TextRun {
                        len: text.len(),
                        font: font(".SystemUIFont"),
                        color: Hsla::from(rgba(0xffffffff)),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
}, font_size: None }],
                    Some(width),
                    None,
                )
                .expect("text should shape")
                .into_iter().map(std::sync::Arc::new).collect()
        })
    }

    #[test]
    fn source_line_number_gutter_grows_with_digit_count() {
        let one_digit = source_line_number_gutter_width(9, px(16.0));
        let two_digits = source_line_number_gutter_width(10, px(16.0));
        let three_digits = source_line_number_gutter_width(100, px(16.0));

        assert_eq!(one_digit, two_digits);
        assert!(three_digits > two_digits);
    }

    #[gpui::test]
    fn source_gutter_leaves_space_for_long_line_chevrons(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        cx.update(|window, _| {
            for font_size in [px(12.0), px(16.0), px(32.0)] {
                for label in ["25", "100", "10000"] {
                    let shape = |text: &str| {
                        window.text_system().shape_line_with_font_sizes(
                            text.to_string().into(),
                            font_size,
                            &[TextRun { run: gpui::TextRun {
                                len: text.len(),
                                font: font("monospace"),
                                color: Hsla::from(rgba(0xffffffff)),
                                background_color: None,
                                underline: None,
                                strikethrough: None,
}, font_size: None }],
                            None,
                        )
                    };
                    let number = shape(label);
                    let gutter_width = source_line_number_gutter_width(
                        label.parse().expect("数字行号"),
                        font_size,
                    );
                    let (number_right, marker_left) =
                        super::source_gutter_columns(gutter_width, font_size);
                    assert!(
                        number_right - number.x_for_index(number.len()) >= px(0.0),
                        "行号不能溢出左侧槽边界"
                    );
                    assert!(
                        number_right + px(4.0) <= marker_left,
                        "{font_size:?} 字号的 {label} 行号应在箭头左侧且留有间隔：\
                         行号右缘 {number_right:?}，箭头左缘 {marker_left:?}"
                    );
                    assert!(
                        marker_left + font_size + px(4.0) <= gutter_width,
                        "箭头应与正文保留间隔"
                    );
                }
            }
        });
    }

    #[test]
    fn source_text_bounds_are_offset_by_gutter_width() {
        let bounds = Bounds::new(point(px(10.0), px(20.0)), size(px(300.0), px(120.0)));
        let text_bounds = source_text_bounds(bounds, px(48.0));

        assert_eq!(text_bounds.left(), px(58.0));
        assert_eq!(text_bounds.top(), px(20.0));
        assert_eq!(text_bounds.size.width, px(252.0));
        assert_eq!(text_bounds.size.height, px(120.0));
    }

    #[gpui::test]
    async fn source_line_number_tops_follow_soft_wrapped_hard_lines(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let lines = shaped_lines(
            "this line should wrap before the next hard line\nsecond",
            px(92.0),
            cx,
        );
        assert!(
            !lines[0].wrap_boundaries().is_empty(),
            "first hard line should soft-wrap"
        );

        let tops = source_line_number_tops(&lines, px(20.0));
        assert_eq!(tops[0], px(0.0));
        assert_eq!(tops[1], wrapped_line_height(&lines[0], px(20.0)));
    }

    #[gpui::test]
    async fn link_hit_matches_only_rendered_link_text(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let block = cx.new(|cx| {
            Block::with_record(
                cx,
                BlockRecord::new(
                    BlockKind::Paragraph,
                    InlineTextTree::from_markdown("[link](https://example.com)"),
                ),
            )
        });

        let display_text = block.read_with(cx, |block, _cx| block.display_text().to_string());
        let lines = shaped_lines(&display_text, px(320.0), cx);
        let (hit, miss_right) = block.read_with(cx, |block, _cx| {
            let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(320.0), px(20.0)));
            let span = block
                .inline_spans()
                .iter()
                .find(|span| span.link.is_some())
                .expect("link span should exist");
            let layout = &lines[0];
            let start = layout
                .position_for_index(span.range.start, px(20.0))
                .expect("start position");
            let end = layout
                .position_for_index(span.range.end, px(20.0))
                .expect("end position");
            let hit = point((start.x + end.x) / 2.0, px(10.0));
            let miss_right = point(end.x + px(24.0), px(10.0));
            (
                link_at_position(block, &lines, bounds, px(20.0), hit)
                    .map(|link| link.open_target.clone()),
                link_at_position(block, &lines, bounds, px(20.0), miss_right)
                    .map(|link| link.open_target.clone()),
            )
        });

        assert_eq!(hit, Some("https://example.com".to_string()));
        assert_eq!(miss_right, None);
    }

    #[gpui::test]
    async fn secondary_click_follows_link_while_plain_click_edits(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let block = cx.new(|cx| {
            Block::with_record(
                cx,
                BlockRecord::new(
                    BlockKind::Paragraph,
                    InlineTextTree::from_markdown("a [link](https://example.com) bbbb"),
                ),
            )
        });

        let display_text = block.read_with(cx, |block, _cx| block.display_text().to_string());
        let lines = shaped_lines(&display_text, px(320.0), cx);
        let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(320.0), px(20.0)));

        let link_position = block.read_with(cx, |block, _cx| {
            let span = block
                .inline_spans()
                .iter()
                .find(|span| span.link.is_some())
                .expect("link span should exist");
            let layout = &lines[0];
            let start = layout
                .position_for_index(span.range.start, px(20.0))
                .expect("start position");
            let end = layout
                .position_for_index(span.range.end, px(20.0))
                .expect("end position");
            point((start.x + end.x) / 2.0, px(10.0))
        });

        block.update(cx, |block, _cx| {
            block.last_layout = Some(std::sync::Arc::new(lines));
            block.last_bounds = Some(bounds);
            block.last_line_height = px(20.0);
            block.selected_range = 0..0;
        });

        let mut event = MouseDownEvent {
            button: MouseButton::Left,
            position: link_position,
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        };

        // A plain click on the link moves the caret into the text for editing.
        cx.update(|window, app| {
            block.update(app, |block, cx| block.on_mouse_down(&event, window, cx));
        });
        block.read_with(cx, |block, _cx| {
            assert_ne!(block.selected_range, 0..0);
        });

        // Cmd/Ctrl+click follows the link instead: the caret is left untouched
        // and no drag-selection begins.
        block.update(cx, |block, _cx| block.selected_range = 0..0);
        event.modifiers = Modifiers::secondary_key();
        cx.update(|window, app| {
            block.update(app, |block, cx| block.on_mouse_down(&event, window, cx));
        });
        block.read_with(cx, |block, _cx| {
            assert_eq!(block.selected_range, 0..0);
            assert!(!block.is_selecting);
        });
    }

    #[gpui::test]
    async fn link_hit_respects_center_alignment(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let block = cx.new(|cx| {
            let mut block = Block::with_record(
                cx,
                BlockRecord::new(
                    BlockKind::Paragraph,
                    InlineTextTree::from_markdown("[link](https://example.com)"),
                ),
            );
            block.set_table_cell_mode(
                TableCellPosition { row: 0, column: 0 },
                crate::components::TableColumnAlignment::Center,
            );
            block
        });

        let display_text = block.read_with(cx, |block, _cx| block.display_text().to_string());
        let lines = shaped_lines(&display_text, px(240.0), cx);
        let (miss_left, hit_center) = block.read_with(cx, |block, _cx| {
            let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(240.0), px(20.0)));
            let span = block
                .inline_spans()
                .iter()
                .find(|span| span.link.is_some())
                .expect("link span should exist");
            let layout = &lines[0];
            let origin_x = super::aligned_line_left(layout, bounds, block.text_align());
            let start = layout
                .position_for_index(span.range.start, px(20.0))
                .expect("start position");
            let end = layout
                .position_for_index(span.range.end, px(20.0))
                .expect("end position");
            let miss_left = point(origin_x - px(12.0), px(10.0));
            let hit_center = point(origin_x + (start.x + end.x) / 2.0, px(10.0));
            (
                link_at_position(block, &lines, bounds, px(20.0), miss_left)
                    .map(|link| link.open_target.clone()),
                link_at_position(block, &lines, bounds, px(20.0), hit_center)
                    .map(|link| link.open_target.clone()),
            )
        });

        assert_eq!(miss_left, None);
        assert_eq!(hit_center, Some("https://example.com".to_string()));
    }

    #[gpui::test]
    async fn text_runs_apply_inline_html_color_and_background(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let block = cx.new(|cx| {
            Block::with_record(
                cx,
                BlockRecord::new(
                    BlockKind::Paragraph,
                    InlineTextTree::from_markdown(
                        "before <span style='color:blue;background-color:#ff0'>marked</span>",
                    ),
                ),
            )
        });

        block.read_with(cx, |block, _cx| {
            let display_text: SharedString = block.display_text().to_string().into();
            let base_run = TextRun { run: gpui::TextRun {
                len: display_text.len(),
                font: font(".SystemUIFont"),
                color: Hsla::from(rgba(0xffffffff)),
                background_color: None,
                underline: None,
                strikethrough: None,
}, font_size: None };
            let runs = super::build_text_runs(
                block,
                &display_text,
                &base_run,
                px(1.0),
                Hsla::from(rgba(0x0066ccff)),
                Hsla::from(rgba(0x111111ff)),
                true,
                "Menlo",
                px(13.0),
                Hsla::from(rgba(0xfff4ce99)),
            );
            let marked_run = runs.last().expect("styled text should create a final run");

            assert_eq!(block.display_text(), "before marked");
            assert_eq!(marked_run.len, "marked".len());
            assert_eq!(marked_run.color, Hsla::from(rgba(0x0000ffff)));
            assert_eq!(
                marked_run.background_color,
                Some(Hsla::from(rgba(0xffff00ff)))
            );
        });
    }

    #[gpui::test]
    async fn inline_code_runs_use_the_code_font_size(cx: &mut TestAppContext) {
        // 点击含行内代码的行时，代码字号不得跳回正文。这要求可编辑文本
        // 也带上逐段字号（vendored gpui 本地补丁），且行内代码跟随
        // 「代码块字体大小」设置——显示态（分段路径）与编辑态（本路径）同值。
        let cx = cx.add_empty_window();
        let block = cx.new(|cx| {
            Block::with_record(
                cx,
                BlockRecord::new(
                    BlockKind::Paragraph,
                    InlineTextTree::from_markdown("plain `code` tail"),
                ),
            )
        });

        cx.update(|window, app| {
            let display_text: SharedString = block.read(app).display_text().to_string().into();
            let base_run = TextRun { run: gpui::TextRun {
                len: display_text.len(),
                font: font(".SystemUIFont"),
                color: Hsla::from(rgba(0xffffffff)),
                background_color: None,
                underline: None,
                strikethrough: None,
}, font_size: None };
            let runs = block.read_with(app, |block, _| {
                super::build_text_runs(
                    block,
                    &display_text,
                    &base_run,
                    px(1.0),
                    Hsla::from(rgba(0x0066ccff)),
                    Hsla::from(rgba(0x111111ff)),
                    true,
                    "Menlo",
                    px(13.0),
                    Hsla::from(rgba(0xfff4ce99)),
                )
            });

            let code_run = runs
                .iter()
                .find(|run| run.font_size.is_some())
                .expect("行内代码段应带字号覆盖");
            assert_eq!(code_run.len, "code".len());
            assert_eq!(code_run.font_size, Some(px(13.0)));
            assert!(
                runs.iter().filter(|run| run.font_size.is_none()).count() >= 2,
                "代码段两侧的正文段不带字号覆盖"
            );

            let lines = window
                .text_system()
                .shape_text_with_font_sizes(display_text.clone(), px(16.0), &runs, None, None)
                .expect("text should shape");
            let layout = &lines[0];
            let code_shaped = layout
                .runs()
                .iter()
                .find(|run| run.font_size == Some(px(13.0)))
                .expect("整形结果应保留代码段字号");
            let body_shaped = layout
                .runs()
                .iter()
                .find(|run| run.font_size.is_none())
                .expect("整形结果应保留正文段");

            let advance = |run: &gpui::ShapedRun| {
                let first = run.glyphs.first().expect("run should have glyphs");
                let last = run.glyphs.last().expect("run should have glyphs");
                (last.position.x - first.position.x) / (run.glyphs.len().max(2) - 1) as f32
            };
            assert!(
                advance(code_shaped) < advance(body_shaped),
                "代码段步进 {:?} 应小于正文段 {:?}",
                advance(code_shaped),
                advance(body_shaped)
            );
        });
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "慢用例（>1s）：本地默认跳过，CI 跑"]
    fn mac_platform_text_system_applies_per_run_font_size() {
        // 真实 CoreText 的逐段字号：步进必须按字号缩放，且 ShapedRun 要带上字号
        // 供绘制取用（测试平台的 NoopTextSystem 只是模拟这条契约）。
        let run_with = |len: usize, family: &'static str, font_size: Option<gpui::Pixels>| TextRun { run: gpui::TextRun {
            len,
            font: font(family),
            color: Hsla::from(rgba(0xffffffff)),
            background_color: None,
            underline: None,
            strikethrough: None,
}, font_size: font_size };
        let text = "plain code";
        let runs = [
            run_with("plain ".len(), "Menlo", None),
            run_with("code".len(), "Menlo", Some(px(13.0))),
        ];
        use gpui::PlatformTextSystem as _;
        let text_system = gpui_apple::AppleTextSystem::new();
        let font_runs = runs.iter().map(|run| gpui::FontRun {
            len: run.len,
            font_id: text_system.font_id(&run.font).expect("测试字体应可解析"),
            font_size: run.font_size,
        }).collect::<Vec<_>>();
        let layout = text_system.layout_line(text, px(16.0), &font_runs);

        let advance = |run: &gpui::ShapedRun| {
            let first = run.glyphs.first().expect("run should have glyphs");
            let last = run.glyphs.last().expect("run should have glyphs");
            (last.position.x - first.position.x) / (run.glyphs.len().max(2) - 1) as f32
        };
        let code_run = layout
            .runs
            .iter()
            .find(|run| run.font_size == Some(px(13.0)) && !run.glyphs.is_empty())
            .expect("CoreText 排版结果应保留逐段字号");
        assert_eq!(code_run.glyphs.len(), "code".len());
        let body_run = layout
            .runs
            .iter()
            .find(|run| run.font_size.is_none() && !run.glyphs.is_empty())
            .expect("正文段不带字号覆盖");
        assert!(
            advance(code_run) < advance(body_run) * 0.9,
            "13px 代码段步进 {:?} 应明显小于 16px 正文段步进 {:?}",
            advance(code_run),
            advance(body_run)
        );
    }

    #[test]
    fn vendored_text_system_keeps_the_per_run_font_size_patch() {
        // 行内代码跟随「代码块字体大小」依赖 vendored gpui 的本地补丁：逐段字号
        // 必须一路走到各平台排版层；静态守卫补充当前系统无法执行的另一平台。
        let mac = include_str!("../../../../vendor/gpui/crates/gpui_apple/src/text_system.rs");
        assert!(
            mac.contains("run.font_size.unwrap_or(font_size)"),
            "mac 排版层应把逐段字号用于字体实例"
        );
        assert!(
            mac.contains("clone_with_font_size(font_size.into())"),
            "mac 排版层应按逐段字号创建 CTFont"
        );
        assert!(
            mac.contains("font_size: run_font_size"),
            "mac 排版层应把逐段字号写回 ShapedRun"
        );

        let windows = include_str!("../../../../vendor/gpui/crates/gpui_windows/src/direct_write.rs");
        assert!(
            windows.contains("run.font_size.unwrap_or(font_size).as_f32()"),
            "windows 排版层应把逐段字号写进 DirectWrite 布局"
        );
        assert!(
            windows.contains("Some(px(glyphrun.fontEmSize))"),
            "windows 绘制层应把逐段字号写回 ShapedRun"
        );
    }

    #[gpui::test]
    async fn soft_wrapped_range_segments_stay_within_wrap_width(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let text = "abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz";
        let lines = shaped_lines(text, px(80.0), cx);
        assert!(
            !lines[0].wrap_boundaries().is_empty(),
            "test text should soft-wrap"
        );

        let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(80.0), px(120.0)));
        let segments = super::range_segment_bounds(
            &lines,
            bounds,
            px(20.0),
            &super::hard_line_ranges(text),
            0..text.len(),
            TextAlign::Left,
        );

        assert!(segments.len() > 1);
        for segment in segments {
            assert!(segment.left() >= bounds.left());
            assert!(segment.right() <= bounds.right() + px(0.5));
        }
    }

    #[gpui::test]
    async fn wrapped_link_hit_matches_only_visible_segments(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let label = "abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz";
        let block = cx.new(|cx| {
            Block::with_record(
                cx,
                BlockRecord::new(
                    BlockKind::Paragraph,
                    InlineTextTree::from_markdown(&format!("[{label}](https://example.com)")),
                ),
            )
        });

        let display_text = block.read_with(cx, |block, _cx| block.display_text().to_string());
        let lines = shaped_lines(&display_text, px(80.0), cx);
        assert!(
            !lines[0].wrap_boundaries().is_empty(),
            "link text should soft-wrap"
        );

        let (hit, miss_right) = block.read_with(cx, |block, _cx| {
            let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(80.0), px(120.0)));
            let span = block
                .inline_spans()
                .iter()
                .find(|span| span.link.is_some())
                .expect("link span should exist");
            let segments = super::range_segment_bounds(
                &lines,
                bounds,
                px(20.0),
                &super::hard_line_ranges(&display_text),
                span.range.clone(),
                block.text_align(),
            );
            assert!(segments.len() > 1);
            let second_segment = segments[1];
            let hit = point(
                (second_segment.left() + second_segment.right()) / 2.0,
                (second_segment.top() + second_segment.bottom()) / 2.0,
            );
            let miss_right = point(second_segment.right() + px(24.0), hit.y);
            (
                link_at_position(block, &lines, bounds, px(20.0), hit)
                    .map(|link| link.open_target.clone()),
                link_at_position(block, &lines, bounds, px(20.0), miss_right)
                    .map(|link| link.open_target.clone()),
            )
        });

        assert_eq!(hit, Some("https://example.com".to_string()));
        assert_eq!(miss_right, None);
    }

    #[gpui::test]
    async fn wrapped_hard_line_top_accumulates_soft_wrap_height(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let text = "abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz\nnext";
        let lines = shaped_lines(text, px(80.0), cx);
        assert_eq!(lines.len(), 2);
        assert!(
            !lines[0].wrap_boundaries().is_empty(),
            "first hard line should soft-wrap"
        );

        let first_height = lines[0].size(px(20.0)).height;
        assert!(first_height > px(20.0));
        assert_eq!(super::wrapped_line_top(&lines, px(20.0), 1), first_height);
    }

    #[test]
    fn matching_bracket_pair_forward_backward_and_depth() {
        use super::matching_bracket_pair;
        let text = "fn f(a: (b, c)) { vec![x] }";
        // 光标在 '(' 之后（贴括号）→ 向后匹配到对应 ')'。
        let cursor = text.find('(').unwrap() + 1;
        let (open, close) = matching_bracket_pair(text, cursor).expect("pair");
        assert_eq!(&text[open..=open], "(");
        assert_eq!(&text[close..=close], ")");
        // 嵌套：内层 '(' 与内层 ')' 配对，不跳到外层。
        let inner_open = text.find("(b").unwrap();
        let (open, close) =
            matching_bracket_pair(text, inner_open + 1).expect("inner pair");
        assert_eq!(open, inner_open);
        assert_eq!(&text[close..=close], ")");
        // 光标停在最后一个闭括号右侧 → 向前匹配到外层开括号。
        let close_offset = text.rfind(')').unwrap();
        let (open, close) =
            matching_bracket_pair(text, close_offset + 1).expect("backward pair");
        assert_eq!(&text[open..=open], "(");
        assert_eq!(close, close_offset);
        // 无配对：孤立开括号 → None。
        assert_eq!(matching_bracket_pair("((", 1), None);
        // 非括号字符 → None。
        assert_eq!(matching_bracket_pair("abc", 1), None);
    }

    #[gpui::test]
    async fn math_block_edits_run_in_the_code_font(cx: &mut TestAppContext) {
        // 数学块聚焦编辑的是 LaTeX 源码，等宽才对得清命令与下标；
        // 普通段落不受影响。数学块走 build_code_text_runs（它有高亮结果）。
        let cx = cx.add_empty_window();
        let math_block = cx.new(|cx| {
            Block::with_record(
                cx,
                BlockRecord::new(
                    BlockKind::MathBlock,
                    InlineTextTree::from_markdown("x^2 + \\frac{1}{2}"),
                ),
            )
        });
        let paragraph_block = cx.new(|cx| {
            Block::with_record(
                cx,
                BlockRecord::new(
                    BlockKind::Paragraph,
                    InlineTextTree::from_markdown("正文一段"),
                ),
            )
        });

        cx.update(|_window, app| {
            let make_base_run = |len: usize| TextRun { run: gpui::TextRun {
                len,
                font: font(".SystemUIFont"),
                color: Hsla::from(rgba(0xffffffff)),
                background_color: None,
                underline: None,
                strikethrough: None,
}, font_size: None };
            // 数学块应有高亮结果（sync_code_highlight 产出），从而走代码 run 管线。
            assert!(math_block.read(app).code_highlight_result().is_some());
            let theme = crate::theme::Theme::default_theme();

            let math_text: SharedString = math_block.read(app).display_text().to_string().into();
            let math_runs = math_block.read_with(app, |block, _| {
                super::build_code_text_runs(
                    block,
                    &math_text,
                    &make_base_run(math_text.len()),
                    px(1.0),
                    &theme.colors,
                    "Menlo",
                )
            });
            assert!(
                math_runs
                    .iter()
                    .all(|run| run.font.family.as_ref() == "Menlo"),
                "数学块的编辑 run 应全部等宽: {:?}",
                math_runs
                    .iter()
                    .map(|run| run.font.family.as_ref().to_owned())
                    .collect::<Vec<_>>()
            );
            // LaTeX 命令应有关键字色。
            assert!(
                math_runs
                    .iter()
                    .any(|run| run.color == code_highlight_color(&theme.colors, CodeHighlightClass::Keyword)),
                "\\frac 应着关键字色: {:?}",
                math_runs
            );

            let body_text: SharedString =
                paragraph_block.read(app).display_text().to_string().into();
            let body_runs = paragraph_block.read_with(app, |block, _| {
                super::build_text_runs(
                    block,
                    &body_text,
                    &make_base_run(body_text.len()),
                    px(1.0),
                    Hsla::from(rgba(0x0066ccff)),
                    Hsla::from(rgba(0x111111ff)),
                    false,
                    "Menlo",
                    px(13.0),
                    Hsla::from(rgba(0xfff4ce99)),
                )
            });
            assert!(
                body_runs
                    .iter()
                    .all(|run| run.font.family.as_ref() != "Menlo"),
                "普通段落不该被换成等宽: {:?}",
                body_runs
                    .iter()
                    .map(|run| run.font.family.as_ref().to_owned())
                    .collect::<Vec<_>>()
            );
        });
    }

    /// 行表复用形状：一次链接命中测试（span 循环）只准造一张硬行表——
    /// 以前每个 span 一次 `hard_line_ranges`（整块行数 Vec 分配 + 全文扫描），
    /// 悬停期间每帧每个链接 span 都重复付一遍（评审报告维度四建议 3 后半）。
    #[gpui::test]
    async fn one_hit_test_dispatch_builds_one_hard_line_table(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let block = cx.new(|cx| {
            Block::with_record(
                cx,
                BlockRecord::new(
                    BlockKind::Paragraph,
                    InlineTextTree::from_markdown(
                        "[一](https://a.test) [二](https://b.test) [三](https://c.test)",
                    ),
                ),
            )
        });
        let display_text = block.read_with(cx, |block, _cx| block.display_text().to_string());
        let lines = shaped_lines(&display_text, px(320.0), cx);
        let before = super::probe::builds();
        // 探针打在块外一个必不命中的位置：span 循环要扫完三个链接才返回 None。
        block.read_with(cx, |block, _cx| {
            let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(320.0), px(20.0)));
            assert_eq!(
                link_at_position(block, &lines, bounds, px(20.0), point(px(400.0), px(10.0))),
                None
            );
        });
        let builds = super::probe::builds() - before;
        assert_eq!(
            builds, 1,
            "一次派发只准造一张硬行表（实际 {builds} 张：还在按 span 重建）"
        );
    }

    /// 二分查找与线性参照逐偏移对齐（区间全集）：换行处、空行、多字节字符、
    /// 串尾偏移都要与旧线性扫的答案一字不差——旧语义是「第一个 end >= offset
    /// 的行」，换行边界上的偏移归上一行行尾。
    #[test]
    fn line_index_binary_matches_linear_reference_on_every_offset() {
        fn linear_reference(ranges: &[std::ops::Range<usize>], offset: usize) -> (usize, usize) {
            let clamped = offset.min(ranges.last().map(|r| r.end).unwrap_or(0));
            for (index, range) in ranges.iter().enumerate() {
                if clamped <= range.end {
                    return (index, clamped.saturating_sub(range.start));
                }
            }
            let last = ranges.len() - 1;
            (last, ranges[last].len())
        }

        for text in [
            "a\nbb\nccc",
            "中文\n第二行\n\n尾行",
            "\n\n",
            "single line",
            "",
            "a\n\nb",
            "行尾紧跟\n下一行",
        ] {
            let ranges = super::hard_line_ranges(text);
            for offset in 0..=text.len() {
                assert_eq!(
                    super::line_index_for_offset(&ranges, offset),
                    linear_reference(&ranges, offset),
                    "text {text:?} offset {offset}"
                );
            }
        }
    }

/// runs 构建只发生在 shape 备忘未命中那一趟（评审报告维度四建议 3 前半）：
/// build_text_runs/build_code_text_runs 原来在 request_measured_layout 闭包
/// 外每帧每挂载块全量构建，备忘命中只省了 shape_text。文本未变的帧一次
/// 都不该建。
#[gpui::test]
async fn shape_memo_hits_skip_run_rebuilds_on_unchanged_frames(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        // 块里现在有 Kit 按钮：渲染前先把 Kit 主题桥接起来。
        crate::ui::init(cx);
    });
    let (block, cx) = cx.add_window_view(|_, cx| {
        Block::with_record(
            cx,
            BlockRecord::new(
                BlockKind::Paragraph,
                InlineTextTree::from_markdown("正文带 `行内代码` 与 [链接](https://a.test)"),
            ),
        )
    });
    // 前两帧让 shape 备忘写稳。
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();

    let before = super::probe::text_runs_builds();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();
    let builds = super::probe::text_runs_builds() - before;
    assert_eq!(
        builds, 0,
        "文本未变的帧不该重建 runs（实际 {builds} 次：还在闭包外每帧全量构建）"
    );
    let _ = block;
}

/// 硬行表随文本代数缓存（评审报告维度四建议 3 收尾）：B9 之后每帧 prepaint
/// 的选区/高亮路径仍要建一张 O(文本长) 的表；表是显示文本的纯函数，同一代
/// 文本（display_generation）只该建一次，命中测试与几何反推共用。
#[gpui::test]
async fn unchanged_text_reuses_the_hard_line_table_across_frames(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        // 块里现在有 Kit 按钮：渲染前先把 Kit 主题桥接起来。
        crate::ui::init(cx);
    });
    let (block, cx) = cx.add_window_view(|_, cx| {
        Block::with_record(
            cx,
            BlockRecord::new(
                BlockKind::Paragraph,
                InlineTextTree::from_markdown("第一行的内容\n第二行的内容"),
            ),
        )
    });
    // 聚焦 + 非空选区：选区 quad 路径每帧都要行表。
    cx.update(|window, cx| {
        let handle = block.read(cx).focus_handle.clone();
        window.focus(&handle, cx);
        block.update(cx, |block, _cx| block.selected_range = 0..6);
    });
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();

    let before = super::probe::builds();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();
    let builds = super::probe::builds() - before;
    assert_eq!(
        builds, 0,
        "文本未变的帧不该重建硬行表（实际 {builds} 次）"
    );
}

/// 标题里的行内代码必须跟着标题放大（报修：H1/H2 里的 `xx` 小得离谱）。
/// 这里走真实排版那一趟，读的是元素实际用的字号——只测纯函数钉不住调用点。
#[gpui::test]
async fn inline_code_in_a_heading_follows_the_heading_size(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        // 块里现在有 Kit 按钮：渲染前先把 Kit 主题桥接起来。
        crate::ui::init(cx);
    });
    let theme = cx.update(|cx| {
        cx.global::<crate::theme::ThemeManager>().current_arc()
    });
    let (block, cx) = cx.add_window_view(|_, cx| {
        Block::with_record(
            cx,
            BlockRecord::new(
                BlockKind::Heading { level: 1 },
                InlineTextTree::from_markdown("标题里的 `代码` 片段"),
            ),
        )
    });
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();

    let observed = super::probe::inline_code_size().expect("排版过带行内代码的块");
    let fonts = cx.update(|_window, cx| crate::config::EditorSettings::scaled_fonts(cx));
    // 基准是**生效的正文号**（设置 × 缩放），不是主题原值：渲染用的是套过设置的那份排版。
    let body_size = cx.update(|_window, cx| {
        crate::config::EditorSettings::scaled_font_sizes(cx).0
    });
    let expected = fonts.code_size as f32 * theme.typography.h1_size / body_size;
    assert!(
        f32::from(observed) > fonts.code_size as f32,
        "H1 里的行内代码不该还是正文那个字号：{}",
        f32::from(observed)
    );
    assert!(
        (f32::from(observed) - expected).abs() < 0.01,
        "H1 里的行内代码要按标题号同比放大：期望 {expected}，实际 {}",
        f32::from(observed)
    );
    let _ = block;
}

struct RepeatedPrepaint(super::BlockTextElement);

impl gpui::IntoElement for RepeatedPrepaint {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl gpui::Element for RepeatedPrepaint {
    type RequestLayoutState = <super::BlockTextElement as gpui::Element>::RequestLayoutState;
    type PrepaintState = <super::BlockTextElement as gpui::Element>::PrepaintState;
    fn id(&self) -> Option<gpui::ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        id: Option<&gpui::GlobalElementId>,
        inspector: Option<&gpui::InspectorElementId>,
        window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) -> (gpui::LayoutId, Self::RequestLayoutState) {
        self.0.request_layout(id, inspector, window, cx)
    }
    fn prepaint(
        &mut self,
        id: Option<&gpui::GlobalElementId>,
        inspector: Option<&gpui::InspectorElementId>,
        bounds: gpui::Bounds<gpui::Pixels>,
        measured: &mut Self::RequestLayoutState,
        window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) -> Self::PrepaintState {
        self.0.prepaint(id, inspector, bounds, measured, window, cx);
        self.0.prepaint(id, inspector, bounds, measured, window, cx)
    }
    fn paint(
        &mut self,
        id: Option<&gpui::GlobalElementId>,
        inspector: Option<&gpui::InspectorElementId>,
        bounds: gpui::Bounds<gpui::Pixels>,
        measured: &mut Self::RequestLayoutState,
        painted: &mut Self::PrepaintState,
        window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) {
        self.0
            .paint(id, inspector, bounds, measured, painted, window, cx);
    }
}

struct RepeatedPrepaintView(gpui::Entity<Block>);
impl gpui::Render for RepeatedPrepaintView {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        RepeatedPrepaint(super::BlockTextElement::new(self.0.clone(), false))
    }
}

#[gpui::test]
fn repeated_prepaint_preserves_measured_text_lines(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        // 块里现在有 Kit 按钮：渲染前先把 Kit 主题桥接起来。
        crate::ui::init(cx);
    });
    let (view, cx) = cx.add_window_view(|_, cx| {
        RepeatedPrepaintView(cx.new(|cx| {
            Block::with_record(
                cx,
                BlockRecord::new(
                    BlockKind::Paragraph,
                    InlineTextTree::from_markdown("分屏缩窄后，段落仍应绘制正文。"),
                ),
            )
        }))
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    view.read_with(cx, |view, cx| {
        assert!(
            view.0
                .read(cx)
                .last_layout
                .as_ref()
                .is_some_and(|lines| !lines.is_empty()),
            "布局复用时再次预绘制不能把排版文字消费成空白"
        );
    });
}

    /// 行内装饰位（斜体/删除线/下划线）由 `InlineStyle::text_decoration` 单点
    /// 产出，两条渲染路径共用：run 路径在这里钉住，混合可视路径取同一份判据
    ///（以前混合路径漏了斜体与删除线，聚焦前后外观跳变）。
    #[gpui::test]
    async fn text_decoration_flags_cover_italic_strikethrough_and_links(
        cx: &mut TestAppContext,
    ) {
        let mut style = crate::components::InlineStyle::default();
        style.italic = true;
        style.strikethrough = true;
        let decoration = style.text_decoration(false, false, false);
        assert!(decoration.italic, "斜体位丢了");
        assert!(decoration.strikethrough, "删除线位丢了");
        assert!(!decoration.underline);

        let link = style.text_decoration(true, false, false);
        assert!(link.underline, "链接在两条路径都要有下划线");
        let footnote = style.text_decoration(false, true, false);
        assert!(footnote.underline, "脚注引用在两条路径都要有下划线");
        let marked = style.text_decoration(false, false, true);
        assert!(marked.underline, "IME 标记区间在 run 路径要有下划线");

        let cx = cx.add_empty_window();
        cx.update(|_window, cx| {
            crate::theme::ThemeManager::init(cx);
        });
        let theme = cx.update(|_window, cx| {
            cx.global::<crate::theme::ThemeManager>().current_arc()
        });
        let block = cx.new(|cx| {
            Block::with_record(
                cx,
                BlockRecord::new(
                    BlockKind::Paragraph,
                    InlineTextTree::from_markdown("*斜体* 与 ~~删除线~~ 与 [链接](https://a.b)"),
                ),
            )
        });
        block.read_with(cx, |block, _cx| {
            let text: SharedString = block.display_text().to_string().into();
            let base = TextRun {
                run: gpui::TextRun {
                    len: text.len(),
                    font: font(".SystemUIFont"),
                    color: theme.colors.text_default,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                },
                font_size: None,
            };
            let runs = super::build_text_runs(
                block,
                &text,
                &base,
                px(1.0),
                theme.colors.text_link,
                theme.colors.code_text,
                true,
                "Menlo",
                px(13.0),
                theme.colors.comment_bg,
            );
            assert!(
                runs.iter()
                    .any(|run| run.font.style == gpui::FontStyle::Italic),
                "run 路径丢了斜体"
            );
            assert!(
                runs.iter().any(|run| run.strikethrough.is_some()),
                "run 路径丢了删除线"
            );
            assert!(
                runs.iter().any(|run| run.underline.is_some()),
                "run 路径丢了链接下划线"
            );
        });
    }

/// 行内代码背景与语言输入框的绘制链路不得用 expect/unwrap 取布局：
/// 「有没有字体尺寸 run」取决于运行期模式，切模式的那一帧两个读取点可能对不上，
/// release 下 panic=abort，版面差一帧不该变成一次崩溃。
#[test]
fn inline_code_paint_paths_have_no_shaping_expects() {
    let text_element = include_str!("text_element.rs");
    let code_input = include_str!("code_input.rs");
    assert!(
        !text_element.contains("code fragment belongs to a shaped line"),
        "行内代码背景不该 expect 换行行"
    );
    assert!(
        !text_element.contains("inline code has a font-size run"),
        "行内代码背景不该 expect 字体尺寸 run"
    );
    assert!(
        !text_element.contains("code_run.font_size.unwrap()"),
        "行内代码背景不该 unwrap 字体尺寸"
    );
    assert!(
        !code_input.contains("line.take().expect"),
        "语言输入框绘制不该 expect 排版结果"
    );
}

/// 排版失败不许静默吞成零尺寸：至少要留下失败详情，并给块一个保守高度，
/// 让「内容消失」变成用户看得见、日志查得到的事故。
#[test]
fn shaping_failures_are_logged_and_keep_the_block_visible() {
    let source = include_str!("text_element.rs");
    assert!(
        !source.contains("Err(_) => return Size::default()"),
        "shape 失败不该静默返回零尺寸"
    );
    assert!(
        source.matches("排版失败").count() >= 2,
        "按行与整块两条 shape 路径都要记录失败详情"
    );
}

/// 现象：`==x==` 的底色在正文里一直没画出来——run 上的 background_color
/// 不被 GPUI 的 paint_line 消费，文本元素只显式画了行内代码底色。
/// 断言：普通段落画一帧后，标记文本的底色四边形确实被绘制。
#[gpui::test]
async fn highlighted_span_paints_a_background_quad(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::ui::init(cx);
    });
    let (block, cx) = cx.add_window_view(|_, cx| {
        Block::with_record(
            cx,
            BlockRecord::new(
                BlockKind::Paragraph,
                InlineTextTree::from_markdown("前缀 ==标记文本== 后缀"),
            ),
        )
    });
    let before = super::probe::mark_background_quads();
    for _ in 0..2 {
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
    }
    let painted = super::probe::mark_background_quads() - before;
    assert!(painted > 0, "==标记文本== 应铺出底色四边形，实际 {painted} 个");
    let quad = super::probe::last_mark_background().expect("底色四边形的几何");
    block.read_with(cx, |block, _| {
        let line = block
            .last_layout
            .as_ref()
            .and_then(|lines| lines.first())
            .expect("正文应完成排版");
        let start = "前缀 ".len();
        let end = "前缀 标记文本".len();
        let expected_width = line.unwrapped_layout.x_for_index(end)
            - line.unwrapped_layout.x_for_index(start);
        assert!(
            (f32::from(quad.size.width) - f32::from(expected_width)).abs() < 1.0,
            "底色要盖住 == 之间的文字：实际宽 {}，期望 {}",
            f32::from(quad.size.width),
            f32::from(expected_width)
        );
        assert!(
            (f32::from(quad.size.height) - f32::from(block.last_line_height)).abs() < 0.5,
            "底色应铺满一行高：实际 {}，期望 {}",
            f32::from(quad.size.height),
            f32::from(block.last_line_height)
        );
    });
}

#[gpui::test]
fn audit_txt_edits_only_shape_the_changed_hard_line(cx: &mut TestAppContext) {
    let (block, view) = plain_multiline_window(cx);
    super::probe::SHAPED_LINES.set(0);
    block.update(view, |block, cx| {
        block.replace_text_in_visible_range(0..0, "字", None, false, cx);
    });
    view.update(|window, cx| window.draw(cx).clear(cx));
    let shaped = super::probe::SHAPED_LINES.get();
    assert!((1..=3).contains(&shaped), "局部改字后提交 {shaped} 条硬行排版");
    assert!(block.read_with(view, |block, _| block.display_text().starts_with("字正文")));
}

#[gpui::test]
fn audit_txt_paint_skips_hard_lines_below_viewport(cx: &mut TestAppContext) {
    let (_, view) = plain_multiline_window(cx);
    super::probe::PAINTED_LINES.set(0);
    view.update(|window, cx| window.draw(cx).clear(cx));
    let painted = super::probe::PAINTED_LINES.get();
    assert!((1..100).contains(&painted), "一屏绘制了 {painted} 条硬行");
}

fn plain_multiline_window(cx: &mut TestAppContext) -> (gpui::Entity<Block>, &mut VisualTestContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::ui::init(cx);
    });
    let (block, view) = cx.add_window_view(|_, cx| {
        let mut block = Block::with_record(cx, BlockRecord::with_plain_text(
            BlockKind::CodeBlock { language: Some("text".into()) }, &"正文\n".repeat(512),
        ));
        block.set_source_document_mode();
        block
    });
    for _ in 0..2 {
        view.update(|window, cx| window.draw(cx).clear(cx));
        view.run_until_parked();
    }
    (block, view)
}

#[gpui::test]
fn audit_perf05_soft_wrapped_prose_submits_only_viewport_glyphs(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::i18n::I18nManager::init(cx);
        crate::theme::ThemeManager::init(cx);
        crate::ui::init(cx);
    });
    let (block, view) = cx.add_window_view(|_, cx| {
        Block::with_record(
            cx,
            BlockRecord::with_plain_text(BlockKind::Paragraph, &"中文 glyph 👩‍💻 ".repeat(2048)),
        )
    });
    block.update_in(view, |block, window, cx| {
        block.focus_handle.focus(window, cx)
    });
    for _ in 0..2 {
        view.update(|window, cx| window.draw(cx).clear(cx));
        view.run_until_parked();
    }
    super::probe::PAINTED_GLYPHS.set(0);
    view.update(|window, cx| window.draw(cx).clear(cx));
    let submitted = super::probe::PAINTED_GLYPHS.get();
    let rows = block.read_with(view, |block, _| {
        block.last_layout.as_ref().unwrap()[0].wrap_boundaries.len() + 1
    });
    eprintln!("软折行数 {rows}，提交字形 {submitted}");
    assert!(rows > 128);
    assert!((1..7000).contains(&submitted), "重绘仍然提交了整条软折行");
}
