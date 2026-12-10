//! 命令面板新增的两组（「编辑」两条与「格式」十条）逐条从面板执行一遍、比缓冲区。
//!
//! 面板的输入框把窗口焦点借走之后，块那一层的处理者不在派发路径里，这一族命令因此在
//! 编辑器层收口（判定见 `Editor::block_focus_is_live`）；从面板执行正好把这条收口走满。
//! 系统菜单栏那五组的可达性另有 `window_menu::every_menu_bar_command_has_a_handler`
//! 用菜单启用判定把守，同一个判定在这里用不上：实测 `Newline`、`BoldSelection` 都报
//! 不可用，而同一窗口里真的派发却写得出字节。

use super::common::*;
use crate::commands::commands;
use crate::components::Block;
use gpui::{ClipboardItem, Entity, VisualTestContext};

const DOC: &str = "alpha one\n\nbeta two\n";
const STYLED: &str = "alpha **one** beta\n";
const MARKDOWN_DOC: &str = "前 **加粗** 后\n\n另一段\n";
const URL: &str = "https://example.test";

#[gpui::test]
fn annotating_a_selection_from_the_command_palette_keeps_the_original_target(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    cx.update(|cx| crate::config::EditorSettings::set_critic_markup_in_memory(cx, true));
    let (editor, cx) = open_editor(DOC, cx);
    redraw(cx);
    select(&editor, 0, 0..5, cx);
    open_palette(&editor, cx);
    for _ in 0..registry_index("add_annotation") {
        cx.simulate_keystrokes("down");
    }
    cx.simulate_keystrokes("enter");
    redraw(cx);
    assert!(editor.read_with(cx, |editor, _| editor.modal_is_open() && editor.command_palette.is_none()));
    cx.simulate_input("见 <<}");
    redraw(cx);
    let save = cx.debug_bounds("annotation-save").unwrap();
    cx.simulate_click(save.center(), gpui::Modifiers::none());
    redraw(cx);
    assert_eq!(buffer_text(&editor, cx), "{==alpha==}{>>见 \\<\\<\\}<<} one\n\nbeta two\n");
}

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

fn select(
    editor: &Entity<Editor>,
    index: usize,
    range: std::ops::Range<usize>,
    cx: &mut VisualTestContext,
) {
    let block = visible_block(editor, index, cx);
    editor.update(cx, |editor, _cx| editor.focus_block(block.entity_id()));
    block.update(cx, |block, _cx| block.selected_range = range);
    redraw(cx);
}

fn set_clipboard(text: &str, cx: &mut VisualTestContext) {
    let text = text.to_string();
    cx.update(|_window, cx| cx.write_to_clipboard(ClipboardItem::new_string(text)));
}

fn clipboard_text(cx: &mut VisualTestContext) -> Option<String> {
    cx.update(|_window, cx| cx.read_from_clipboard().and_then(|item| item.text()))
}

fn open_editor<'a>(
    text: &'static str,
    cx: &'a mut TestAppContext,
) -> (Entity<Editor>, &'a mut VisualTestContext) {
    cx.add_window_view(|_window, cx| Editor::from_markdown(cx, text.to_string(), None))
}

/// 打开面板：先激活窗口（浮层要接住键盘），再走与 ⇧⌘P 同一条入口。
fn open_palette(editor: &Entity<Editor>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        window.activate_window();
        editor.update(cx, |editor, cx| editor.toggle_command_palette(window, cx));
    });
    redraw(cx);
}

/// 阅读模式是只读视图：写命令在面板里回车只会静默 no-op，不该列出来；
/// 复制、导出这类不改缓冲区的命令照旧可见。
#[gpui::test]
async fn palette_hides_write_commands_in_reading_mode(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = open_editor(DOC, cx);
    redraw(cx);
    select(&editor, 0, 0..5, cx);
    editor.update(cx, |editor, cx| editor.toggle_reading_mode(cx));
    redraw(cx);
    assert!(editor.read_with(cx, |editor, _| editor.is_read_only()));
    open_palette(&editor, cx);
    let ids = editor.update(cx, |editor, cx| {
        editor
            .filtered_commands(cx)
            .iter()
            .map(|entry| entry.id)
            .collect::<Vec<_>>()
    });
    assert!(ids.contains(&"copy_as_markdown"), "非写命令仍应列出");
    assert!(!ids.contains(&"bold_selection"), "只读视图不应列出写命令");
    assert!(!ids.contains(&"format_document"), "格式文档也是写命令");
}

