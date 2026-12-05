use super::common::*;

fn inline_preview_hit_point(
    editor: &gpui::Entity<Editor>,
    view: &mut VisualTestContext,
    footnote: bool,
) -> gpui::Point<gpui::Pixels> {
    editor.read_with(view, |editor, cx| {
        let block = editor.document.first_root().expect("正文首块").read(cx);
        let span = block.inline_spans().iter()
            .find(|span| if footnote { span.footnote.is_some() } else { span.link.is_some() })
            .expect("正文里的引用");
        let bounds = block.last_bounds.expect("正文已布局");
        let line = block.last_layout.as_ref().and_then(|lines| lines.first()).expect("文本行");
        let left = line.unwrapped_layout.x_for_index(span.range.start);
        let right = line.unwrapped_layout.x_for_index(span.range.end);
        gpui::point(bounds.left() + (left + right) / 2.0, bounds.top() + block.last_line_height / 2.0)
    })
}

#[gpui::test]
fn reading_mode_previews_the_body_of_a_footnote(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let markdown = "脚注[^note]\n\n[^note]: **定义正文**";
    let (editor, view) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, markdown.into(), None));
    editor.update(view, |editor, cx| editor.toggle_reading_mode(cx));
    redraw(view);
    let target = inline_preview_hit_point(&editor, view, true);
    view.simulate_mouse_move(target, None, Modifiers::none());
    view.executor().advance_clock(Duration::from_secs(1));
    view.run_until_parked();
    redraw(view);
    assert!(view.debug_bounds("inline-reference-preview-excerpt").is_some(), "悬停脚注应显示定义正文");
    view.simulate_mouse_move(gpui::point(px(4.0), px(4.0)), None, Modifiers::none());
    view.executor().advance_clock(Duration::from_secs(1));
    view.run_until_parked();
    redraw(view);
    assert!(view.debug_bounds("inline-reference-preview-excerpt").is_none(), "移开后应收起预览");
    assert_eq!(editor.read_with(view, |editor, _| editor.buffer.text()), markdown);
}

#[gpui::test]
fn hovering_a_reference_link_previews_its_local_markdown(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let target_file = temp_markdown_path("悬浮预览的目标");
    fs::write(&target_file, "# 另一节\n\n第一节的内容\n\n## 目标\n\n要看的段落").expect("写入目标");
    cx.on_quit({ let target_file = target_file.clone(); move || fs::remove_file(target_file).expect("清理目标") });
    let reference = target_file.file_name().expect("目标文件名").to_string_lossy();
    let markdown = format!("[来源][ref]\n\n[ref]: <{reference}#目标>");
    let source_file = temp_markdown_path("悬浮预览的来源");
    let (editor, view) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, markdown.clone(), Some(source_file.clone())));
    redraw(view);
    let target = inline_preview_hit_point(&editor, view, false);
    view.simulate_mouse_move(target, None, Modifiers::none());
    view.executor().advance_clock(Duration::from_secs(1));
    view.run_until_parked();
    redraw(view);
    assert!(view.debug_bounds("inline-reference-preview-excerpt").is_some(), "悬停引用链接应显示目标文件摘录");
    assert_eq!(editor.read_with(view, |editor, _| editor.file_path.clone()), Some(source_file));
}

#[gpui::test]
async fn review_footnote_references_inside_table_cells_resolve(cx: &mut TestAppContext) {
    // 表格格子不在可见块树内，脚注注册表曾漏扫它们。
    let source = "| [^a] |\n| --- |\n| [^a] |\n\n[^a]: 注释";
    let editor = cx.new(|cx| Editor::from_markdown(cx, source.into(), None));
    editor.read_with(cx, |editor, cx| {
        let runtime = editor.document.first_root().unwrap().read(cx).table_runtime.as_ref().unwrap().clone();
        for cell in [&runtime.header[0], &runtime.rows[0][0]] {
            let block = cell.read(cx);
            assert_eq!(block.inline_footnote_hit_at(0).map(|hit| hit.ordinal), Some(1));
            assert_eq!(block.display_text(), "¹");
        }
    });
}

