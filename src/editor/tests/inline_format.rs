//! 行内格式（加粗/斜体/下划线/删除线/行内代码/上标/下标/标记文本）在**编辑器层**的那一条入口。
//!
//! 选区横跨多个块时，行内样式只能成立在自己的块里（markdown 的行内语法本来就不跨块），
//! 所以这条入口按可见块切成几段分别处理，并且只开一个撤销组。快捷键、后面的选中工具栏
//! 和右键菜单共用它，三者行为必须一致。

use super::common::*;
use crate::components::{BoldSelection, InlineFormat};
use gpui::Entity;

const TWO_PARAGRAPHS: &str = "alpha one\n\nbeta two\n";
const THREE_PARAGRAPHS: &str = "alpha one\n\nbeta two\n\ngamma three\n";

fn visible_block(
    editor: &Entity<Editor>,
    index: usize,
    cx: &mut VisualTestContext,
) -> Entity<Block> {
    editor.read_with(cx, |editor, _cx| {
        editor.document.visible_blocks()[index].entity.clone()
    })
}

/// 让某个块成为编辑目标：走真实的 `focus_block` 通道，再抽一帧把焦点落进渲染树。
fn focus_block_at(editor: &Entity<Editor>, index: usize, cx: &mut VisualTestContext) {
    let block = visible_block(editor, index, cx);
    editor.update(cx, |editor, _cx| editor.focus_block(block.entity_id()));
    redraw(cx);
}

fn select(
    editor: &Entity<Editor>,
    index: usize,
    range: std::ops::Range<usize>,
    cx: &mut VisualTestContext,
) {
    visible_block(editor, index, cx).update(cx, |block, _cx| block.selected_range = range);
}

fn buffer_text(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> String {
    editor.read_with(cx, |editor, _cx| editor.buffer.text())
}

const CRITIC_MARKUP: &str = "前{==重点==}{>>批注<<}后";

#[gpui::test]
fn critic_markup_readme_uses_a_right_margin_bubble_without_exposing_note_text(cx: &mut TestAppContext) {
    use crate::config::EditorSettings;

    init_editor_test_app(cx);
    cx.update(|cx| EditorSettings::set_critic_markup_in_memory(cx, true));
    let source = include_str!("../../../fixtures/regressions/critic-markup-readme.md");
    let paragraph = source.strip_prefix("{==").unwrap().split_once("==}{>>").unwrap().0;
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, source.into(), None));
    cx.simulate_resize(gpui::size(px(1450.0), px(900.0)));
    cx.update(|window, _| window.activate_window());
    redraw(cx);
    focus_block_at(&editor, 0, cx);
    let block = visible_block(&editor, 0, cx);

    for selected in ["Velora".len().."Velora".len(), 0.."Velora is a native Markdown editor".len()] {
        block.update(cx, |block, cx| {
            block.selected_range = block.clean_range_to_display_range(selected);
            cx.notify();
        });
        redraw(cx);
        block.read_with(cx, |block, _| {
            assert_eq!(block.display_text(), paragraph);
        });
    }
    assert_eq!(buffer_text(&editor, cx), source);
    let bubble = cx.debug_bounds("annotation-bubble").expect("右侧应显示批注气泡");
    let prose = block.read_with(cx, |block, _| block.last_bounds.unwrap());
    assert!(bubble.left() >= prose.right());
    assert!(bubble.right() <= px(1450.0));

    cx.simulate_click(bubble.center(), Modifiers::none());
    redraw(cx);
    let composer = cx.debug_bounds("annotation-editor").expect("应显示多行批注输入区");
    assert!(composer.size.height > px(90.0), "批注输入区应容纳多行");
    assert!(editor.read_with(cx, |editor, _| editor.modal_is_open()));
    cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-a" } else { "ctrl-a" });
    cx.simulate_input("第一行");
    cx.simulate_keystrokes("enter enter");
    cx.simulate_input("末行");
    assert_eq!(buffer_text(&editor, cx), source, "换行不能提交");
    redraw(cx);
    let save = cx.debug_bounds("annotation-save").unwrap();
    cx.simulate_click(save.center(), Modifiers::none());
    redraw(cx);
    let updated = source.replace("test test", "第一行<br><br>末行");
    assert_eq!(buffer_text(&editor, cx), updated);
    assert_eq!(block.read_with(cx, |block, _| block.display_text().to_string()), paragraph);
    let multiline = cx.debug_bounds("annotation-bubble").unwrap();
    assert!(multiline.size.height > bubble.size.height, "多行批注的气泡应随正文长高");
    cx.simulate_click(multiline.center(), Modifiers::none());
    redraw(cx);
    cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-a cmd-c" } else { "ctrl-a ctrl-c" });
    let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied.as_deref(), Some("第一行\n\n末行"));
    cx.simulate_keystrokes("escape");
    redraw(cx);
    cx.dispatch_action(crate::components::Undo);
    redraw(cx);
    assert_eq!(buffer_text(&editor, cx), source);

    let bubble = cx.debug_bounds("annotation-bubble").unwrap();
    cx.simulate_click(bubble.center(), Modifiers::none());
    redraw(cx);
    cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-a" } else { "ctrl-a" });
    let long_note = "长批注应在右侧气泡里自然折行。".repeat(4);
    cx.simulate_input(&long_note);
    cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-enter" } else { "ctrl-enter" });
    redraw(cx);
    assert_eq!(buffer_text(&editor, cx), source.replace("test test", &long_note));
    let wrapped = cx.debug_bounds("annotation-bubble").unwrap();
    assert!(wrapped.size.height > bubble.size.height, "长批注应自动折行");

    cx.simulate_resize(gpui::size(px(680.0), px(900.0)));
    redraw(cx);
    let narrow = cx.debug_bounds("annotation-bubble").unwrap();
    assert!(narrow.left() >= px(0.0) && narrow.right() <= px(680.0));
    assert!(narrow.size.width < wrapped.size.width);
    let narrow_prose = block.read_with(cx, |block, _| block.last_bounds.unwrap());
    assert!(narrow.left() >= narrow_prose.right());
    cx.simulate_click(narrow.center(), Modifiers::none());
    redraw(cx);
    assert!(editor.read_with(cx, |editor, _| editor.modal_is_open()));
}