#[gpui::test]
async fn closing_the_palette_releases_its_command_state(cx: &mut TestAppContext) {    init_editor_test_app(cx);
    let (editor, cx) = open_editor(DOC, cx);
    redraw(cx);
    select(&editor, 0, 0..5, cx);
    open_palette(&editor, cx);
    let state = editor.read_with(cx, |editor, _| {
        editor.command_palette.as_ref().unwrap().list.downgrade()
    });
    cx.simulate_keystrokes("escape");
    for _ in 0..3 {
        redraw(cx);
    }
    assert!(
        state.upgrade().is_none(),
        "关闭并移除旧帧后，命令模型不能通过自身回调保留列表实体"
    );
}

#[gpui::test]
async fn palette_query_edits_at_the_caret_and_undo_preserves_the_document(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = open_editor(DOC, cx);
    open_palette(&editor, cx);
    cx.simulate_input("alpha");
    cx.simulate_keystrokes("left backspace");
    editor.read_with(cx, |editor, cx| {
        assert_eq!(
            editor
                .command_palette
                .as_ref()
                .unwrap()
                .input
                .read(cx)
                .value()
                .as_ref(),
            "alpa"
        );
        assert_eq!(editor.buffer.text(), DOC);
    });
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-z"
    } else {
        "ctrl-z"
    });
    editor.read_with(cx, |editor, cx| {
        assert_eq!(
            editor
                .command_palette
                .as_ref()
                .unwrap()
                .input
                .read(cx)
                .value()
                .as_ref(),
            "alpha"
        );
        assert_eq!(editor.buffer.text(), DOC);
    });
    set_clipboard("段落\n格式", cx);
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-a cmd-v"
    } else {
        "ctrl-a ctrl-v"
    });
    editor.read_with(cx, |editor, cx| {
        assert_eq!(
            editor
                .command_palette
                .as_ref()
                .unwrap()
                .input
                .read(cx)
                .value()
                .as_ref(),
            "段落 格式"
        );
        assert_eq!(editor.buffer.text(), DOC);
    });
    cx.simulate_keystrokes("escape");
    assert!(editor.read_with(cx, |editor, _| editor.command_palette.is_none()));
}

#[gpui::test]
async fn palette_stays_within_a_short_window(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = open_editor(DOC, cx);
    cx.simulate_resize(gpui::size(px(680.0), px(340.0)));
    open_palette(&editor, cx);
    let overlay = cx.debug_bounds("command-palette-overlay").unwrap();
    let panel = cx.debug_bounds("command-palette-panel").unwrap();
    assert!(
        panel.bottom() <= overlay.bottom(),
        "命令面板不能越过窗口：{panel:?}，可用区域 {overlay:?}"
    );
    cx.simulate_keystrokes("up");
    redraw(cx);
    let count = commands().len();
    cx.update(|window, _| {
        use gpui_kit::test::TestWindowExt as _;
        let item = window.find(gpui_kit::component::IndexPath::new(count - 1));
        assert_eq!(item.role(), Some(gpui::Role::ListBoxOption));
        assert!(item.visible());
        assert!(item.bounds().top() >= panel.top() && item.bounds().bottom() <= panel.bottom());
    });
}

/// ⇧⌘P 面板与 ⌘P 同一条口径：偏上居中、叠在正文上，不换掉正文、不留灰板。
#[gpui::test]
async fn command_palette_panel_floats_top_centered_over_the_document(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = open_editor(DOC, cx);
    redraw(cx);
    let before = cx
        .debug_bounds("editor-scroll")
        .expect("夹具：正文的滚动容器应该在");

    open_palette(&editor, cx);

    let after = cx
        .debug_bounds("editor-scroll")
        .expect("⇧⌘P 面板开着时正文应仍渲染在面板后面");
    assert_eq!(
        before, after,
        "面板是叠上去的，正文几何不应被挤动：{before:?} -> {after:?}"
    );
    let overlay = cx.debug_bounds("command-palette-overlay").expect("遮罩应已绘制");
    let panel = cx.debug_bounds("command-palette-panel").expect("面板应已绘制");
    let overlay_center: f32 = (overlay.origin.x + overlay.size.width / 2.0).into();
    let panel_center: f32 = (panel.origin.x + panel.size.width / 2.0).into();
    assert!(
        (panel_center - overlay_center).abs() <= 1.0,
        "面板应水平居中：panel={panel:?} overlay={overlay:?}"
    );
    let top_offset: f32 = (panel.origin.y - overlay.origin.y).into();
    assert!(
        (top_offset - 64.0).abs() <= 1.0,
        "面板应偏上（距浮层顶 64）：{top_offset}"
    );
}

