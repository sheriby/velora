use super::*;

mod tests {
    use super::{
        inline_code_font_size, inline_display_font_size,
        numbered_list_marker, promotes_inline_images, wikilink_target,
    };
    use crate::components::{BlockRecord, InlineScript, InlineSpan, InlineStyle};
    use gpui::AppContext;

    #[gpui::test]
    async fn table_column_layout_memo_skips_remeasure(cx: &mut TestAppContext) {
        use crate::components::markdown::table::parse_table_region;
        let cx = cx.add_empty_window();
        cx.update(|window, cx| {
            crate::theme::ThemeManager::init(cx);
        // 块里现在有 Kit 按钮：渲染前先把 Kit 主题桥接起来。
        crate::ui::init(cx);
            let theme = cx.global::<super::ThemeManager>().current_arc();
            let table_for = |cells: [&str; 2]| {
                let source = format!("| {} | x |\n| --- | --- |\n| {} | y |", cells[0], cells[1]);
                let lines: Vec<String> = source.lines().map(str::to_string).collect();
                parse_table_region(&lines).expect("table parses")
            };

            let block = cx.new(|cx| {
                Block::with_record(cx, BlockRecord::table(table_for(["a", "1"])))
            });

            let first = block.update(cx, |block, cx| {
                block.cached_table_column_layout(760.0, &theme, window, cx)
            });
            assert!(first.is_some());

            // 篡改备忘值：同键再次调用必须原样返回备忘值，证明没有重测。
            block.update(cx, |block, _cx| {
                if let Some(memo) = block.column_layout_memo.as_mut() {
                    memo.layout =
                        crate::components::TableColumnLayout::equal(2);
                }
            });
            let second = block.update(cx, |block, cx| {
                block.cached_table_column_layout(760.0, &theme, window, cx)
            });
            assert_eq!(second.unwrap().fraction(0), 0.5, "同键调用应命中备忘而非重测");

            // 表内容变化：备忘必须被替换成基于新内容的条目（按列指纹记账）。
            block.update(cx, |block, cx| {
                let changed = table_for(["much_wider_column", "2"]);
                block.record.table = Some(changed.clone().into());
                block.cached_table_column_layout(760.0, &theme, window, cx);
                let memo = block
                    .column_layout_memo()
                    .expect("测量后应写入备忘");
                let expected = crate::components::markdown::table::column_content_fingerprints(&changed);
                assert_eq!(
                    memo.column_fingerprints, expected,
                    "表内容变化后备忘必须换上新指纹"
                );
            });
        });
    }

    #[test]
    fn numbered_list_marker_writes_the_delimiter_the_item_was_parsed_with() {
        // 显示也要照原文的写法：用户写的是 `1)`，屏上不该变成 `1.`。
        // 没记过的按规范写点号。
        assert_eq!(numbered_list_marker(0, 1, '.'), "1.");
        assert_eq!(numbered_list_marker(0, 12, ')'), "12)");
        assert_eq!(numbered_list_marker(1, 2, ')'), "b)");
        assert_eq!(numbered_list_marker(2, 4, ')'), "\u{2163})");
    }