#[gpui::test]
fn long_annotation_does_not_change_document_layout(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    cx.update(|cx| crate::config::EditorSettings::set_critic_markup_in_memory(cx, true));
    let source = include_str!("../../../fixtures/regressions/critic-markup-readme.md");
    let source = format!("{source}\n## 🖼️ Screenshots\n");
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, source, None));
    cx.simulate_resize(gpui::size(px(1450.0), px(900.0)));
    cx.update(|window, _| window.activate_window());
    redraw(cx);
    focus_block_at(&editor, 0, cx);
    let heading = visible_block(&editor, 1, cx);
    let top = heading.read_with(cx, |block, _| block.last_bounds.unwrap().top());
    let bubble = cx.debug_bounds("annotation-bubble").unwrap();
    cx.simulate_click(bubble.center(), Modifiers::none());
    redraw(cx);
    cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-a" } else { "ctrl-a" });
    cx.simulate_input(&"Velora 是基于 Rust 与 GPUI 构建的原生 Markdown 编辑器。".repeat(5));
    cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-enter" } else { "ctrl-enter" });
    redraw(cx);
    let long_bubble = cx.debug_bounds("annotation-bubble").unwrap();
    let prose_top = visible_block(&editor, 0, cx)
        .read_with(cx, |block, _| block.last_bounds.unwrap().top());
    assert!((long_bubble.top() - prose_top).abs() <= px(12.0), "气泡应对齐被批注文字");
    assert!(long_bubble.size.height > bubble.size.height, "批注预览应显示多行");
    let new_top = heading.read_with(cx, |block, _| block.last_bounds.unwrap().top());
    assert_eq!(new_top, top, "长批注不能把下方标题顶下去");
}