#[gpui::test]
async fn root_level_footnotes_number_by_first_reference_and_render_in_place(
    cx: &mut TestAppContext,
) {
    let markdown = [
        "Here is a footnote reference.[^1]",
        "",
        "Here is another footnote reference.[^longnote]",
        "",
        "A footnote can appear after multiple paragraphs, lists, and code blocks.",
        "",
        "[^1]: Footnote text.",
        "",
        "[^longnote]: Footnote text with **bold**, `code`, and a nested list:",
        "    - item 1",
        "    - item 2",
        "    ",
        "    Second paragraph in the footnote.",
    ]
    .join("\n");
    let canonical_markdown = [
        "Here is a footnote reference.[^1]",
        "",
        "Here is another footnote reference.[^longnote]",
        "",
        "A footnote can appear after multiple paragraphs, lists, and code blocks.",
        "",
        "[^1]: Footnote text.",
        "",
        "[^longnote]: Footnote text with **bold**, `code`, and a nested list:",
        "",
        "    - item 1",
        "    - item 2",
        "",
        "    Second paragraph in the footnote.",
    ]
    .join("\n");
    let editor = cx.new(|cx| Editor::from_markdown(cx, markdown.clone(), None));

    editor.read_with(cx, |editor, cx| {
        let visible = editor.document.visible_blocks();

        let first_ref = visible
            .iter()
            .find(|visible| {
                visible
                    .entity
                    .read(cx)
                    .display_text()
                    .contains("Here is a footnote reference.")
            })
            .expect("first footnote reference")
            .entity
            .clone();
        assert_eq!(
            first_ref.read(cx).display_text(),
            format!("Here is a footnote reference.{}", superscript_ordinal(1))
        );

        let second_ref = visible
            .iter()
            .find(|visible| {
                visible
                    .entity
                    .read(cx)
                    .display_text()
                    .contains("Here is another footnote reference.")
            })
            .expect("second footnote reference")
            .entity
            .clone();
        assert_eq!(
            second_ref.read(cx).display_text(),
            format!(
                "Here is another footnote reference.{}",
                superscript_ordinal(2)
            )
        );

        let footnote_defs = visible
            .iter()
            .filter_map(|visible| {
                let block = visible.entity.read(cx);
                (block.kind() == BlockKind::FootnoteDefinition).then_some(visible.entity.clone())
            })
            .collect::<Vec<_>>();
        assert_eq!(footnote_defs.len(), 2);
        assert_eq!(footnote_defs[0].read(cx).display_text(), "1");
        assert_eq!(
            footnote_defs[0].read(cx).footnote_definition_ordinal(),
            Some(1)
        );
        assert_eq!(footnote_defs[1].read(cx).display_text(), "longnote");
        assert_eq!(
            footnote_defs[1].read(cx).footnote_definition_ordinal(),
            Some(2)
        );

        assert_eq!(editor.document.markdown_text(cx), canonical_markdown);
    });
}

#[gpui::test]
async fn callout_footnotes_number_and_render_in_place(cx: &mut TestAppContext) {
    let markdown = [
        "> [!WARNING]",
        "> Callout footnote reference.[^final]",
        "> ",
        "> [^final]: Nested footnote text.",
        "> Tail paragraph.",
    ]
    .join("\n");
    let editor = cx.new(|cx| Editor::from_markdown(cx, markdown.clone(), None));

    editor.read_with(cx, |editor, cx| {
        let visible = editor.document.visible_blocks();

        let reference_block = visible
            .iter()
            .find(|visible| {
                visible
                    .entity
                    .read(cx)
                    .display_text()
                    .contains("Callout footnote reference.")
            })
            .expect("callout footnote reference")
            .entity
            .clone();
        assert_eq!(
            reference_block.read(cx).display_text(),
            format!("Callout footnote reference.{}", superscript_ordinal(1))
        );

        let definition = visible
            .iter()
            .find(|visible| visible.entity.read(cx).kind() == BlockKind::FootnoteDefinition)
            .expect("callout footnote definition")
            .entity
            .clone();
        assert_eq!(definition.read(cx).display_text(), "final");
        assert_eq!(definition.read(cx).quote_depth, 1);
        assert_eq!(definition.read(cx).footnote_definition_ordinal(), Some(1));
        assert_eq!(editor.document.markdown_text(cx), markdown);
    });
}