    /// 编辑一格只重测那一列（评审 P145）：列内容指纹未变的列沿用备忘首选
    /// 宽，不再为它们付 shape。100 行×30 列的表格里敲一个字符，旧实现要
    /// 重测全部 3000 格。
    #[gpui::test]
    async fn table_column_edit_remeasures_only_the_changed_column(cx: &mut TestAppContext) {
        use crate::components::markdown::table::parse_table_region;
        let cx = cx.add_empty_window();
        cx.update(|window, cx| {
            crate::theme::ThemeManager::init(cx);
            // 块里现在有 Kit 按钮：渲染前先把 Kit 主题桥接起来。
            crate::ui::init(cx);
            let theme = cx.global::<super::ThemeManager>().current_arc();
            let lines: Vec<String> = "| a | b |\n| --- | --- |\n| one | two |"
                .lines()
                .map(str::to_string)
                .collect();
            let block = cx.new(|cx| {
                Block::with_record(
                    cx,
                    BlockRecord::table(parse_table_region(&lines).expect("table parses")),
                )
            });

            block.update(cx, |block, cx| {
                block.cached_table_column_layout(760.0, &theme, window, cx);
            });
            let baseline = block.read_with(cx, |block, _| block.column_columns_measured);
            assert_eq!(baseline, 2, "首次测量按列记账：两列都要量");

            // 只改第二列的一格：只有第二列该重测。
            block.update(cx, |block, cx| {
                if let Some(table) = block.record.table.as_mut().map(std::sync::Arc::make_mut) {
                    table.rows[0][1] = crate::components::InlineTextTree::plain("much wider cell");
                }
                block.cached_table_column_layout(760.0, &theme, window, cx);
            });
            let after_edit = block.read_with(cx, |block, _| block.column_columns_measured);
            assert_eq!(
                after_edit - baseline,
                1,
                "只该重测被编辑的那一列，实际重测了 {} 列",
                after_edit - baseline
            );

            // 内容再无变化：备忘整帧命中，列计数不再涨。
            block.update(cx, |block, cx| {
                block.cached_table_column_layout(760.0, &theme, window, cx);
            });
            assert_eq!(
                block.read_with(cx, |block, _| block.column_columns_measured),
                after_edit,
                "同键调用应整帧命中备忘"
            );
        });
    }

    #[test]
    fn inline_code_content_never_becomes_an_image_widget() {
        let code = InlineStyle {
            code: true,
            ..InlineStyle::default()
        };
        assert!(!promotes_inline_images("![alt](path){width=NN%}", &code));
        assert!(promotes_inline_images("![alt](path)", &InlineStyle::default()));
    }

    #[test]
    fn inline_code_uses_the_code_font_size_while_scripts_shrink() {
        // 行内代码跟随「代码块字体大小」设置，显示态与编辑态同字号，
        // 点击含行内代码的行不得出现字号跳变。
        let span_with = |style: InlineStyle| InlineSpan {
            range: 0..1,
            style,
            html_style: None,
            link: None,
            footnote: None,
            math: None,
        };
        let code_span = span_with(InlineStyle {
            code: true,
            ..InlineStyle::default()
        });
        // 正文块：本块字号与主题正文相同，行内代码就是设置里的那个值。
        assert_eq!(inline_display_font_size(&code_span, 16.0, 13.0, 16.0), 13.0);
        // 标题：正文被放大到两倍，代码同比放大（不跟就会在 H1/H2 里变成一小撮）。
        assert_eq!(inline_display_font_size(&code_span, 32.0, 13.0, 16.0), 26.0);
        let superscript = span_with(InlineStyle {
            script: InlineScript::Superscript,
            ..InlineStyle::default()
        });
        assert_eq!(inline_display_font_size(&superscript, 16.0, 13.0, 16.0), 11.52);
        let plain = span_with(InlineStyle::default());
        assert_eq!(inline_display_font_size(&plain, 16.0, 13.0, 16.0), 16.0);
    }

    #[test]
    fn inline_code_size_follows_the_block_font_size() {
        // 正文块比值 1：取值与用户设置一致。
        assert_eq!(inline_code_font_size(15.0, 17.0, 17.0), 15.0);
        // H1 36（正文 17）：15×36/17。
        assert!((inline_code_font_size(15.0, 36.0, 17.0) - 31.764_706).abs() < 0.001);
        // H6 14：比正文小，也同比缩。
        assert!((inline_code_font_size(15.0, 14.0, 17.0) - 12.352_941).abs() < 0.001);
        // 主题可自定义：正文号是 0 时不许除出无穷大，也不许小于 1px。
        assert_eq!(inline_code_font_size(15.0, 36.0, 0.0), 15.0);
        assert_eq!(inline_code_font_size(0.0, 36.0, 17.0), 1.0);
    }

    #[test]
    fn wikilink_target_extracts_trimmed_target() {
        assert_eq!(
            wikilink_target("[[meeting notes]]"),
            Some("meeting notes".to_string())
        );
        assert_eq!(
            wikilink_target("前缀 [[note]] 后缀"),
            Some("note".to_string())
        );
        assert_eq!(wikilink_target("[[ ]]"), None);
        assert_eq!(wikilink_target("no brackets"), None);
    }