#[gpui::test]
fn adjacent_annotation_bubbles_stack_and_scroll_with_their_anchors(cx: &mut TestAppContext) {
    use gpui::{ElementId, ScrollDelta, point};
    use gpui_kit::test::TestWindowExt as _;

    init_editor_test_app(cx);
    cx.update(|cx| crate::config::EditorSettings::set_critic_markup_in_memory(cx, true));
    let source = format!(
        "{{==首段==}}{{>>{}<<}}\n\n{{==后段==}}{{>>后段的批注<<}}\n\n{}",
        "首段的批注比较长。".repeat(8),
        "供滚动测试的正文。\n\n".repeat(24),
    );
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, source, None));
    cx.simulate_resize(gpui::size(px(1450.0), px(900.0)));
    redraw(cx);
    let first = visible_block(&editor, 0, cx);
    let second = visible_block(&editor, 1, cx);
    let bubble_id = |block: &Entity<Block>, text: &str| {
        ElementId::from((
            ElementId::from(("annotation-bubble", block.entity_id())),
            text.len().to_string(),
        ))
    };
    let first_bubble = bubble_id(&first, "首段");
    let second_bubble = bubble_id(&second, "后段");
    let (before, next) = cx.update(|window, _| {
        (window.find(first_bubble.clone()).bounds(), window.find(second_bubble.clone()).bounds())
    });
    let prose_top = second.read_with(cx, |block, _| block.last_bounds.unwrap().top());
    assert!(before.bottom() > prose_top, "相邻批注对应的正文应保持原来的间距");
    assert!(next.top() >= before.bottom(), "右侧气泡之间不能重叠");

    cx.update(|window, cx| {
        window.scroll(first_bubble.clone(), ScrollDelta::Pixels(point(px(0.0), px(-24.0))), cx)
    });
    redraw(cx);
    let after = cx.update(|window, _| window.find(first_bubble).bounds());
    let next_prose_top = second.read_with(cx, |block, _| block.last_bounds.unwrap().top());
    assert!(next_prose_top < prose_top, "鼠标在气泡上方时仍可滚动正文");
    assert_eq!(after.top() - before.top(), next_prose_top - prose_top);
}

#[gpui::test]
fn annotation_preview_stops_at_four_lines_and_the_editor_retains_the_rest(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    cx.update(|cx| crate::config::EditorSettings::set_critic_markup_in_memory(cx, true));
    let first_four = "第一行\n第二行\n第三行\n第四行";
    let source = format!("{{==正文==}}{{>>{}<<}}", first_four.replace('\n', "<br>"));
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, source, None));
    cx.simulate_resize(gpui::size(px(1450.0), px(900.0)));
    cx.update(|window, _| window.activate_window());
    redraw(cx);
    let four_lines = cx.debug_bounds("annotation-bubble").unwrap();
    cx.simulate_click(four_lines.center(), Modifiers::none());
    redraw(cx);

    let full_note = format!("{first_four}\n第五行\n第六行");
    cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-a" } else { "ctrl-a" });
    cx.simulate_input(&full_note);
    cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-enter" } else { "ctrl-enter" });
    redraw(cx);
    let clipped = cx.debug_bounds("annotation-bubble").unwrap();
    assert_eq!(clipped.size, four_lines.size, "超过四行时便签预览保持原高度");

    cx.simulate_click(clipped.center(), Modifiers::none());
    redraw(cx);
    cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-a cmd-c" } else { "ctrl-a ctrl-c" });
    let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied.as_deref(), Some(full_note.as_str()));
    assert!(editor.read_with(cx, |editor, _| editor.modal_is_open()));
}

#[gpui::test]
fn hovering_truncated_annotation_shows_the_note_without_opening_the_editor(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    cx.update(|cx| crate::config::EditorSettings::set_critic_markup_in_memory(cx, true));
    let source = "{==正文==}{>>第一行<br>第二行<br>第三行<br>第四行<br>被折叠的第五行<<}";
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, source.into(), None));
    cx.simulate_resize(gpui::size(px(1450.0), px(900.0)));
    cx.update(|window, _| window.activate_window());
    redraw(cx);
    let bubble = cx.debug_bounds("annotation-bubble").unwrap();
    assert!(cx.debug_bounds("annotation-preview").is_none());

    cx.simulate_mouse_move(bubble.center(), None, Modifiers::none());
    cx.executor().advance_clock(Duration::from_millis(700));
    redraw(cx);
    let preview = cx.debug_bounds("annotation-preview").expect("悬停在截断的批注上应显示全文");
    assert!(preview.right() <= bubble.left(), "预览应在便签左侧展开");
    assert!(!editor.read_with(cx, |editor, _| editor.modal_is_open()));

    cx.simulate_mouse_move(preview.center(), None, Modifiers::none());
    cx.executor().advance_clock(Duration::from_millis(700));
    redraw(cx);
    assert!(cx.debug_bounds("annotation-preview").is_some(), "鼠标移进预览时应保持打开");

    cx.simulate_mouse_move(gpui::point(px(480.0), px(700.0)), None, Modifiers::none());
    cx.executor().advance_clock(Duration::from_millis(700));
    redraw(cx);
    assert!(cx.debug_bounds("annotation-preview").is_none());
}