/// 注册表里这条命令排第几：面板没输入查询时列的就是这份顺序，
/// 按下标走到那一条再回车，用例不依赖界面语言。
fn registry_index(id: &str) -> usize {
    commands()
        .iter()
        .position(|spec| spec.id == id)
        .unwrap_or_else(|| panic!("命令注册表里没有 {id}"))
}

#[gpui::test]
#[ignore = "慢用例（>1s）：本地默认跳过，CI 跑"]
async fn the_palette_runs_the_inline_format_commands(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    for (id, document, selection, expected) in [
        (
            "bold_selection",
            DOC,
            0..5usize,
            "**alpha** one\n\nbeta two\n",
        ),
        ("italic_selection", DOC, 0..5, "*alpha* one\n\nbeta two\n"),
        (
            "underline_selection",
            DOC,
            0..5,
            "<u>alpha</u> one\n\nbeta two\n",
        ),
        (
            "strikethrough_selection",
            DOC,
            0..5,
            "~~alpha~~ one\n\nbeta two\n",
        ),
        ("code_selection", DOC, 0..5, "`alpha` one\n\nbeta two\n"),
        (
            "highlight_selection",
            DOC,
            0..5,
            "==alpha== one\n\nbeta two\n",
        ),
        (
            "superscript_selection",
            DOC,
            0..5,
            "<sup>alpha</sup> one\n\nbeta two\n",
        ),
        (
            "subscript_selection",
            DOC,
            0..5,
            "<sub>alpha</sub> one\n\nbeta two\n",
        ),
        ("link_selection", DOC, 0..5, "[alpha]() one\n\nbeta two\n"),
        ("clear_format_selection", STYLED, 6..9, "alpha one beta\n"),
    ] {
        let (editor, cx) = open_editor(document, cx);
        redraw(cx);
        select(&editor, 0, selection.clone(), cx);

        open_palette(&editor, cx);
        for _ in 0..registry_index(id) {
            cx.simulate_keystrokes("down");
        }
        cx.simulate_keystrokes("enter");
        redraw(cx);

        assert_eq!(
            buffer_text(&editor, cx),
            expected,
            "{id} 从命令面板执行之后缓冲区不对"
        );
        assert!(
            editor.read_with(cx, |editor, _| editor.command_palette.is_none()),
            "{id} 执行完面板该收起"
        );
    }
}

/// 面板执行选中项必须认**平台真会发出来的键名**。gpui 三个平台都把 Return 键报成
/// `"enter"`（`vendor/gpui/crates/gpui_macos/src/events.rs`、`vendor/gpui/crates/gpui_windows/src/events.rs`
/// 的 `VK_RETURN`、`platform/linux/platform.rs` 的 `Keysym::Return`），
/// `Keystroke::parse` 又不做 enter/return 归一，所以匹配 `"return"` 的那一支在生产里
/// 永不命中——面板只能用鼠标点。守卫若自己发 `"return"`，造的正是 OS 永不产生的字符串，
/// 于是十二条面板用例全绿而功能是死的。
#[gpui::test]
async fn the_command_palette_executes_on_the_platform_enter_key(cx: &mut TestAppContext) {
    init_editor_test_app(cx);

    let (editor, cx) = open_editor(DOC, cx);
    redraw(cx);
    select(&editor, 0, 0..5, cx);

    open_palette(&editor, cx);
    for _ in 0..registry_index("bold_selection") {
        cx.simulate_keystrokes("down");
    }
    cx.simulate_keystrokes("enter");
    redraw(cx);

    assert_eq!(
        buffer_text(&editor, cx),
        "**alpha** one\n\nbeta two\n",
        "按平台真发的 Enter 应当执行选中的「加粗」，与键位那条走同一处实现"
    );
    assert!(
        editor.read_with(cx, |editor, _| editor.command_palette.is_none()),
        "执行完面板该收起"
    );
}

