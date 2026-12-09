//! 正文右键菜单：从真实的右键事件出发，验五段行都渲染出来、置灰口径、
//! 二级面板的展开与落点，以及点一行确实改缓冲区且撤销一步能复原。

use super::common::*;
use crate::components::menu::{MENU_ICON_SIZE, MENU_ROW_GAP};
use crate::components::{Block, InlineFormat, install_keybindings};
use crate::editor::context_menu::{
    DOCUMENT_MENU_QUICK_ACTIONS, DocumentMenuCommand, DocumentMenuGeometry, DocumentMenuRow,
    DocumentSubmenu, document_menu_command_icon, document_menu_label, document_menu_shortcut,
    document_submenu_icon, document_submenu_label, quick_action_tooltip,
};
use gpui::{point, px, Entity, Modifiers, MouseButton, Size};

const TWO_PARAGRAPHS: &str = "alpha one\n\nbeta two\n";

/// 主面板的长行，行 id 与 `document_menu_rows` 里给的一致。
const MAIN_ROWS: [&str; 7] = [
    "copy-as-markdown",
    "copy-as-plain-text",
    "format",
    "paragraph",
    "insert",
    "toggle-source-view",
    "toggle-reading-mode",
];

/// 顶部图标条那六颗，按屏上从左到右的顺序（与 `DOCUMENT_MENU_QUICK_ACTIONS` 同序）。
const QUICK_ACTION_ROWS: [&str; 6] = [
    "undo",
    "redo",
    "cut",
    "copy",
    "paste",
    "paste-as-plain-text",
];

const FORMAT_ROWS: [&str; 10] = [
    "bold",
    "italic",
    "underline",
    "strikethrough",
    "code",
    "highlight",
    "superscript",
    "subscript",
    "link",
    "clear-format",
];

#[gpui::test]
fn annotating_a_selection_from_the_context_menu_opens_the_note_input(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    cx.update(|cx| crate::config::EditorSettings::set_critic_markup_in_memory(cx, true));
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, TWO_PARAGRAPHS.into(), None));
    cx.update(|window, _| window.activate_window());
    redraw(cx);
    select_head_of_first_block(&editor, cx);
    right_click(&editor, 0, cx);
    click_row("add-annotation", cx);
    redraw(cx);
    assert!(editor.read_with(cx, |editor, _| editor.modal_is_open()));
    cx.simulate_input("复核");
    redraw(cx);
    let save = cx.debug_bounds("annotation-save").unwrap();
    cx.simulate_click(save.center(), gpui::Modifiers::none());
    redraw(cx);
    assert_eq!(buffer_text(&editor, cx), "{==alpha==}{>>复核<<} one\n\nbeta two\n");
}

/// 「全选」这一行不在菜单上了（第二期 FP14：⌘A 那条循环本来就在，菜单上多占一行没有
/// 额外信息），留这条守卫从键位那一路钉住口径：第一次选当前这一块，紧接着再来一次选整篇。
#[gpui::test]
async fn the_select_all_cycle_from_the_key_selects_the_block_then_the_document(
    cx: &mut TestAppContext,
) {
    init_editor_test_app(cx);
    let (editor, cx) = cx
        .add_window_view(|_window, cx| Editor::from_markdown(cx, TWO_PARAGRAPHS.to_string(), None));
    redraw(cx);

    let first_center = block_center(&editor, 0, cx);
    cx.simulate_click(first_center, Modifiers::none());
    redraw(cx);

    cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-a" } else { "ctrl-a" });
    redraw(cx);
    let block = visible_block(&editor, 0, cx);
    assert_eq!(
        block.read_with(cx, |block, _| block.selected_range.clone()),
        0..9,
        "第一次 ⌘A 该把「alpha one」这九个字选上"
    );
    assert!(
        editor.read_with(cx, |editor, _| editor.cross_block_selection.is_none()),
        "第一次不该直接跳到整篇"
    );

    cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-a" } else { "ctrl-a" });
    redraw(cx);
    assert!(
        editor.read_with(cx, |editor, _| editor.cross_block_selection.is_some()),
        "紧接着再来一次该选整篇"
    );
}

/// 「复制为纯文本」给的是渲染后的可见文字，且不动文档字节。
#[gpui::test]
async fn the_copy_as_plain_text_row_puts_visible_text_on_the_clipboard(
    cx: &mut TestAppContext,
) {
    init_editor_test_app(cx);
    let document = "前 **加粗** 后\n";
    let (editor, cx) =
        cx.add_window_view(|_window, cx| Editor::from_markdown(cx, document.to_string(), None));
    redraw(cx);

    right_click(&editor, 0, cx);
    click_row("copy-as-plain-text", cx);
    let text = cx
        .update(|_window, cx| cx.read_from_clipboard().and_then(|item| item.text()))
        .expect("剪贴板里该有可见文本");
    assert_eq!(text, "前 加粗 后", "纯文本复制应去掉 Markdown 记号");
    assert_eq!(buffer_text(&editor, cx), document, "复制不该改文档");
}

/// 「段落」那一档：六个标题级别、正文、列表的三种、引用与代码块。
const PARAGRAPH_ROWS: [&str; 12] = [
    "heading-1",
    "heading-2",
    "heading-3",
    "heading-4",
    "heading-5",
    "heading-6",
    "normal-text",
    "bullet-list",
    "numbered-list",
    "task-list",
    "quote",
    "code-block",
];

fn visible_block(
    editor: &Entity<Editor>,
    index: usize,
    cx: &mut VisualTestContext,
) -> Entity<Block> {
    editor.read_with(cx, |editor, _cx| {
        editor.document.visible_blocks()[index].entity.clone()
    })
}