#[gpui::test]
fn annotation_context_menu_removes_the_note_and_its_highlight_in_one_undo(cx: &mut TestAppContext) {
    use gpui::ElementId;
    use gpui_kit::test::TestWindowExt as _;

    init_editor_test_app(cx);
    cx.update(|cx| crate::config::EditorSettings::set_critic_markup_in_memory(cx, true));
    let source = "前{==独立高亮==}{==**重点**==}{>>第一行<br>第二行<<}{>>保留这条<<}后{==另一段==}{>>保留这段的批注<<}";
    let deleted = "前{==独立高亮==}**重点**{>>保留这条<<}后{==另一段==}{>>保留这段的批注<<}";
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, source.into(), None));
    cx.simulate_resize(gpui::size(px(1450.0), px(900.0)));
    cx.update(|window, _| window.activate_window());
    redraw(cx);
    focus_block_at(&editor, 0, cx);

    let block = visible_block(&editor, 0, cx);
    let bubble = ElementId::from((
        ElementId::from(("annotation-bubble", block.entity_id())),
        "前独立高亮重点".len().to_string(),
    ));
    cx.update(|window, cx| window.right_click(bubble.clone(), cx));
    redraw(cx);
    assert!(cx.debug_bounds("annotation-context-menu-panel").is_some(), "右键便签应打开批注菜单");
    cx.simulate_keystrokes("down enter");
    redraw(cx);
    assert_eq!(buffer_text(&editor, cx), deleted);
    assert!(cx.update(|window, _| window.try_find(bubble.clone()).is_some()));
    block.read_with(cx, |block, _| {
        let notes = block.record.title.annotation_notes();
        assert_eq!(notes.len(), 2);
        assert_eq!(notes[0].text, "保留这条");
        assert_eq!(notes[1].text, "保留这段的批注");
    });

    cx.dispatch_action(crate::components::Undo);
    redraw(cx);
    assert_eq!(buffer_text(&editor, cx), source);
}

#[test]
fn annotation_multiline_round_trips_through_markdown() {
    use crate::components::markdown::inline::InlineTextTree;

    let text = "首行\n\n末行 <<} <br>";
    let title = InlineTextTree::from_markdown_with_critic_markup("重点", true);
    let updated = title.annotate(0.."重点".len(), Some(text), None).unwrap();
    let markdown = updated.serialize_markdown();
    assert!(!markdown.contains('\n'), "{markdown:?}");
    let reparsed = InlineTextTree::from_markdown_with_critic_markup(&markdown, true);
    assert_eq!(reparsed.annotation_notes()[0].text, text);
    assert_eq!(reparsed.serialize_markdown(), markdown);
}

#[gpui::test]
fn critic_markup_is_literal_by_default(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx.add_window_view(|_window, cx| {
        Editor::from_markdown(cx, CRITIC_MARKUP.to_string(), None)
    });
    visible_block(&editor, 0, cx).read_with(cx, |block, _| {
        assert_eq!(block.record.title.visible_text(), CRITIC_MARKUP);
    });
    assert_eq!(buffer_text(&editor, cx), CRITIC_MARKUP);
}

#[gpui::test]
fn critic_markup_updates_open_documents_without_changing_source(cx: &mut TestAppContext) {
    use crate::config::EditorSettings;

    init_editor_test_app(cx);
    cx.update(|cx| EditorSettings::init(cx, true));
    let (editor, cx) = cx.add_window_view(|_window, cx| {
        Editor::from_markdown(cx, CRITIC_MARKUP.to_string(), None)
    });
    redraw(cx);
    cx.update(|_, cx| EditorSettings::set_critic_markup_in_memory(cx, true));
    redraw(cx);
    visible_block(&editor, 0, cx).read_with(cx, |block, _| {
        assert_eq!(block.record.title.visible_text(), "前重点批注后");
        assert_eq!(block.record.title.serialize_markdown(), CRITIC_MARKUP);
    });
    assert_eq!(buffer_text(&editor, cx), CRITIC_MARKUP);

    cx.update(|_, cx| EditorSettings::set_critic_markup_in_memory(cx, false));
    redraw(cx);
    visible_block(&editor, 0, cx).read_with(cx, |block, _| {
        assert_eq!(block.record.title.visible_text(), CRITIC_MARKUP);
    });
}