    use super::{
        HtmlComputedStyle, html_node_visual_style, inline_word_chunks,
    };
    use crate::components::{Block, BlockKind, InlineTextTree, parse_html_document};
    use crate::i18n::I18nManager;
    use crate::theme::{Theme, ThemeManager};
    use gpui::{Hsla, Rgba, TestAppContext, px};

    #[test]
    fn table_axis_highlight_keeps_grid_and_header_distinct() {
        use crate::components::TableAxisHighlight;
        for theme in [Theme::forest_theme(), Theme::light_theme(), Theme::default_theme()] {
            for highlight in [TableAxisHighlight::Preview, TableAxisHighlight::Selected] {
                let colors = &theme.colors;
                let (body, border) = super::table_cell_colors(colors.table_cell_bg, highlight, false, colors);
                let (header, _) = super::table_cell_colors(colors.table_header_bg, highlight, false, colors);
                assert_eq!(border, colors.table_border, "列高亮必须保留网格线");
                assert_ne!(body, header, "选中列也应保留表头与正文的层次");
                assert_ne!(body, border, "网格线不能与背景融成一片");
            }
        }
    }

    fn assert_color_near(color: Hsla, red: u8, green: u8, blue: u8, alpha: u8) {
        let color = Rgba::from(color);
        let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as i16;
        assert!((channel(color.r) - red as i16).abs() <= 1);
        assert!((channel(color.g) - green as i16).abs() <= 1);
        assert!((channel(color.b) - blue as i16).abs() <= 1);
        assert!((channel(color.a) - alpha as i16).abs() <= 1);
    }

    #[test]
    fn inline_word_chunks_split_text_runs_for_wrapping() {
        // Plain runs split per word so the flex-wrap row can break between
        // words and keep neighboring inline math on the same visual line.
        assert_eq!(
            inline_word_chunks("Fusce x malesuada", false, false),
            vec!["Fusce ", "x ", "malesuada"],
        );
        // Trailing whitespace stays attached so spacing survives the split.
        assert_eq!(inline_word_chunks("end ", false, false), vec!["end "]);
        assert!(inline_word_chunks("", false, false).is_empty());
    }

    #[test]
    fn inline_word_chunks_keep_boxed_runs_whole() {
        // Inline code and background highlights keep their box continuous.
        assert_eq!(
            inline_word_chunks("let x = 2", true, false),
            vec!["let x = 2"],
        );
        assert_eq!(
            inline_word_chunks("highlighted text", false, true),
            vec!["highlighted text"],
        );
    }

    #[test]
    fn html_render_style_inherits_color_and_font_size() {
        let theme = Theme::default_theme();
        let doc = parse_html_document(
            "<div style=\"color:blue; font-size:20px\"><span style=\"font-size:120%\">x</span></div>",
        );
        let root = HtmlComputedStyle::root(&theme);
        let parent = html_node_visual_style(&doc.nodes[0], root, &theme);
        let child = html_node_visual_style(&doc.nodes[0].children[0], parent.computed, &theme);

        assert_color_near(parent.computed.color, 0, 0, 255, 255);
        assert_color_near(child.computed.color, 0, 0, 255, 255);
        assert!((child.computed.font_size - 24.0).abs() < 0.01);
    }

    #[test]
    fn html_render_style_overrides_link_and_mark_defaults() {
        let theme = Theme::default_theme();
        let link_doc = parse_html_document("<a style=\"color:red\">x</a>");
        let link_style =
            html_node_visual_style(&link_doc.nodes[0], HtmlComputedStyle::root(&theme), &theme);
        assert_color_near(link_style.computed.color, 255, 0, 0, 255);

        let mark_doc = parse_html_document("<mark style=\"background-color:#123\">x</mark>");
        let mark_style =
            html_node_visual_style(&mark_doc.nodes[0], HtmlComputedStyle::root(&theme), &theme);
        assert_color_near(mark_style.background.unwrap(), 0x11, 0x22, 0x33, 0xff);
    }