fn buffer_text(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> String {
    editor.read_with(cx, |editor, _cx| editor.buffer.text())
}

/// 块在屏幕上的中心点：右键事件按这个坐标派发，走的是渲染层那条命中路径。
fn block_center(
    editor: &Entity<Editor>,
    index: usize,
    cx: &mut VisualTestContext,
) -> gpui::Point<gpui::Pixels> {
    let bounds = visible_block(editor, index, cx).read_with(cx, |block, _cx| {
        block
            .last_bounds
            .unwrap_or_else(|| panic!("第 {index} 块该有布局边界"))
    });
    point(
        bounds.left() + bounds.size.width * 0.5,
        bounds.top() + bounds.size.height * 0.5,
    )
}

fn right_click(editor: &Entity<Editor>, index: usize, cx: &mut VisualTestContext) {
    let position = block_center(editor, index, cx);
    right_click_at(position, cx);
}

fn right_click_at(position: gpui::Point<gpui::Pixels>, cx: &mut VisualTestContext) {
    cx.simulate_mouse_down(position, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(position, MouseButton::Right, Modifiers::none());
    redraw(cx);
}

/// `debug_bounds` 只收 `&'static str`，选择器按行名现拼，就用仓里既有的 `Box::leak` 写法。
fn item_selector(name: &'static str) -> &'static str {
    Box::leak(format!("menu-item-{name}").into_boxed_str())
}

/// 行首图标的选择器：`menu_item` 用行名给它命名，图标资产路径换了也不影响点名。
fn icon_selector(name: &'static str) -> &'static str {
    Box::leak(format!("menu-icon-{name}").into_boxed_str())
}

fn row_bounds(name: &'static str, cx: &mut VisualTestContext) -> gpui::Bounds<gpui::Pixels> {
    cx.debug_bounds(item_selector(name))
        .unwrap_or_else(|| panic!("菜单里没渲染出 {name} 这一行"))
}

fn quick_action_selector(name: &'static str) -> &'static str {
    Box::leak(format!("menu-quick-action-{name}").into_boxed_str())
}

/// 图标条上那一颗的边界：不在就是没画出来。
fn quick_action_bounds(
    name: &'static str,
    cx: &mut VisualTestContext,
) -> gpui::Bounds<gpui::Pixels> {
    cx.debug_bounds(quick_action_selector(name))
        .unwrap_or_else(|| panic!("图标条里没渲染出 {name} 那一颗"))
}

/// 六颗此刻点得动吗，按 `QUICK_ACTION_ROWS` 的顺序。读的是渲染同一份判定。
fn quick_action_states(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Vec<bool> {
    editor.read_with(cx, |editor, cx| {
        DOCUMENT_MENU_QUICK_ACTIONS
            .iter()
            .map(|command| editor.quick_action_is_available(*command, cx))
            .collect()
    })
}

fn shortcut_selector(label: &str) -> &'static str {
    Box::leak(format!("menu-shortcut-{label}").into_boxed_str())
}

/// 某一行的快捷键文字（没有键位时是 None）。
fn shortcut_of(command: DocumentMenuCommand, cx: &mut VisualTestContext) -> Option<String> {
    cx.update(|_window, cx| document_menu_shortcut(command, cx))
        .map(|label| label.to_string())
}

fn click_row(name: &'static str, cx: &mut VisualTestContext) {
    let bounds = row_bounds(name, cx);
    let center = point(
        bounds.left() + bounds.size.width * 0.5,
        bounds.top() + bounds.size.height * 0.5,
    );
    cx.simulate_click(center, Modifiers::none());
    redraw(cx);
}

fn select_head_of_first_block(editor: &Entity<Editor>, cx: &mut VisualTestContext) {
    let block = visible_block(editor, 0, cx);
    editor.update(cx, |editor, _cx| editor.focus_block(block.entity_id()));
    block.update(cx, |block, _cx| block.selected_range = 0..5);
    redraw(cx);
}

fn enabled_of(rows: &[(&'static str, bool)], name: &str) -> bool {
    rows.iter()
        .find(|(row, _)| *row == name)
        .unwrap_or_else(|| panic!("{name} 行不见了"))
        .1
}

fn menu_is_open(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> bool {
    editor.read_with(cx, |editor, _| editor.context_menu.is_some())
}

fn submenu_enabled_rows(
    editor: &Entity<Editor>,
    submenu: DocumentSubmenu,
    cx: &mut VisualTestContext,
) -> Vec<(&'static str, bool)> {
    editor.read_with(cx, |editor, cx| {
        editor
            .document_submenu_rows(submenu, cx)
            .into_iter()
            .filter_map(|row| match row {
                DocumentMenuRow::Item { name, enabled, .. } => Some((name, enabled)),
                DocumentMenuRow::Submenu { .. }
                | DocumentMenuRow::Separator
                | DocumentMenuRow::QuickActions => None,
            })
            .collect()
    })
}

#[gpui::test]
fn selected_text_context_menu_offers_document_editing_actions(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx
        .add_window_view(|_window, cx| Editor::from_markdown(cx, TWO_PARAGRAPHS.to_string(), None));
    redraw(cx);
    select_head_of_first_block(&editor, cx);
    right_click(&editor, 0, cx);
    assert!(menu_is_open(&editor, cx), "正文右键菜单应正常显示");
    for name in [
        "split-editor-left",
        "split-editor-right",
        "split-editor-up",
        "split-editor-down",
    ] {
        assert!(
            cx.debug_bounds(item_selector(name)).is_none(),
            "正文编辑菜单的操作应与文本相关：{name}"
        );
    }
}

#[gpui::test]
async fn right_click_inside_a_block_opens_the_document_menu(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx
        .add_window_view(|_window, cx| Editor::from_markdown(cx, TWO_PARAGRAPHS.to_string(), None));
    redraw(cx);

    right_click(&editor, 0, cx);

    for name in MAIN_ROWS {
        let bounds = row_bounds(name, cx);
        assert!(f32::from(bounds.size.height) > 0.0, "{name} 这一行没有高度");
    }
    let panel = cx
        .debug_bounds("editor-context-menu-panel")
        .expect("主面板该有边界");
    for name in QUICK_ACTION_ROWS {
        let bounds = quick_action_bounds(name, cx);
        assert!(
            f32::from(bounds.size.width) > 0.0 && f32::from(bounds.size.height) > 0.0,
            "{name} 那一颗图标没有尺寸"
        );
        // 图标条整条也要在面板之内：面板的宽是按最宽那一行算的，算漏了就会顶到边线上
        // （FP12 那处「最后一格顶到面板外」的同族）。
        assert!(
            f32::from(bounds.right()) <= f32::from(panel.right()) - 4.0 + f32::EPSILON,
            "{name} 那一颗顶到面板外了：右边 {:?} vs 面板右边 {:?}",
            f32::from(bounds.right()),
            f32::from(panel.right())
        );
    }
    // 六颗要排满这一条：第一颗贴着面板内框左边，最后一颗贴着右边。
    // 按自然宽度会挤在左半、右边空一截，看着就是没对齐。
    let first = quick_action_bounds(QUICK_ACTION_ROWS[0], cx);
    let last_name = QUICK_ACTION_ROWS.last().copied().unwrap();
    let last = quick_action_bounds(last_name, cx);
    let inner_left = f32::from(panel.left()) + 4.0 + 1.0;
    let inner_right = f32::from(panel.right()) - 4.0 - 1.0;
    assert!(
        (f32::from(first.left()) - inner_left).abs() <= 1.0,
        "图标条没贴着面板内框左边起排：第一颗左缘 {:?} vs 内框左边 {:?}",
        f32::from(first.left()),
        inner_left
    );
    assert!(
        (f32::from(last.right()) - inner_right).abs() <= 1.0,
        "图标条右边空着一截，六颗该均分整条宽度：最后一颗右缘 {:?} vs 内框右边 {:?}",
        f32::from(last.right()),
        inner_right
    );
    // 图标条在最上面，长行按复制为 → 格式 / 段落 / 插入 → 视图的顺序往下排。
    let strip_bottom = f32::from(quick_action_bounds("undo", cx).bottom());
    let markdown_top = f32::from(row_bounds("copy-as-markdown", cx).top());
    let plain_top = f32::from(row_bounds("copy-as-plain-text", cx).top());
    let format_top = f32::from(row_bounds("format", cx).top());
    let view_top = f32::from(row_bounds("toggle-source-view", cx).top());
    assert!(
        strip_bottom <= markdown_top,
        "图标条该在第一条长行之上：图标条底 {strip_bottom} vs 第一行顶 {markdown_top}"
    );
    assert!(
        markdown_top < plain_top && plain_top < format_top && format_top < view_top,
        "长行的顺序变了"
    );
    assert!(menu_is_open(&editor, cx));
}

#[gpui::test]
async fn hovering_the_format_row_opens_its_submenu_beside_the_parent_row(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx
        .add_window_view(|_window, cx| Editor::from_markdown(cx, TWO_PARAGRAPHS.to_string(), None));
    redraw(cx);

    right_click(&editor, 0, cx);
    let parent = row_bounds("format", cx);
    let center = point(
        parent.left() + parent.size.width * 0.5,
        parent.top() + parent.size.height * 0.5,
    );
    cx.simulate_mouse_move(center, Option::<MouseButton>::None, Modifiers::none());
    redraw(cx);

    for name in FORMAT_ROWS {
        row_bounds(name, cx);
    }
    let submenu_left = f32::from(row_bounds("bold", cx).left());
    let panel_right = f32::from(
        cx.debug_bounds("editor-context-menu-panel")
            .expect("主面板该有边界")
            .right(),
    );
    assert!(
        submenu_left > panel_right,
        "二级面板该开在主面板右侧：主面板右边 {panel_right}，二级左边 {submenu_left}"
    );
    let padding = crate::theme::Theme::default_theme()
        .dimensions
        .menu_panel_padding;
    assert_eq!(
        f32::from(row_bounds("bold", cx).top()) - padding,
        f32::from(parent.top()),
        "二级面板的顶部该与父行对齐（行比面板顶低一个内边距）"
    );
    assert_eq!(
        editor.read_with(cx, |editor, _| match editor.context_menu.as_ref() {
            Some(crate::editor::context_menu::ContextMenuState::Document {
                open_submenu, ..
            }) => *open_submenu,
            _ => None,
        }),
        Some(DocumentSubmenu::Format)
    );
}

#[gpui::test]
async fn clicking_bold_in_the_submenu_edits_the_buffer_and_one_undo_restores_it(
    cx: &mut TestAppContext,
) {
    init_editor_test_app(cx);
    let (editor, cx) = cx
        .add_window_view(|_window, cx| Editor::from_markdown(cx, TWO_PARAGRAPHS.to_string(), None));
    redraw(cx);

    select_head_of_first_block(&editor, cx);
    right_click(&editor, 0, cx);
    editor.update(cx, |editor, cx| {
        editor.set_document_menu_hover(true, Some(DocumentSubmenu::Format), cx)
    });
    redraw(cx);

    click_row("bold", cx);
    assert_eq!(
        buffer_text(&editor, cx),
        "**alpha** one\n\nbeta two\n",
        "菜单里的「加粗」没写回缓冲区"
    );
    assert!(
        !menu_is_open(&editor, cx),
        "点完一行菜单该收起，实际状态 {:?}",
        editor.read_with(cx, |editor, _| {
            match editor.context_menu.as_ref() {
                Some(crate::editor::context_menu::ContextMenuState::Document {
                    position,
                    open_submenu,
                    ..
                }) => (f32::from(position.x), f32::from(position.y), *open_submenu),
                other => {
                    let _ = other;
                    (-1.0, -1.0, None)
                }
            }
        })
    );

    editor.update(cx, |editor, cx| editor.undo_document(cx));
    redraw(cx);
    assert_eq!(
        buffer_text(&editor, cx),
        TWO_PARAGRAPHS,
        "一次撤销该把菜单里这次改动整体退回"
    );
}

#[gpui::test]
async fn clicking_a_paragraph_row_turns_the_block_into_a_heading(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx
        .add_window_view(|_window, cx| Editor::from_markdown(cx, TWO_PARAGRAPHS.to_string(), None));
    redraw(cx);

    select_head_of_first_block(&editor, cx);
    right_click(&editor, 0, cx);
    editor.update(cx, |editor, cx| {
        editor.set_document_menu_hover(true, Some(DocumentSubmenu::Paragraph), cx)
    });
    redraw(cx);

    click_row("heading-2", cx);
    assert_eq!(
        buffer_text(&editor, cx),
        "## alpha one\n\nbeta two\n",
        "菜单里的「二级标题」没把这一段转成标题"
    );

    editor.update(cx, |editor, cx| editor.undo_document(cx));
    redraw(cx);
    assert_eq!(buffer_text(&editor, cx), TWO_PARAGRAPHS);
}

/// 段落菜单里的列表那三行与快捷键共用一条入口：写回的字节、撤销的步数都要对得上。
#[gpui::test]
async fn clicking_a_list_row_in_the_submenu_writes_the_marker(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx
        .add_window_view(|_window, cx| Editor::from_markdown(cx, TWO_PARAGRAPHS.to_string(), None));
    redraw(cx);

    select_head_of_first_block(&editor, cx);
    right_click(&editor, 0, cx);
    editor.update(cx, |editor, cx| {
        editor.set_document_menu_hover(true, Some(DocumentSubmenu::Paragraph), cx)
    });
    redraw(cx);

    click_row("task-list", cx);
    assert_eq!(
        buffer_text(&editor, cx),
        "- [ ] alpha one\n\nbeta two\n",
        "菜单里的「任务列表」没把这一段转成任务项"
    );

    editor.update(cx, |editor, cx| editor.undo_document(cx));
    redraw(cx);
    assert_eq!(
        buffer_text(&editor, cx),
        TWO_PARAGRAPHS,
        "一次撤销该整步退回"
    );
}

/// 已经是无序项时「无序列表」这一行还是可点的，点它是取消记号，不是没反应。
#[gpui::test]
async fn clicking_the_bullet_row_on_an_item_cancels_the_marker(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx.add_window_view(|_window, cx| {
        Editor::from_markdown(cx, "- alpha one\n\nbeta two\n".to_string(), None)
    });
    redraw(cx);

    select_head_of_first_block(&editor, cx);
    right_click(&editor, 0, cx);
    editor.update(cx, |editor, cx| {
        editor.set_document_menu_hover(true, Some(DocumentSubmenu::Paragraph), cx)
    });
    redraw(cx);

    let paragraphs = submenu_enabled_rows(&editor, DocumentSubmenu::Paragraph, cx);
    assert!(
        enabled_of(&paragraphs, "bullet-list"),
        "这一行点下去是取消记号，不该置灰：{paragraphs:?}"
    );
    click_row("bullet-list", cx);
    assert_eq!(
        buffer_text(&editor, cx),
        "alpha one\n\nbeta two\n",
        "「无序列表」没把这一项退回正文"
    );
}

/// 「段落」档里的「代码块」这一行：点下去补一对围栏。退回正文那一半走同一条入口，
/// 但代码块上弹不出这套菜单（那条口径在 `a_right_click_on_a_code_block_does_not_open_the_document_menu`），
/// 所以那一步在这里按编辑器层入口验。
#[gpui::test]
async fn clicking_the_code_block_row_fences_the_block(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx
        .add_window_view(|_window, cx| Editor::from_markdown(cx, TWO_PARAGRAPHS.to_string(), None));
    redraw(cx);

    select_head_of_first_block(&editor, cx);
    right_click(&editor, 0, cx);
    editor.update(cx, |editor, cx| {
        editor.set_document_menu_hover(true, Some(DocumentSubmenu::Paragraph), cx)
    });
    redraw(cx);

    click_row("code-block", cx);
    assert_eq!(
        buffer_text(&editor, cx),
        "```\nalpha one\n```\n\nbeta two\n",
        "菜单里的「代码块」没把这一段包进围栏"
    );

    editor.update(cx, |editor, cx| {
        editor.apply_block_kind_to_selection(
            crate::editor::paragraph_ops::BlockKindTarget::CodeBlock,
            cx,
        )
    });
    redraw(cx);
    assert_eq!(
        buffer_text(&editor, cx),
        "alpha one\n\nbeta two\n",
        "同一处入口再点一次该退回正文，连那对围栏一起收掉"
    );
}

/// 段落菜单里的「引用」这一行：写回行记号，再点一次取消。
#[gpui::test]
async fn clicking_the_quote_row_wraps_and_unwraps_the_block(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx
        .add_window_view(|_window, cx| Editor::from_markdown(cx, TWO_PARAGRAPHS.to_string(), None));
    redraw(cx);

    select_head_of_first_block(&editor, cx);
    right_click(&editor, 0, cx);
    editor.update(cx, |editor, cx| {
        editor.set_document_menu_hover(true, Some(DocumentSubmenu::Paragraph), cx)
    });
    redraw(cx);

    click_row("quote", cx);
    assert_eq!(
        buffer_text(&editor, cx),
        "> alpha one\n\nbeta two\n",
        "菜单里的「引用」没把这一段包起来"
    );

    right_click(&editor, 0, cx);
    editor.update(cx, |editor, cx| {
        editor.set_document_menu_hover(true, Some(DocumentSubmenu::Paragraph), cx)
    });
    redraw(cx);
    let paragraphs = submenu_enabled_rows(&editor, DocumentSubmenu::Paragraph, cx);
    assert!(
        enabled_of(&paragraphs, "quote"),
        "这一行点下去是取消引用，不该置灰：{paragraphs:?}"
    );
    click_row("quote", cx);
    assert_eq!(
        buffer_text(&editor, cx),
        TWO_PARAGRAPHS,
        "已经在引用里再点一次该取消引用"
    );

    editor.update(cx, |editor, cx| editor.undo_document(cx));
    redraw(cx);
    assert_eq!(
        buffer_text(&editor, cx),
        "> alpha one\n\nbeta two\n",
        "一步撤销该退回上一次"
    );
}

/// 没有选区时剪切与格式那些项做不了，但行要留在原位：藏起来会让菜单高度跳，
/// 用户也看不出「这一项存在，只是现在不能点」。
///
/// 「复制」不在这条里：没选区时它复制光标所在那一行（`Block::copyable_text`），
/// 所以永远亮着。
#[gpui::test]
async fn rows_that_cannot_run_stay_in_place_but_greyed(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx
        .add_window_view(|_window, cx| Editor::from_markdown(cx, TWO_PARAGRAPHS.to_string(), None));
    redraw(cx);

    right_click(&editor, 0, cx);
    let quick_without = quick_action_states(&editor, cx);
    let geometry_without = MAIN_ROWS
        .iter()
        .map(|name| f32::from(row_bounds(name, cx).top()))
        .collect::<Vec<_>>();
    let strip_without = QUICK_ACTION_ROWS
        .iter()
        .map(|name| {
            let bounds = quick_action_bounds(name, cx);
            (f32::from(bounds.top()), f32::from(bounds.left()))
        })
        .collect::<Vec<_>>();
    for (command, enabled) in DOCUMENT_MENU_QUICK_ACTIONS.iter().zip(quick_without.iter()) {
        match command {
            DocumentMenuCommand::Cut => assert!(!enabled, "Cut 在无选区时还是可点的"),
            DocumentMenuCommand::Copy => {
                assert!(enabled, "Copy 在无选区时也该可点：它复制光标所在行")
            }
            _ => {}
        }
    }

    select_head_of_first_block(&editor, cx);
    right_click(&editor, 0, cx);
    let quick_with = quick_action_states(&editor, cx);
    for (command, enabled) in DOCUMENT_MENU_QUICK_ACTIONS.iter().zip(quick_with.iter()) {
        if matches!(
            command,
            DocumentMenuCommand::Cut | DocumentMenuCommand::Copy
        ) {
            assert!(enabled, "{} 在有选区时还置着", command.row_name());
        }
    }
    // 撤销/重做看历史、粘贴两颗看剪贴板，这四颗不随选区变。
    for (index, command) in DOCUMENT_MENU_QUICK_ACTIONS.iter().enumerate() {
        if matches!(
            command,
            DocumentMenuCommand::Cut | DocumentMenuCommand::Copy
        ) {
            continue;
        }
        assert_eq!(
            quick_with[index],
            quick_without[index],
            "{} 这一颗的可用性不该跟着选区变",
            command.row_name()
        );
    }
    let geometry_with = MAIN_ROWS
        .iter()
        .map(|name| f32::from(row_bounds(name, cx).top()))
        .collect::<Vec<_>>();
    assert_eq!(
        geometry_without, geometry_with,
        "置灰只是变色，行序与行高不能变"
    );
    let strip_with = QUICK_ACTION_ROWS
        .iter()
        .map(|name| {
            let bounds = quick_action_bounds(name, cx);
            (f32::from(bounds.top()), f32::from(bounds.left()))
        })
        .collect::<Vec<_>>();
    assert_eq!(
        strip_without, strip_with,
        "图标条的格子也不能因为某一颗变亮就挪位置"
    );

    // 二级面板里同样的口径：格式那九行（八种行内样式与链接）都跟着选区走；「清除格式」
    // 还多看一眼选区里有没有样式可剥——这一段是裸字，剥不出东西，就该灰着。
    let formats = submenu_enabled_rows(&editor, DocumentSubmenu::Format, cx);
    assert_eq!(formats.len(), FORMAT_ROWS.len());
    assert!(
        formats
            .iter()
            .filter(|(name, _)| *name != "clear-format")
            .all(|(_, enabled)| *enabled),
        "八种行内样式与链接在有选区时都该点得动：{formats:?}"
    );
    assert!(
        !enabled_of(&formats, "clear-format"),
        "选中的是没样式的裸字，「清除格式」点下去什么都不会变，该灰着：{formats:?}"
    );
    // 「段落」那一档看的是「这一块换得动吗」：这一段本来就是正文，「正文」这一行点不动，
    // 标题与列表那几行仍然能换。
    let paragraphs = submenu_enabled_rows(&editor, DocumentSubmenu::Paragraph, cx);
    assert_eq!(
        paragraphs.len(),
        PARAGRAPH_ROWS.len(),
        "段落那一档的行数变了，测试里的行名清单要跟着补"
    );
    assert!(
        !enabled_of(&paragraphs, "normal-text"),
        "光标已经在正文里，这一行还置着才对：{paragraphs:?}"
    );
    assert!(
        paragraphs
            .iter()
            .filter(|(name, _)| *name != "normal-text")
            .all(|(_, enabled)| *enabled),
        "标题与列表那几行都该换得动：{paragraphs:?}"
    );
}

/// 菜单只能从「可插入表格的块」上弹出：代码块与表格单元格仍然不给这个菜单，
/// 这条口径在扩菜单之前就有，不能被顺手放宽。
#[gpui::test]
async fn a_right_click_on_a_code_block_does_not_open_the_document_menu(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx.add_window_view(|_window, cx| {
        Editor::from_markdown(cx, "alpha one\n\n```\ncode\n```\n".to_string(), None)
    });
    redraw(cx);

    let code = visible_block(&editor, 1, cx);
    code.read_with(cx, |block, _cx| {
        assert!(matches!(
            block.kind(),
            crate::components::BlockKind::CodeBlock { .. }
        ))
    });
    right_click(&editor, 1, cx);
    assert!(!menu_is_open(&editor, cx), "代码块上弹不出正文菜单");

    right_click(&editor, 0, cx);
    assert!(menu_is_open(&editor, cx), "段落上还是该能弹");
}

/// 贴边右键：菜单得整个留在视口里，不能有一半跑到窗口外面。
#[gpui::test]
async fn the_menu_is_pulled_back_inside_the_viewport(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    // 段落多一些，正文铺满小视口，右下角那一点必定落在编辑区里。
    let text = (1..=10)
        .map(|index| format!("第 {index} 段正文\n"))
        .collect::<Vec<_>>()
        .join("\n");
    let (editor, cx) = cx.add_window_view(|_window, cx| Editor::from_markdown(cx, text, None));
    redraw(cx);

    let width = cx.update(|window, cx| {
        let mut theme = cx.global::<ThemeManager>().derived_theme(cx).as_ref().clone();
        crate::config::EditorSettings::apply_ui_typography(cx, &mut theme);
        let strings = cx.global::<I18nManager>().strings().clone();
        editor.read_with(cx, |editor, cx| {
            let main = DocumentMenuGeometry::measure_in_window(&editor.document_menu_rows(cx), &strings, &theme, window, cx);
            let submenu = DocumentMenuGeometry::measure_in_window(&editor.document_submenu_rows(DocumentSubmenu::Paragraph, cx), &strings, &theme, window, cx);
            // 两侧都放不下时产品会重叠夹紧；此用例明确构造左侧放得下的视口。
            (main.size.width + submenu.size.width + px(theme.dimensions.context_menu_submenu_gap + 12.0)).max(px(420.0))
        })
    });
    cx.simulate_resize(Size {
        width,
        height: px(600.0),
    });
    redraw(cx);
    // 无系统标题栏时，固定 600px 会让同一段离视口底部更远；用已布局的位置构造边界。
    let position = block_center(&editor, 9, cx);
    cx.simulate_resize(Size { width, height: position.y + px(60.0) });
    redraw(cx);
    let viewport = cx.update(|window, _cx| window.viewport_size());
    let position = block_center(&editor, 9, cx);
    assert!(
        f32::from(position.y) + 100.0 > f32::from(viewport.height),
        "测试前提：这一段该靠近视口下沿，实测 y {:?}",
        f32::from(position.y)
    );
    right_click_at(position, cx);
    assert!(menu_is_open(&editor, cx), "靠下靠右的右键该弹出菜单");

    let last = row_bounds("toggle-source-view", cx);
    let viewport_height = f32::from(viewport.height);
    let viewport_width = f32::from(viewport.width);
    assert!(
        f32::from(last.bottom()) <= viewport_height,
        "最后一行压到了视口下沿之外：{} > {viewport_height}",
        f32::from(last.bottom())
    );
    assert!(
        f32::from(
            cx.debug_bounds("editor-context-menu-panel")
                .expect("主面板该有边界")
                .right()
        ) <= viewport_width,
        "主面板越过了视口右沿"
    );

    // 二级面板的翻边与夹紧由 `menu_origins_are_pulled_back_at_the_viewport_edges`
    // 直接验落点：那是不依赖字体度量的纯几何断言。渲染层这里只守「主面板不越界」——
    // 二级面板会不会真的画出来取决于字体排出来的宽度，钉在这条用例上会随平台漂。
}

/// 把鼠标真实地移到某一行的中心上：走的是屏幕命中那条路，悬停展开靠的就是它。
fn hover_row(name: &'static str, cx: &mut VisualTestContext) {
    let bounds = row_bounds(name, cx);
    let center = point(
        bounds.left() + bounds.size.width * 0.5,
        bounds.top() + bounds.size.height * 0.5,
    );
    cx.simulate_mouse_move(center, None, Modifiers::none());
    redraw(cx);
}

/// 此刻展开的是哪一块二级菜单。
fn open_submenu(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Option<DocumentSubmenu> {
    editor.read_with(cx, |editor, _| {
        match editor.context_menu.as_ref() {
            Some(crate::editor::context_menu::ContextMenuState::Document {
                open_submenu,
                ..
            }) => *open_submenu,
            _ => panic!("应当正开着正文右键菜单"),
        }
    })
}

/// 鼠标从父行横到二级面板上时（一次移动事件里就跨过去了），
/// 面板得一直开着：父行的 mouse-out 与面板的 mouse-in 是同一次移动里的两件事，
/// 谁先谁后不应该决定面板的生死。
#[gpui::test]
async fn the_open_submenu_survives_the_pointer_moving_onto_its_panel(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx
        .add_window_view(|_window, cx| Editor::from_markdown(cx, TWO_PARAGRAPHS.to_string(), None));
    redraw(cx);

    right_click(&editor, 0, cx);
    hover_row("insert", cx);
    assert_eq!(
        open_submenu(&editor, cx),
        Some(DocumentSubmenu::Insert),
        "悬停「插入」父行该展开二级面板"
    );

    hover_row("insert-toc", cx);
    assert_eq!(
        open_submenu(&editor, cx),
        Some(DocumentSubmenu::Insert),
        "刚移进二级面板就不该收"
    );

    // 停在面板上不动，越过那 120ms 的延时收起窗口。
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();
    assert_eq!(
        open_submenu(&editor, cx),
        Some(DocumentSubmenu::Insert),
        "鼠标停在二级面板上，面板却自己收了"
    );
    assert!(
        cx.debug_bounds(item_selector("insert-toc")).is_some(),
        "二级面板从屏幕上消失了"
    );
}

/// 同一条根因的另一面：在两条二级父行之间往上移（父行紧邻，一次移动就到），
/// 展开的那块要跟着换成新悬停的那一块，不能被离开的旧行顺手收掉。
#[gpui::test]
async fn hovering_another_submenu_row_keeps_the_new_panel_open(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx
        .add_window_view(|_window, cx| Editor::from_markdown(cx, TWO_PARAGRAPHS.to_string(), None));
    redraw(cx);

    right_click(&editor, 0, cx);
    hover_row("format", cx);
    assert_eq!(
        open_submenu(&editor, cx),
        Some(DocumentSubmenu::Format),
        "悬停「格式」父行该展开格式那一档"
    );

    hover_row("insert", cx);
    assert_eq!(
        open_submenu(&editor, cx),
        Some(DocumentSubmenu::Insert),
        "悬停换了父行，展开的那块该跟着换"
    );

    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();
    assert_eq!(
        open_submenu(&editor, cx),
        Some(DocumentSubmenu::Insert),
        "鼠标停在「插入」行上，面板却自己收了"
    );
    assert!(
        cx.debug_bounds(item_selector("insert-toc")).is_some(),
        "二级面板从屏幕上消失了"
    );
}

/// 菜单外面正文上的一个点：手滑路线用它，断言过「确实不在任何一块面板里」。
fn outside_menu_point(cx: &mut VisualTestContext) -> gpui::Point<gpui::Pixels> {
    let viewport = cx.update(|window, _cx| window.viewport_size());
    let point = point(viewport.width * 0.5, viewport.height - px(60.0));
    let main = cx
        .debug_bounds("editor-context-menu-panel")
        .expect("主面板该有边界");
    assert!(!main.contains(&point), "测试前提：落脚点该在菜单外面");
    point
}

/// 主面板与二级面板中间那条缝上的一个点：两块面板都不含它。
fn seam_point(submenu_selector: &'static str, cx: &mut VisualTestContext) -> gpui::Point<gpui::Pixels> {
    let main = cx
        .debug_bounds("editor-context-menu-panel")
        .expect("主面板该有边界");
    let submenu = cx
        .debug_bounds(submenu_selector)
        .expect("二级面板该有边界");
    assert!(
        main.right() < submenu.left(),
        "测试前提：两块面板之间该有一条缝：{} vs {}",
        f32::from(main.right()),
        f32::from(submenu.left())
    );
    let seam = point(
        (main.right() + submenu.left()) * 0.5,
        row_bounds("insert", cx).top() + px(4.0),
    );
    assert!(
        !main.contains(&seam) && !submenu.contains(&seam),
        "测试前提：落脚点该在缝里"
    );
    seam
}

/// 手快滑出二级面板不得立刻收掉，滑出去再滑回来要还来得及：
/// 时限之内回到面板上，那块面板还在；真离开了才收。
#[gpui::test]
async fn the_submenu_waits_out_a_brief_slip_outside_the_menu(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx
        .add_window_view(|_window, cx| Editor::from_markdown(cx, TWO_PARAGRAPHS.to_string(), None));
    redraw(cx);

    right_click(&editor, 0, cx);
    hover_row("insert", cx);
    hover_row("insert-toc", cx);
    assert_eq!(
        open_submenu(&editor, cx),
        Some(DocumentSubmenu::Insert),
        "悬停「插入」那一档该展开"
    );

    // 手滑，一下滑到菜单外面的正文上（这一段路原本会被当成「离开」，
    // 定时器一响面板就没了，手根本来不及滑回来）。
    let outside = outside_menu_point(cx);
    cx.simulate_mouse_move(outside, None, Modifiers::none());
    redraw(cx);
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();
    assert_eq!(
        open_submenu(&editor, cx),
        Some(DocumentSubmenu::Insert),
        "滑出去 150ms 面板就收了"
    );

    // 滑回面板上：这一次收起该被撤销，之后停多久都在。
    hover_row("insert-toc", cx);
    cx.executor().advance_clock(Duration::from_millis(600));
    cx.run_until_parked();
    assert_eq!(
        open_submenu(&editor, cx),
        Some(DocumentSubmenu::Insert),
        "回到面板上还是被收掉了"
    );

    // 真走了就别赖着：离开菜单满时限之后该收掉，一直不收会挡住正文。
    cx.simulate_mouse_move(outside, None, Modifiers::none());
    redraw(cx);
    cx.executor().advance_clock(Duration::from_millis(600));
    cx.run_until_parked();
    assert_eq!(open_submenu(&editor, cx), None, "离开菜单之后该收起来");
}

/// 两块面板中间那条缝也要算「还在菜单上」——
/// 鼠标从父行横到面板上时正好会经过它。
#[gpui::test]
async fn resting_in_the_seam_between_the_panels_keeps_the_submenu_open(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx
        .add_window_view(|_window, cx| Editor::from_markdown(cx, TWO_PARAGRAPHS.to_string(), None));
    redraw(cx);

    right_click(&editor, 0, cx);
    hover_row("insert", cx);
    assert_eq!(
        open_submenu(&editor, cx),
        Some(DocumentSubmenu::Insert),
        "悬停「插入」那一档该展开"
    );

    let seam = seam_point("editor-context-menu-insert", cx);
    cx.simulate_mouse_move(seam, None, Modifiers::none());
    redraw(cx);
    cx.executor().advance_clock(Duration::from_millis(600));
    cx.run_until_parked();
    assert_eq!(
        open_submenu(&editor, cx),
        Some(DocumentSubmenu::Insert),
        "停在两块面板中间那条缝里，面板却自己收了"
    );
}

/// 「格式」那一档十行与段落族的快捷键那一列都要显示出来（段落族对齐 Typora，
/// issue #15）；任务列表、插入代码块这些没有通行默认键的行留空但不换行宽。
#[gpui::test]
async fn rows_show_their_shortcut_column_when_a_binding_exists(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx
        .add_window_view(|_window, cx| Editor::from_markdown(cx, TWO_PARAGRAPHS.to_string(), None));
    redraw(cx);

    right_click(&editor, 0, cx);
    editor.update(cx, |editor, cx| {
        editor.set_document_menu_hover(true, Some(DocumentSubmenu::Format), cx)
    });
    redraw(cx);

    for format in [
        InlineFormat::Bold,
        InlineFormat::Italic,
        InlineFormat::Underline,
        InlineFormat::Strikethrough,
        InlineFormat::Code,
        InlineFormat::Highlight,
        InlineFormat::Superscript,
        InlineFormat::Subscript,
    ] {
        let label = shortcut_of(DocumentMenuCommand::Format(format), cx)
            .unwrap_or_else(|| panic!("{format:?} 这一行该有默认键位"));
        assert!(
            cx.debug_bounds(shortcut_selector(&label)).is_some(),
            "{label} 这一列没渲染出来"
        );
    }
    assert_eq!(
        shortcut_of(DocumentMenuCommand::Format(InlineFormat::Highlight), cx).as_deref(),
        Some(if cfg!(target_os = "macos") { "⌘⇧H" } else { "Super+Shift+H" }),
        "标记文本的键位要与方案里写的那一条一致"
    );
    assert_eq!(
        shortcut_of(DocumentMenuCommand::ClearFormat, cx).as_deref(),
        Some(if cfg!(target_os = "macos") { "⌥⌘\\" } else { "Alt+Super+\\" }),
        "清除格式的键位要与方案里写的那一条一致"
    );

    // 段落族对齐 Typora（issue #15）：这些行在「段落」与「插入」两个二级面板里，
    // 键位列随面板展开渲染；任务列表与插入代码块没有通行默认键，留空。
    let paragraph_rows = [
        DocumentMenuCommand::Heading(2),
        DocumentMenuCommand::NormalText,
        DocumentMenuCommand::BulletList,
        DocumentMenuCommand::Quote,
        DocumentMenuCommand::CodeBlock,
    ];
    let insert_rows = [DocumentMenuCommand::InsertTable];
    let keyless_rows = [
        DocumentMenuCommand::TaskList,
        DocumentMenuCommand::InsertCodeBlock,
    ];
    for (submenu, rows, require_keys) in [
        (DocumentSubmenu::Paragraph, &paragraph_rows[..], true),
        (DocumentSubmenu::Insert, &insert_rows[..], true),
        (DocumentSubmenu::Paragraph, &keyless_rows[..], false),
    ] {
        editor.update(cx, |editor, cx| {
            editor.set_document_menu_hover(true, Some(submenu), cx)
        });
        redraw(cx);
        for command in rows {
            let label = shortcut_of(*command, cx);
            if require_keys {
                let label = label
                    .unwrap_or_else(|| panic!("{command:?} 对齐 Typora 后该有默认键位"));
                assert!(
                    cx.debug_bounds(shortcut_selector(&label)).is_some(),
                    "{label} 这一列没渲染出来"
                );
            } else {
                assert_eq!(
                    label, None,
                    "{command:?} 没有默认键位，不该凭空造一个"
                );
            }
        }
    }

    // 有键位的主菜单行也一样显示。图标条那六颗没有键位列，键位写在悬停说明里（下面那条断言）。
    for command in [
        DocumentMenuCommand::CopyAsMarkdown,
        DocumentMenuCommand::ToggleSourceView,
    ] {
        let label = shortcut_of(command, cx).expect("这几行都有默认键位");
        assert!(
            cx.debug_bounds(shortcut_selector(&label)).is_some(),
            "{label} 这一列没渲染出来"
        );
    }
    // 「全选」那一行已经不在菜单上（FP14），⌘A 这条键位不该再出现在菜单里。
    assert!(
        cx.debug_bounds(shortcut_selector(if cfg!(target_os = "macos") { "⌘A" } else { "Super+A" })).is_none(),
        "菜单上没有走 ⌘A 的那一行了，键位列里不该还挂着它"
    );
    // 图标条那六颗：这一行不给文字，标签与生效键位就都写在悬停说明里，
    // 与菜单行右侧那一列读的是同一份键位表。
    let strings = cx.update(|_window, app| app.global::<I18nManager>().strings().clone());
    for command in DOCUMENT_MENU_QUICK_ACTIONS {
        let tooltip = cx.update(|_window, app| quick_action_tooltip(command, &strings, app));
        let label = document_menu_label(command, &strings);
        let shortcut = shortcut_of(command, cx)
            .unwrap_or_else(|| panic!("{} 这一颗该有生效键位", command.row_name()));
        assert_eq!(
            tooltip,
            format!("{label}  {shortcut}"),
            "{} 的悬停说明该是「标签 + 键位」",
            command.row_name()
        );
    }
    assert_eq!(
        cx.update(|_window, app| quick_action_tooltip(DocumentMenuCommand::Undo, &strings, app)),
        format!(
            "{}  {}",
            document_menu_label(DocumentMenuCommand::Undo, &strings),
            if cfg!(target_os = "macos") { "⌘Z" } else { "Super+Z" }
        ),
        "撤销那颗带上的是键位表里那一份撤销键"
    );
    // 「复制为纯文本」没有键位，这一列留空。
    assert_eq!(
        shortcut_of(DocumentMenuCommand::CopyAsPlainText, cx),
        None,
        "没有表内键位的行不该凭空造一个"
    );
}

/// 「切换源码模式」这一行派发的是与 `⌘/` 同一个动作，两条路径不能各自长出一份行为。
#[gpui::test]
async fn the_view_row_toggles_the_same_mode_as_the_shortcut(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx
        .add_window_view(|_window, cx| Editor::from_markdown(cx, TWO_PARAGRAPHS.to_string(), None));
    redraw(cx);

    right_click(&editor, 0, cx);
    click_row("toggle-source-view", cx);
    let mode = editor.read_with(cx, |editor, _| editor.view_mode);
    assert_eq!(mode, ViewMode::Source, "菜单里那一行走的不是切换视图的动作");

    // 源码模式里没有渲染块可围绕，右键仍然弹不出这套菜单。
    right_click(&editor, 0, cx);
    assert!(!menu_is_open(&editor, cx), "源码模式不该弹正文菜单");
}

/// 右键不该把已选中的那段弄丢：菜单是围绕选区操作的。
#[gpui::test]
async fn right_click_keeps_the_selection_it_opened_with(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx
        .add_window_view(|_window, cx| Editor::from_markdown(cx, TWO_PARAGRAPHS.to_string(), None));
    redraw(cx);

    select_head_of_first_block(&editor, cx);
    right_click(&editor, 0, cx);

    let selected =
        visible_block(&editor, 0, cx).read_with(cx, |block, _cx| block.selected_range.clone());
    assert_eq!(selected, 0..5, "右键把块内选区改成了光标");
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.active_entity_id),
        Some(visible_block(&editor, 0, cx).entity_id()),
        "右键把编辑目标焦点丢了"
    );

    // 空选区（只有光标）时格式那八行置灰，插入表格仍然可点。
    let block = visible_block(&editor, 0, cx);
    block.update(cx, |block, _cx| block.selected_range = 2..2);
    right_click(&editor, 0, cx);
    let formats = submenu_enabled_rows(&editor, DocumentSubmenu::Format, cx);
    assert!(
        formats.iter().all(|(_, enabled)| !*enabled),
        "只有光标时格式项该置灰：{formats:?}"
    );
    assert_eq!(
        buffer_text(&editor, cx),
        TWO_PARAGRAPHS,
        "只是弹菜单不该改字节"
    );
}

/// 偏好页改过键位之后，菜单那一列写的是改成的那颗键，而不是默认键：
/// 显示的那一份与真正绑上去的那一份同源（`install_keybindings` 一处写下）。
#[gpui::test]
async fn the_shortcut_column_shows_the_users_own_binding(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let mut config = std::collections::BTreeMap::new();
    config.insert("bold_selection".to_string(), vec!["cmd-alt-b".to_string()]);
    cx.update(|cx| install_keybindings(cx, &config));
    let (editor, cx) = cx
        .add_window_view(|_window, cx| Editor::from_markdown(cx, TWO_PARAGRAPHS.to_string(), None));
    redraw(cx);

    right_click(&editor, 0, cx);
    editor.update(cx, |editor, cx| {
        editor.set_document_menu_hover(true, Some(DocumentSubmenu::Format), cx)
    });
    redraw(cx);

    let label = shortcut_of(DocumentMenuCommand::Format(InlineFormat::Bold), cx)
        .expect("加粗这一行总有键位可显示");
    let expected = if cfg!(target_os = "macos") { "⌥⌘B" } else { "Alt+Super+B" };
    assert_eq!(label, expected, "菜单那一列要写用户自己定的那颗键");
    assert!(
        cx.debug_bounds(shortcut_selector(expected)).is_some(),
        "改过的键位没渲染进菜单那一列"
    );
    assert!(
        cx.debug_bounds(shortcut_selector(if cfg!(target_os = "macos") { "⌘B" } else { "Super+B" })).is_none(),
        "默认键 ⌘B 不该还挂在屏幕上"
    );
}

/// 正文菜单开着时必须接管键盘：焦点陷阱激活，打字落在菜单上
/// 而不是遮罩后面的正文；Esc 关菜单并把焦点还回正文，继续打字落回原处。
#[gpui::test]
async fn the_open_document_menu_traps_keystrokes_and_returns_focus(
    cx: &mut TestAppContext,
) {
    init_editor_test_app(cx);
    let (editor, cx) = cx
        .add_window_view(|_window, cx| Editor::from_markdown(cx, TWO_PARAGRAPHS.to_string(), None));
    redraw(cx);
    // 先让正文握着焦点：关菜单时才有东西可还。
    let first_center = block_center(&editor, 0, cx);
    cx.simulate_click(first_center, Modifiers::none());
    redraw(cx);

    right_click(&editor, 0, cx);
    assert!(menu_is_open(&editor, cx), "前置：右键应打开正文菜单");
    cx.update(|window, cx| {
        assert!(
            gpui_kit::base::active_focus_trap(window, cx).is_some(),
            "正文菜单应登记焦点陷阱"
        );
    });
    cx.simulate_keystrokes("zz");
    redraw(cx);
    assert_eq!(
        buffer_text(&editor, cx),
        TWO_PARAGRAPHS,
        "菜单开着时打字不许进遮罩后面的正文"
    );

    cx.simulate_keystrokes("escape");
    redraw(cx);
    assert!(!menu_is_open(&editor, cx), "Esc 应关闭正文菜单");
    cx.simulate_keystrokes("x");
    redraw(cx);
    assert!(
        buffer_text(&editor, cx).contains("x"),
        "Esc 归还焦点后应能继续往正文里打字"
    );
}

/// 表格插入对话框是真模态：焦点陷阱挡住外围按键，回车确认、
/// Esc 取消，关闭后焦点归还正文。以前它只挡鼠标，回车与 vim 按键全都
/// 直接打进遮罩后面的正文。
#[gpui::test]
async fn the_table_insert_dialog_is_a_real_modal(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx
        .add_window_view(|_window, cx| Editor::from_markdown(cx, TWO_PARAGRAPHS.to_string(), None));
    redraw(cx);
    let first_center = block_center(&editor, 0, cx);
    cx.simulate_click(first_center, Modifiers::none());
    redraw(cx);
    right_click(&editor, 0, cx);
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.run_document_menu_command(DocumentMenuCommand::InsertTable, window, cx);
        });
    });
    redraw(cx);
    assert!(
        editor
            .read_with(cx, |editor, _| editor.table_insert_dialog.is_some()),
        "前置：插入表格对话框应打开"
    );
    cx.update(|window, cx| {
        assert!(
            gpui_kit::base::active_focus_trap(window, cx).is_some(),
            "表格插入对话框应登记焦点陷阱"
        );
    });
    cx.simulate_keystrokes("zz");
    redraw(cx);
    assert_eq!(
        buffer_text(&editor, cx),
        TWO_PARAGRAPHS,
        "对话框开着时打字不许进遮罩后面的正文"
    );

    // 回车 = 确认：插表、关对话框。
    cx.simulate_keystrokes("enter");
    redraw(cx);
    assert!(
        editor
            .read_with(cx, |editor, _| editor.table_insert_dialog.is_none()),
        "Enter 应确认并关闭对话框"
    );
    assert!(
        buffer_text(&editor, cx).contains("|  |  |"),
        "Enter 应把表格插进文档"
    );

    // 再开一次：Esc = 取消，焦点归还正文，继续打字落回原处。
    right_click(&editor, 0, cx);
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.run_document_menu_command(DocumentMenuCommand::InsertTable, window, cx);
        });
    });
    redraw(cx);
    cx.simulate_keystrokes("escape");
    redraw(cx);
    assert!(
        editor
            .read_with(cx, |editor, _| editor.table_insert_dialog.is_none()),
        "Esc 应取消并关闭对话框"
    );
    cx.simulate_keystrokes("x");
    redraw(cx);
    assert!(
        buffer_text(&editor, cx).contains("x"),
        "Esc 归还焦点后应能继续往正文里打字"
    );
}