#[gpui::test]
fn critic_markup_edits_keep_the_surrounding_source(cx: &mut TestAppContext) {
    use crate::config::EditorSettings;

    init_editor_test_app(cx);
    cx.update(|cx| EditorSettings::set_critic_markup_in_memory(cx, true));
    let (editor, cx) = cx.add_window_view(|_, cx| {
        Editor::from_markdown(cx, "前{==重点==}{>>批注<<}{>>另一条<<}后".into(), None)
    });
    let block = visible_block(&editor, 0, cx);
    redraw(cx);
    focus_block_at(&editor, 0, cx);
    block.update(cx, |block, _| {
        let position = block.display_text().find('后').unwrap();
        block.selected_range = position..position;
    });
    cx.simulate_input("评");
    redraw(cx);
    assert_eq!(buffer_text(&editor, cx), "前{==重点==}{>>批注<<}{>>另一条<<}评后");
}

#[gpui::test]
fn annotating_a_selection_preserves_formatting_and_undoes_in_one_step(cx: &mut TestAppContext) {
    use crate::config::EditorSettings;

    init_editor_test_app(cx);
    cx.update(|cx| EditorSettings::set_critic_markup_in_memory(cx, true));
    let original = "甲 **乙丙** 丁";
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, original.into(), None));
    redraw(cx);
    focus_block_at(&editor, 0, cx);
    let block = visible_block(&editor, 0, cx);
    block.update(cx, |block, _| {
        block.selected_range = block.clean_range_to_display_range(0.."甲 乙".len());
    });
    editor.update(cx, |editor, cx| editor.add_annotation_to_selection("复核", cx));
    redraw(cx);
    assert_eq!(buffer_text(&editor, cx), "{==甲 **乙**==}{>>复核<<}**丙** 丁");

    cx.dispatch_action(crate::components::Undo);
    redraw(cx);
    assert_eq!(buffer_text(&editor, cx), original);
}

#[gpui::test]
fn annotating_a_selection_across_paragraphs_adds_one_note(cx: &mut TestAppContext) {
    use crate::config::EditorSettings;

    init_editor_test_app(cx);
    cx.update(|cx| EditorSettings::set_critic_markup_in_memory(cx, true));
    let original = "甲乙\n\n丙丁";
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, original.into(), None));
    redraw(cx);
    focus_block_at(&editor, 0, cx);
    cross_block(&editor, (0, "甲".len()), (1, "丙".len()), cx);
    editor.update(cx, |editor, cx| editor.add_annotation_to_selection("复核", cx));
    redraw(cx);
    let marker = visible_block(&editor, 1, cx).read_with(cx, |block, _| {
        let notes = block.record.title.annotation_notes();
        assert_eq!(notes.len(), 1);
        notes[0].group.unwrap().marker()
    });
    assert_eq!(
        buffer_text(&editor, cx),
        format!("甲{{=={marker}乙==}}\n\n{{=={marker}丙==}}{{>>{marker}复核<<}}丁"),
    );

    cx.dispatch_action(crate::components::Undo);
    redraw(cx);
    assert_eq!(buffer_text(&editor, cx), original);
}

#[gpui::test]
fn deleting_a_reopened_cross_paragraph_annotation_removes_only_its_highlights(
    cx: &mut TestAppContext,
) {
    use gpui::ElementId;
    use gpui_kit::test::TestWindowExt as _;

    init_editor_test_app(cx);
    cx.update(|cx| crate::config::EditorSettings::set_critic_markup_in_memory(cx, true));
    let original = "{==独立高亮==}甲乙\n\n**中段**\n\n丙丁\n\n{==另一段==}{>>另一条批注<<}";
    let (editor, visual) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, original.into(), None));
    redraw(visual);
    focus_block_at(&editor, 0, visual);
    cross_block(&editor, (0, "独立高亮甲".len()), (2, "丙".len()), visual);
    assert!(editor.update(visual, |editor, cx| editor.add_annotation_to_selection("跨段批注", cx)));
    redraw(visual);
    let annotated = buffer_text(&editor, visual);
    assert_ne!(annotated, original);

    let (reopened, visual) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, annotated.clone(), None));
    visual.simulate_resize(gpui::size(px(1450.0), px(900.0)));
    visual.update(|window, _| window.activate_window());
    redraw(visual);
    let last = visible_block(&reopened, 2, visual);
    let bubble = ElementId::from((
        ElementId::from(("annotation-bubble", last.entity_id())),
        "丙".len().to_string(),
    ));
    visual.update(|window, cx| window.right_click(bubble.clone(), cx));
    redraw(visual);
    assert!(visual.debug_bounds("annotation-context-menu-panel").is_some());
    visual.simulate_keystrokes("down enter");
    redraw(visual);
    assert_eq!(buffer_text(&reopened, visual), original);

    visual.dispatch_action(crate::components::Undo);
    redraw(visual);
    assert_eq!(buffer_text(&reopened, visual), annotated);
}