/// 输入法组合期间的回车不执行命令，提交之后才允许确认。
#[gpui::test]
async fn the_command_palette_ignores_enter_during_ime_composition(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = open_editor(DOC, cx);
    redraw(cx);
    select(&editor, 0, 0..5, cx);
    open_palette(&editor, cx);
    let input = editor.read_with(cx, |editor, _| {
        editor.command_palette.as_ref().unwrap().input.clone()
    });
    cx.update(|window, cx| {
        input.update(cx, |input, cx| {
            input.replace_and_mark_text_in_range(None, "zhong", Some(5..5), window, cx);
        })
    });
    cx.simulate_keystrokes("enter");
    redraw(cx);
    assert!(editor.read_with(cx, |editor, _| editor.command_palette.is_some()));
    assert_eq!(buffer_text(&editor, cx), DOC);
    cx.update(|window, cx| input.update(cx, |input, cx| input.unmark_text(window, cx)));
    cx.simulate_keystrokes("enter");
    redraw(cx);
    assert!(editor.read_with(cx, |editor, _| editor.command_palette.is_none()));
}

#[gpui::test]
async fn the_palette_runs_the_clipboard_commands(cx: &mut TestAppContext) {
    init_editor_test_app(cx);

    // 「粘贴为纯文本」：剪贴板里只有一个网址时，落的还是那几个字，
    // 不写成「选中文字」那一条链接。选区是字节偏移。
    let (editor, cx) = open_editor("选中文字\n\n别段\n", cx);
    redraw(cx);
    set_clipboard(URL, cx);
    select(&editor, 0, 0..12, cx);
    open_palette(&editor, cx);
    for _ in 0..registry_index("paste_as_plain_text") {
        cx.simulate_keystrokes("down");
    }
    cx.simulate_keystrokes("enter");
    redraw(cx);
    assert_eq!(
        buffer_text(&editor, cx),
        "https://example.test\n\n别段\n",
        "「粘贴为纯文本」从面板执行要对齐键位那条"
    );

    // 「复制为 Markdown」：没有选区时给整篇源码，文件字节不动。
    let (editor, cx) = open_editor(MARKDOWN_DOC, cx);
    redraw(cx);
    open_palette(&editor, cx);
    for _ in 0..registry_index("copy_as_markdown") {
        cx.simulate_keystrokes("down");
    }
    cx.simulate_keystrokes("enter");
    redraw(cx);
    assert_eq!(
        clipboard_text(cx).as_deref(),
        Some(MARKDOWN_DOC),
        "剪贴板里要带 `**`，那是文件里的那几个字节"
    );
    assert_eq!(buffer_text(&editor, cx), MARKDOWN_DOC, "复制不该改文档");
}
/// 面板上一条的标签随界面语言变，用例取当下那份标签当查询词，不写死中文或英文。
fn command_label(id: &str, cx: &mut VisualTestContext) -> String {
    let spec = commands()
        .iter()
        .find(|spec| spec.id == id)
        .unwrap_or_else(|| panic!("命令注册表里没有 {id}"));
    cx.update(|_window, cx| spec.label(cx.global::<crate::i18n::I18nManager>().strings()))
}

/// 打字筛出那一条再回车：执行的是筛后列表的第 0 行，不是注册表原顺序的那一行。
#[gpui::test]
async fn typing_then_enter_runs_the_row_the_query_left(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = open_editor(DOC, cx);
    redraw(cx);
    select(&editor, 0, 0..5, cx);
    open_palette(&editor, cx);
    let label = command_label("bold_selection", cx);
    cx.simulate_input(&label);
    cx.simulate_keystrokes("enter");
    redraw(cx);
    assert_eq!(
        buffer_text(&editor, cx),
        "**alpha** one\n\nbeta two\n",
        "查询筛出「{label}」之后回车，该执行这一条"
    );
    assert!(
        editor.read_with(cx, |editor, _| editor.command_palette.is_none()),
        "执行完面板该收起"
    );
}

/// 查询没命中时回车：不执行、不收场，留着让人改查询词。
#[gpui::test]
async fn enter_with_no_matching_row_runs_nothing(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = open_editor(DOC, cx);
    redraw(cx);
    select(&editor, 0, 0..5, cx);
    open_palette(&editor, cx);
    cx.simulate_input("不可能命中任何一条的查询zzz");
    cx.simulate_keystrokes("enter");
    redraw(cx);
    assert_eq!(buffer_text(&editor, cx), DOC, "没有命中就不该动文档");
    assert!(
        editor.read_with(cx, |editor, _| editor.command_palette.is_some()),
        "没执行成，面板该留着"
    );
}