/// 主面板每一行的行首图标（FP15）。三件事钉在一起：图标真的画出来且在面板之内、
/// 「图标列 + 真实字宽 + 键位列 + 二级箭头」装得下面板内框、屏上那份面板的宽与按
/// 当前语言量出来的几何一字不差。图标列漏算进 `row_width`，就是「一级标题」只剩
/// 「一级标」那处截字换个地方重演。
#[gpui::test]
async fn the_main_panel_rows_draw_their_icons_inside_the_measured_box(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx
        .add_window_view(|_window, cx| Editor::from_markdown(cx, TWO_PARAGRAPHS.to_string(), None));
    redraw(cx);
    right_click(&editor, 0, cx);

    let panel = cx
        .debug_bounds("editor-context-menu-panel")
        .expect("右键该有主面板");
    let rows = editor.read_with(cx, |editor, cx| editor.document_menu_rows(cx));
    let specs = rows
        .iter()
        .filter_map(|row| match row {
            DocumentMenuRow::Item { command, name, .. } => Some((
                *name,
                Some(*command),
                None,
                document_menu_command_icon(*command),
            )),
            DocumentMenuRow::Submenu { id, name } => {
                Some((*name, None, Some(*id), document_submenu_icon(*id)))
            }
            DocumentMenuRow::Separator | DocumentMenuRow::QuickActions => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        specs.iter().map(|(name, ..)| *name).collect::<Vec<_>>(),
        MAIN_ROWS.to_vec(),
        "主面板的行序与行名清单对不上"
    );

    let dimensions = Theme::default_theme().dimensions;
    let text_size = dimensions.menu_text_size;
    let strings = cx.update(|_window, app| app.global::<I18nManager>().strings().clone());
    let labels = specs
        .iter()
        .map(|(_, command, submenu, _)| match (command, submenu) {
            (Some(command), _) => document_menu_label(*command, &strings),
            (_, Some(id)) => document_submenu_label(*id, &strings),
            _ => String::new(),
        })
        .collect::<Vec<String>>();
    let shortcut_rows = specs
        .iter()
        .enumerate()
        .filter_map(|(index, (_, command, _, _))| {
            command
                .and_then(|command| shortcut_of(command, cx))
                .map(|label| (index, label))
        })
        .collect::<Vec<_>>();
    let label_widths = real_label_widths(&labels, text_size, cx);
    let shortcut_texts = shortcut_rows
        .iter()
        .map(|(_, label)| label.clone())
        .collect::<Vec<String>>();
    let shortcut_widths = real_label_widths(&shortcut_texts, text_size, cx);
    // 二级父行右侧那枚箭头：`menu_item` 画的就是这个字符（document_menu.rs 里的
    // `SUBMENU_ARROW`，模块私有，这里按同一个码位写一遍）。
    let arrow_width = real_label_widths(&["\u{203a}".to_string()], text_size, cx)[0];
    let mut shortcut_by_row = vec![0.0_f32; specs.len()];
    for (position, (row, _)) in shortcut_rows.iter().enumerate() {
        shortcut_by_row[*row] = shortcut_widths[position];
    }

    // 面板内框：面板宽减掉面板自己的内边距与边框，再减掉行自己的左右内边距。
    let inner_box = f32::from(panel.size.width)
        - (dimensions.menu_panel_padding + dimensions.dialog_border_width) * 2.0
        - dimensions.menu_item_padding_x * 2.0;
    for (index, (name, _, submenu, icon)) in specs.iter().enumerate() {
        let icon_path = icon.unwrap_or_else(|| panic!("{name} 这一行该有行首图标"));
        let icon_bounds = cx
            .debug_bounds(icon_selector(name))
            .unwrap_or_else(|| panic!("{name} 那一行的图标（{icon_path}）没画出来"));
        let row_box = row_bounds(name, cx);
        assert!(
            f32::from(icon_bounds.left()) >= f32::from(panel.left()),
            "{name} 的图标跑到面板左边之外：图标左缘 {:?} vs 面板左缘 {:?}",
            f32::from(icon_bounds.left()),
            f32::from(panel.left())
        );
        assert!(
            f32::from(row_box.right()) <= f32::from(panel.right()) + 0.5,
            "{name} 这一行顶到面板之外了：行右缘 {:?} vs 面板右缘 {:?}",
            f32::from(row_box.right()),
            f32::from(panel.right())
        );
        // 图标那一列 + 标签 + 键位列（+ 二级的箭头）要在内框里。
        let mut needed = MENU_ICON_SIZE + MENU_ROW_GAP + label_widths[index];
        needed += shortcut_by_row[index];
        if shortcut_by_row[index] > 0.0 {
            needed += MENU_ROW_GAP;
        }
        if submenu.is_some() {
            needed += MENU_ROW_GAP + arrow_width;
        }
        assert!(
            inner_box + 0.5 >= needed,
            "{name} 这一行装不进面板内框：内框 {inner_box:?} vs 要占 {needed:?}（标签「{}」实测 {:?}，图标列 {}）",
            labels[index],
            label_widths[index],
            MENU_ICON_SIZE + MENU_ROW_GAP
        );
    }

    // 屏上的面板宽与按当前语言算出来的几何一致，渲染处不许另算一套。分节线也在其中：
    // 少了四条，面板高度就差出四条分节线的高度。
    let geometry = cx.update(|window, app| {
        let mut theme = app.global::<ThemeManager>().derived_theme(app).as_ref().clone();
        crate::config::EditorSettings::apply_ui_typography(app, &mut theme);
        DocumentMenuGeometry::measure_in_window(&rows, &strings, &theme, window, app)
    });
    assert_eq!(
        f32::from(panel.size.width),
        f32::from(geometry.size.width),
        "屏上的面板宽与按当前语言算出来的对不上"
    );
    assert_eq!(
        f32::from(panel.size.height),
        f32::from(geometry.size.height),
        "屏上的面板高与按当前语言算出来的对不上"
    );
}

/// 图标条那一颗点下去走的是与键位同一条路：「剪切」把选中的那段收进剪贴板、从文档里删掉，
/// 菜单同时收起。这一行不给文字，点得动与点不动都得从这一条用例上看得出来的差别。
#[gpui::test]
async fn clicking_the_strip_button_runs_the_same_action_as_the_key(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx
        .add_window_view(|_window, cx| Editor::from_markdown(cx, TWO_PARAGRAPHS.to_string(), None));
    redraw(cx);

    select_head_of_first_block(&editor, cx);
    right_click(&editor, 0, cx);
    let bounds = quick_action_bounds("cut", cx);
    cx.simulate_click(
        point(
            bounds.left() + bounds.size.width * 0.5,
            bounds.top() + bounds.size.height * 0.5,
        ),
        Modifiers::none(),
    );
    redraw(cx);

    assert_eq!(
        buffer_text(&editor, cx),
        " one\n\nbeta two\n",
        "图标条上的「剪切」没走 ⌘X 那一条实现"
    );
    assert!(!menu_is_open(&editor, cx), "点完一颗该收起菜单");
    assert_eq!(
        cx.update(|_window, cx| cx.read_from_clipboard().and_then(|item| item.text()))
            .as_deref(),
        Some("alpha"),
        "剪下来的那五个字该在剪贴板里"
    );
}

#[gpui::test]
fn document_menu_geometry_fits_measured_punctuation_in_custom_labels(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (_, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, TWO_PARAGRAPHS.into(), None));
    let mut strings = I18nStrings::en_us();
    strings.context_menu_copy_as_markdown = "+".repeat(120);
    let theme = Theme::default_theme();
    let rows = vec![DocumentMenuRow::Item {
        command: DocumentMenuCommand::CopyAsMarkdown,
        name: "copy-as-markdown",
        enabled: true,
    }];
    let measured = real_label_widths(
        &[strings.context_menu_copy_as_markdown.clone()],
        theme.dimensions.menu_text_size,
        cx,
    )[0];
    let geometry = cx.update(|window, cx| {
        DocumentMenuGeometry::measure_in_window(&rows, &strings, &theme, window, cx)
    });
    let required = measured
        + MENU_ICON_SIZE
        + MENU_ROW_GAP
        + theme.dimensions.menu_item_padding_x * 2.0
        + theme.dimensions.menu_panel_padding * 2.0
        + theme.dimensions.dialog_border_width * 2.0;
    assert!(
        f32::from(geometry.size.width) >= required,
        "定位用的面板宽度必须容纳实际字宽：{} < {required}",
        f32::from(geometry.size.width)
    );
}