#[gpui::test]
fn annotating_a_selection_with_shortcut_or_toolbar_uses_the_same_multiline_dialog(cx: &mut TestAppContext) {
    use crate::config::EditorSettings;

    init_editor_test_app(cx);
    cx.update(|cx| EditorSettings::set_critic_markup_in_memory(cx, true));
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, "复核这段".into(), None));
    cx.update(|window, _| window.activate_window());
    redraw(cx);
    focus_block_at(&editor, 0, cx);
    select(&editor, 0, 0.."复核".len(), cx);
    redraw(cx);

    cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-alt-m" } else { "ctrl-alt-m" });
    redraw(cx);
    assert!(editor.read_with(cx, |editor, _| editor.modal_is_open()));
    cx.simulate_keystrokes("enter");
    redraw(cx);
    assert!(editor.read_with(cx, |editor, _| editor.modal_is_open()), "空批注不能提交");
    cx.simulate_keystrokes("escape");
    redraw(cx);
    assert_eq!(buffer_text(&editor, cx), "复核这段");

    let button = cx.debug_bounds("toolbar-add-annotation").expect("选区应显示批注按钮");
    cx.simulate_click(button.center(), Modifiers::none());
    redraw(cx);
    assert!(editor.read_with(cx, |editor, _| editor.modal_is_open()));
    cx.simulate_input("需要补证据");
    let save = cx.debug_bounds("annotation-save").unwrap();
    cx.simulate_click(save.center(), Modifiers::none());
    redraw(cx);
    assert_eq!(buffer_text(&editor, cx), "{==复核==}{>>需要补证据<<}这段");
}

fn toggle(editor: &Entity<Editor>, format: InlineFormat, cx: &mut VisualTestContext) -> bool {
    editor.update(cx, |editor, cx| {
        editor.toggle_inline_format_on_selection(format, cx)
    })
}

/// 把跨块选区摆成「第 from.0 块的 from.1 处 → 第 to.0 块的 to.1 处」。
fn cross_block(
    editor: &Entity<Editor>,
    from: (usize, usize),
    to: (usize, usize),
    cx: &mut VisualTestContext,
) {
    let start = visible_block(editor, from.0, cx);
    let end = visible_block(editor, to.0, cx);
    editor.update(cx, |editor, _cx| {
        editor.cross_block_selection = Some(crate::editor::CrossBlockSelection {
            anchor: crate::editor::CrossBlockSelectionEndpoint {
                entity_id: start.entity_id(),
                offset: from.1,
            },
            focus: crate::editor::CrossBlockSelectionEndpoint {
                entity_id: end.entity_id(),
                offset: to.1,
            },
        });
    });
}

#[gpui::test]
async fn bold_on_a_single_block_selection_writes_markers_into_the_buffer(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx
        .add_window_view(|_window, cx| Editor::from_markdown(cx, TWO_PARAGRAPHS.to_string(), None));
    redraw(cx);

    focus_block_at(&editor, 0, cx);
    select(&editor, 0, 0..5, cx);
    cx.dispatch_action(BoldSelection);
    redraw(cx);

    assert_eq!(
        buffer_text(&editor, cx),
        "**alpha** one\n\nbeta two\n",
        "加粗没写回缓冲区，或者顺带改动了选区之外的字节"
    );
}

#[gpui::test]
async fn toggling_bold_twice_gives_the_original_bytes_back(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx.add_window_view(|_window, cx| {
        Editor::from_markdown(cx, "alpha\n\nbeta two\n".to_string(), None)
    });
    redraw(cx);

    let whole = visible_block(&editor, 0, cx).read_with(cx, |block, _cx| block.visible_len());
    focus_block_at(&editor, 0, cx);
    select(&editor, 0, 0..whole, cx);
    cx.dispatch_action(BoldSelection);
    redraw(cx);
    let formatted = buffer_text(&editor, cx);
    assert!(
        formatted.starts_with("**alpha**"),
        "第一次没加上标记：{formatted:?}"
    );

    let whole = visible_block(&editor, 0, cx).read_with(cx, |block, _cx| block.visible_len());
    select(&editor, 0, 0..whole, cx);
    cx.dispatch_action(BoldSelection);
    redraw(cx);
    assert_eq!(
        buffer_text(&editor, cx),
        "alpha\n\nbeta two\n",
        "同一段加粗文字再按一次应当取消加粗，逐字节回到原样"
    );
}