    #[test]
    fn html_render_style_does_not_inherit_background_color() {
        let theme = Theme::default_theme();
        let doc =
            parse_html_document("<div style=\"background-color:#112233\"><span>child</span></div>");
        let root = HtmlComputedStyle::root(&theme);
        let parent = html_node_visual_style(&doc.nodes[0], root, &theme);
        let child = html_node_visual_style(&doc.nodes[0].children[0], parent.computed, &theme);

        assert_color_near(parent.background.unwrap(), 0x11, 0x22, 0x33, 0xff);
        assert!(child.background.is_none());
    }

    #[gpui::test]
    async fn code_language_input_sits_in_header_above_code(cx: &mut TestAppContext) {
        cx.update(|cx| {
            I18nManager::init(cx);
            ThemeManager::init(cx);
        // 块里现在有 Kit 按钮：渲染前先把 Kit 主题桥接起来。
        crate::ui::init(cx);
        });
        let (block, cx) = cx.add_window_view(|_window, cx| {
            Block::with_record(
                cx,
                BlockRecord::new(
                    BlockKind::CodeBlock {
                        language: Some("rust".into()),
                    },
                    InlineTextTree::plain("fn main() {}\n"),
                ),
            )
        });

        cx.update(|window, cx| {
            block.update(cx, |block, cx| {
                block.focus_handle.focus(window, cx);
            });
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();

        let (text_bounds, language_bounds) = block.read_with(cx, |block, _cx| {
            (
                block.last_bounds.expect("code text should render"),
                block
                    .code_language_last_bounds
                    .expect("language input should render"),
            )
        });
        assert!(language_bounds.left() > text_bounds.left());
        assert!(language_bounds.bottom() < text_bounds.top());
        let copy_bounds = cx.debug_bounds("code-copy-button").expect("顶部复制按钮");
        assert!(language_bounds.right() < copy_bounds.left());
        assert!(language_bounds.size.width <= px(156.0));
    }
    /// 装饰必须在链接/脚注的提前 return 之前应用：排在后面时这两个分支
    /// 永远拿不到下划线，条件里的 link/footnote 判据成了死代码。
    #[test]
    fn mixed_inline_visual_path_applies_decoration_before_early_returns() {
        let source = include_str!("inline_visuals.rs");
        let start = source
            .find("fn render_inline_text_segment")
            .expect("混合路径的分段渲染函数");
        let body = &source[start..];
        let underline = body.find(".underline()").expect("混合路径没有下划线样式");
        let hover_branch = body.find("InlineHoverTarget::for_span").expect("引用悬停分支");
        assert!(
            underline < hover_branch,
            "下划线应在脚注/链接的提前 return 之前应用"
        );
    }

    /// 混合可视路径（带行内公式/上下标的段落）必须应用斜体与删除线：
    /// 这两条样式曾经只存在于 run 路径，聚焦前后外观跳变。
    #[test]
    fn mixed_inline_visual_path_applies_italic_and_strikethrough() {
        let source = include_str!("inline_visuals.rs");
        assert!(
            source.contains(".italic()"),
            "混合可视路径没有斜体样式"
        );
        assert!(
            source.contains(".line_through()"),
            "混合可视路径没有删除线样式"
        );
    }
/// 中文没有空格：整段若是一个 flex 项，超宽后会在项内换行、把相邻的行内
/// 公式/图片整体挤到下一行。长 CJK 段要按字素簇限量切成可折行的块；
/// 拉丁长词保持原样。
#[test]
fn inline_word_chunks_split_cjk_runs_into_wrappable_pieces() {
    let text = "中文整段没有空格的一句话需要按字素折行";
    let chunks = inline_word_chunks(text, false, false);
    assert!(chunks.len() > 1, "中文长段应切成可折行的块: {chunks:?}");
    assert!(
        chunks.iter().all(|chunk| chunk.chars().count() <= 12),
        "每块不超过 12 个字素: {chunks:?}"
    );
    assert_eq!(chunks.concat(), text, "切分不该丢字或改字");
    assert_eq!(
        inline_word_chunks("unbreakableidentifier", false, false),
        vec!["unbreakableidentifier"],
        "拉丁长词不在词内断开"
    );
    assert_eq!(inline_word_chunks("a b", false, false), vec!["a ", "b"]);
}
}