/// 剪贴板可用性在菜单打开时拍一次快照：菜单开着期间每帧重读两次剪贴板是白付的，
/// 而开菜单期间用户也改不了剪贴板内容。关掉再开才读新的。
#[gpui::test]
async fn paste_availability_is_snapshotted_when_the_menu_opens(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, "正文".into(), None));
    redraw(cx);
    let paste_index = DOCUMENT_MENU_QUICK_ACTIONS
        .iter()
        .position(|command| *command == DocumentMenuCommand::Paste)
        .expect("图标条里有粘贴");
    right_click(&editor, 0, cx);
    assert!(
        !quick_action_states(&editor, cx)[paste_index],
        "剪贴板为空时粘贴该灰着"
    );
    cx.update(|_window, cx| {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("新内容".into()))
    });
    redraw(cx);
    assert!(
        !quick_action_states(&editor, cx)[paste_index],
        "菜单打开期间的判定应来自打开时的快照"
    );
    cx.simulate_keystrokes("escape");
    redraw(cx);
    right_click(&editor, 0, cx);
    assert!(
        quick_action_states(&editor, cx)[paste_index],
        "重新打开菜单应读到新的剪贴板状态"
    );
}

/// 菜单开着期间行与主题都不变：几何实测一次就该复用，光标闪烁的每一帧重测
/// 全部 label/快捷键/箭头是白付的。
#[gpui::test]
async fn menu_geometry_is_measured_once_per_open(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, "正文".into(), None));
    redraw(cx);
    right_click(&editor, 0, cx);
    let after_open = editor.read_with(cx, |editor, _| editor.context_menu_measurements.get());
    redraw(cx);
    redraw(cx);
    let after_frames = editor.read_with(cx, |editor, _| editor.context_menu_measurements.get());
    assert_eq!(
        after_frames, after_open,
        "菜单开着期间又重测了 {} 次几何",
        after_frames - after_open
    );
}