#[gpui::test]
async fn each_inline_format_writes_its_own_markers(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    for (label, format, expected) in [
        ("删除线", InlineFormat::Strikethrough, "~~alpha~~ one"),
        ("上标", InlineFormat::Superscript, "<sup>alpha</sup> one"),
        ("下标", InlineFormat::Subscript, "<sub>alpha</sub> one"),
        ("标记文本", InlineFormat::Highlight, "==alpha== one"),
    ] {
        let (editor, cx) = cx.add_window_view(|_window, cx| {
            Editor::from_markdown(cx, TWO_PARAGRAPHS.to_string(), None)
        });
        redraw(cx);

        focus_block_at(&editor, 0, cx);
        select(&editor, 0, 0..5, cx);
        assert!(toggle(&editor, format, cx), "{label}报没改到内容");
        redraw(cx);

        assert_eq!(
            buffer_text(&editor, cx),
            format!("{expected}\n\nbeta two\n"),
            "{label}写回的记号不对"
        );
    }
}

/// 选区所在的那一块里本来就有斜体标记：屏幕上「alpha one beta」的字母位置要和写回
/// 的字节位置对上，否则加粗会盖到 `*` 上或偏出两三个字母。
#[gpui::test]
async fn a_selection_in_a_block_that_already_has_markers_lands_on_the_right_letters(
    cx: &mut TestAppContext,
) {
    init_editor_test_app(cx);
    let (editor, cx) = cx.add_window_view(|_window, cx| {
        Editor::from_markdown(cx, "alpha *one* beta\n".to_string(), None)
    });
    redraw(cx);

    let block = visible_block(&editor, 0, cx);
    let visible = block.read_with(cx, |block, _cx| block.display_text().to_string());
    let at = visible.find("beta").expect("可见文本里应当有 beta");
    focus_block_at(&editor, 0, cx);
    select(&editor, 0, at..at + 4, cx);
    assert!(toggle(&editor, InlineFormat::Bold, cx));
    redraw(cx);

    assert_eq!(
        buffer_text(&editor, cx),
        "alpha *one* **beta**\n",
        "屏幕上第 {at} 个字母起这 4 个字母被加粗了，写法却对不上：可见文本坐标没换算到树内坐标"
    );
}

#[gpui::test]
async fn a_selection_spanning_three_blocks_formats_each_one_and_undoes_as_a_step(
    cx: &mut TestAppContext,
) {
    init_editor_test_app(cx);
    let (editor, cx) = cx.add_window_view(|_window, cx| {
        Editor::from_markdown(cx, THREE_PARAGRAPHS.to_string(), None)
    });
    redraw(cx);

    // 首块只盖住后半、末块只盖住前半、中间那块整个被选中。
    cross_block(&editor, (0, 6), (2, 5), cx);
    assert!(
        toggle(&editor, InlineFormat::Bold, cx),
        "跨块选区报没改到内容"
    );
    redraw(cx);

    assert_eq!(
        buffer_text(&editor, cx),
        "alpha **one**\n\n**beta two**\n\n**gamma** three\n",
        "跨块选区应当每块各加自己的标记、中间那块整段加上。只有焦点块那段被改到，说明还在读它自己的 selected_range"
    );

    editor.update(cx, |editor, cx| editor.undo_document(cx));
    redraw(cx);
    assert_eq!(
        buffer_text(&editor, cx),
        THREE_PARAGRAPHS,
        "一次撤销应当把三块一起退回：逐块各开撤销组会要求按三次"
    );
}

#[gpui::test]
async fn a_collapsed_selection_formats_nothing_and_reports_unsupported(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx
        .add_window_view(|_window, cx| Editor::from_markdown(cx, TWO_PARAGRAPHS.to_string(), None));
    redraw(cx);

    focus_block_at(&editor, 0, cx);
    select(&editor, 0, 2..2, cx);
    assert!(!toggle(&editor, InlineFormat::Bold, cx), "空选区不该报成功");
    assert_eq!(buffer_text(&editor, cx), TWO_PARAGRAPHS, "空选区动了字节");
    assert_eq!(
        visible_block(&editor, 0, cx).read_with(cx, |block, _cx| block.selected_range.clone()),
        2..2,
        "被拒的格式操作还把光标位置挪了"
    );

    // 跨块选区的两端重在同一点：同样算空。
    cross_block(&editor, (1, 4), (1, 4), cx);
    assert!(!toggle(&editor, InlineFormat::Italic, cx));
    assert_eq!(
        buffer_text(&editor, cx),
        TWO_PARAGRAPHS,
        "塌成一点的跨块选区动了字节"
    );
}