#[gpui::test]
async fn root_reference_binds_to_nested_quote_footnote_definition(cx: &mut TestAppContext) {
    let markdown = "Root reference.[^note]\n\n> [^note]: Nested quote footnote".to_string();
    let editor = cx.new(|cx| Editor::from_markdown(cx, markdown.clone(), None));

    editor.read_with(cx, |editor, cx| {
        let visible = editor.document.visible_blocks();

        let root_reference = visible
            .iter()
            .find(|visible| visible.entity.read(cx).quote_depth == 0)
            .expect("root reference block")
            .entity
            .clone();
        assert_eq!(
            root_reference.read(cx).display_text(),
            format!("Root reference.{}", superscript_ordinal(1))
        );

        let definition = visible
            .iter()
            .find(|visible| visible.entity.read(cx).kind() == BlockKind::FootnoteDefinition)
            .expect("nested quote footnote definition")
            .entity
            .clone();
        assert_eq!(definition.read(cx).display_text(), "note");
        assert_eq!(definition.read(cx).quote_depth, 1);
        assert_eq!(definition.read(cx).footnote_definition_ordinal(), Some(1));
        assert_eq!(editor.document.markdown_text(cx), markdown);
    });
}

#[gpui::test]
async fn unresolved_footnote_reference_stays_literal_and_unlinked(cx: &mut TestAppContext) {
    let markdown = "Missing footnote[^missing].".to_string();
    let editor = cx.new(|cx| Editor::from_markdown(cx, markdown.clone(), None));

    editor.read_with(cx, |editor, cx| {
        let block = editor
            .document
            .first_root()
            .expect("root paragraph")
            .clone();
        assert_eq!(block.read(cx).display_text(), markdown);
        assert!(
            block
                .read(cx)
                .inline_footnote_hit_at("Missing footnote".len())
                .is_none()
        );
        assert!(editor.footnote_registry.binding("missing").is_none());
        assert_eq!(editor.document.markdown_text(cx), markdown);
    });
}


/// 定义键取自标题的可见文本、引用键取自解析器的脚注 id：两边都要走同一次
/// 反转义。转义 id 与普通 id 交叉引用时都必须绑定成功，不能静默降级。
#[gpui::test]
async fn escaped_footnote_ids_bind_between_definition_and_reference(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    // 两侧写法一致（都带转义）时按同一把尺绑定；转义与非转义是两个字面 id，
    // 与解析器口径一致，不做隐式归一。
    for source in ["引用[^a\\*b]\n\n[^a\\*b]: 注"] {
        let editor = cx.new(|cx| Editor::from_markdown(cx, source.to_string(), None));
        editor.read_with(cx, |editor, cx| {
            let reference = editor
                .document
                .visible_blocks()
                .iter()
                .find(|visible| visible.entity.read(cx).display_text().contains("引用"))
                .expect("引用块")
                .entity
                .clone();
            assert!(
                reference
                    .read(cx)
                    .display_text()
                    .chars()
                    .any(|ch| ('¹'..='⁹').contains(&ch)),
                "{source:?} 的引用没有解析成脚注：{:?}",
                reference.read(cx).display_text()
            );
            let definition = editor
                .document
                .visible_blocks()
                .iter()
                .find(|visible| visible.entity.read(cx).kind() == BlockKind::FootnoteDefinition)
                .expect("定义块")
                .entity
                .clone();
            assert!(
                definition.read(cx).footnote_definition_ordinal().is_some(),
                "{source:?} 的定义没有绑上序号"
            );
        });
    }
}