/// 面板 Down 只有 saturating_add、没有 clamp/环绕：滚过末条后 selected
/// 无限自增，此后按 Up 要连按很多次才回到范围内（看起来「按了没动」）。
/// quick_open 那一份用 rem_euclid 环绕，这里应是同一判据
/// （评审 v0.2.6 未验证 19）。
#[gpui::test]
async fn command_palette_selection_wraps_within_entries(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = open_editor(DOC, cx);
    open_palette(&editor, cx);

    // 空查询时面板列的就是注册表顺序（registry_index 同一判据）。
    let count = commands().len();
    assert!(count > 1, "前置：面板条目多于一条");

    // 连按 Down 越过末条：环绕回起点侧，落点可精确推演为 (count+3) % count。
    for _ in 0..(count + 3) {
        cx.simulate_keystrokes("down");
    }
    let expected_after_downs = (count + 3) % count;
    editor.read_with(cx, |editor, cx| {
        let selected = editor.command_palette.as_ref().expect("面板开着").list.read(cx).selected_index().unwrap().row;
        assert_eq!(
            selected, expected_after_downs,
            "Down 越过末条应环绕：selected={selected} 条目数={count}"
        );
    });

    // 回到首条后再按 Up：环绕到末条，而不是钉死在 0。
    for _ in 0..expected_after_downs {
        cx.simulate_keystrokes("up");
    }
    cx.simulate_keystrokes("up");
    editor.read_with(cx, |editor, cx| {
        let selected = editor.command_palette.as_ref().expect("面板开着").list.read(cx).selected_index().unwrap().row;
        assert_eq!(
            selected,
            count - 1,
            "首条按 Up 应环绕到末条：selected={selected} 条目数={count}"
        );
    });
}

#[gpui::test]
async fn palette_click_uses_the_revised_query_after_an_empty_result(cx: &mut TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    init_editor_test_app(cx);
    let (editor, cx) = open_editor(DOC, cx);
    redraw(cx);
    select(&editor, 0, 0..5, cx);
    open_palette(&editor, cx);
    cx.simulate_input("no-matching-command-xyz");
    cx.simulate_keystrokes("enter");
    assert!(editor.read_with(cx, |editor, _| editor.command_palette.is_some()));
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    });
    let label = command_label("bold_selection", cx);
    cx.simulate_input(&label);
    redraw(cx);
    cx.update(|window, cx| window.click(gpui_kit::component::IndexPath::new(0), cx));
    redraw(cx);
    assert_eq!(buffer_text(&editor, cx), "**alpha** one\n\nbeta two\n");
    assert!(editor.read_with(cx, |editor, _| editor.command_palette.is_none()));
}

/// ⌘P 与 ⇧⌘P 互斥：打开一个必须关掉另一个，不能出现「有焦点、没 UI」的幽灵浮层。
#[gpui::test]
async fn quick_open_and_command_palette_close_each_other(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx.add_window_view(|_, cx| {
        Editor::from_markdown(cx, "alpha".to_string(), None)
    });
    redraw(cx);
    editor.update_in(cx, |editor, window, cx| {
        editor.toggle_quick_open(window, cx);
        assert!(editor.quick_open.is_some());
        editor.toggle_command_palette(window, cx);
        assert!(
            editor.quick_open.is_none(),
            "打开命令面板后快速切换浮层还开着：它会占着焦点但没有 UI"
        );
        assert!(editor.command_palette.is_some());
    });
    redraw(cx);
    editor.update_in(cx, |editor, window, cx| {
        editor.toggle_quick_open(window, cx);
        assert!(
            editor.command_palette.is_none(),
            "打开快速切换后命令面板还开着"
        );
        assert!(editor.quick_open.is_some());
    });
}

/// 命令面板每帧都会取过滤后的命令清单：查询没变时应复用缓存，
/// 不再逐帧重新本地化文案、构造 boxed action 并过滤一遍。
#[gpui::test]
async fn command_palette_reuses_filtered_entries_between_frames(cx: &mut TestAppContext) {
    use crate::editor::command_palette::command_palette_probe;
    init_editor_test_app(cx);
    cx.update(|cx| crate::app_menu::init(cx));
    let (editor, cx) =
        cx.add_window_view(|_window, cx| Editor::from_markdown(cx, String::new(), None));
    cx.update(|window, cx| {
        window.activate_window();
        editor.update(cx, |editor, cx| editor.toggle_command_palette(window, cx));
    });
    redraw(cx);
    redraw(cx);
    let built = command_palette_probe::entries_built();
    assert!(built > 0, "前置：首帧应构造过条目");

    redraw(cx);
    redraw(cx);
    assert_eq!(
        command_palette_probe::entries_built(),
        built,
        "静止帧不该重建命令条目"
    );

    cx.simulate_input("a");
    redraw(cx);
    assert!(
        command_palette_probe::entries_built() > built,
        "查询变化后应重建一次条目"
    );
}