/// ⌘⇧H 这一条键位要真的按得动：块内聚焦、选中一段字，敲键走到标记文本那条入口。
#[gpui::test]
async fn cmd_shift_h_marks_the_selection(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx.add_window_view(|_window, cx| {
        Editor::from_markdown(cx, TWO_PARAGRAPHS.to_string(), None)
    });
    redraw(cx);

    focus_block_at(&editor, 0, cx);
    select(&editor, 0, 0..5, cx);
    cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-shift-h" } else { "ctrl-shift-h" });
    redraw(cx);

    assert_eq!(
        buffer_text(&editor, cx),
        "==alpha== one\n\nbeta two\n",
        "⌘⇧H 没走到标记文本那条入口"
    );
}

/// ⌘\ 这一条键位与菜单里「清除格式」那一行走同一条入口：只剥掉选区里的记号。
#[gpui::test]
async fn cmd_backslash_clears_the_styles_in_the_selection(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx.add_window_view(|_window, cx| {
        Editor::from_markdown(cx, "alpha **one** beta\n".to_string(), None)
    });
    redraw(cx);

    focus_block_at(&editor, 0, cx);
    select(&editor, 0, 6..9, cx);
    cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-alt-\\" } else { "ctrl-alt-\\" });
    redraw(cx);

    assert_eq!(
        buffer_text(&editor, cx),
        "alpha one beta\n",
        "⌘\\ 没把选区里的粗体记号剥掉"
    );
}

#[gpui::test]
async fn hidden_markdown_markers_setting_keeps_layout_and_source_bytes(cx: &mut TestAppContext) {
    use crate::config::EditorSettings;
    let root = temp_fixture_dir().join(format!("hidden-markers-{}", temp_fixture_token()));
    fs::create_dir_all(&root).expect("创建配置目录");
    let _guard = crate::config::override_test_config_root(&root);
    cx.on_quit(move || fs::remove_dir_all(root).expect("清理配置"));
    init_editor_test_app(cx);
    cx.update(|cx| EditorSettings::set_hide_markdown_markers_in_memory(cx, true));
    let paragraph = "开头 **加粗中文** 尾文 ".repeat(25);
    let markdown = format!("第一段\n\n{paragraph}\n");
    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, markdown.clone(), None));
    redraw(cx);
    redraw(cx);
    let block = visible_block(&editor, 1, cx);
    let (clean, height, wraps) = block.read_with(cx, |block, _| {
        (
            block.display_text().to_string(),
            block.last_bounds.unwrap().size.height,
            block
                .last_layout
                .as_ref()
                .unwrap()
                .iter()
                .map(|line| line.wrap_boundaries().len())
                .collect::<Vec<_>>(),
        )
    });
    assert!(wraps.iter().sum::<usize>() > 0, "夹具应存在软换行");
    select(&editor, 1, "开头 加".len().."开头 加".len(), cx);
    focus_block_at(&editor, 1, cx);
    redraw(cx);
    block.read_with(cx, |block, _| {
        assert_eq!(block.display_text(), clean, "焦点不应改变显示文本");
        assert_eq!(
            block.last_bounds.unwrap().size.height,
            height,
            "点击不应多占一行"
        );
        let focused_wraps = block
            .last_layout
            .as_ref()
            .unwrap()
            .iter()
            .map(|line| line.wrap_boundaries().len())
            .collect::<Vec<_>>();
        assert_eq!(focused_wraps, wraps);
    });
    cx.update(|_, cx| {
        EditorSettings::set_hide_markdown_markers_in_memory(cx, false);
        cx.refresh_windows();
    });
    redraw(cx);
    assert!(block.read_with(cx, |block, _| block.display_text().contains("**")));
    cx.update(|_, cx| {
        EditorSettings::set_hide_markdown_markers_in_memory(cx, true);
        cx.refresh_windows();
    });
    redraw(cx);
    block.read_with(cx, |block, _| assert_eq!(block.display_text(), clean));
    assert_eq!(
        buffer_text(&editor, cx),
        markdown,
        "开关与焦点变化不能修改原文"
    );
    editor.update(cx, |editor, cx| editor.toggle_view_mode_from_ui(cx));
    redraw(cx);
    assert!(
        editor.read_with(cx, |editor, cx| editor
            .document
            .visible_blocks()
            .iter()
            .any(|block| block.entity.read(cx).display_text().contains("**"))),
        "源码视图保留全部标记"
    );
}
