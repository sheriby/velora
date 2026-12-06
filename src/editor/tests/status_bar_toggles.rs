use super::common::*;

use gpui::MouseButton;

/// 状态栏左端是左侧栏的常驻开关（issue #14：收起后面板整个不渲染，
/// 重开只能靠快捷键/菜单）。点击开合侧栏，再点一次回到原状。
#[gpui::test]
async fn status_bar_left_toggle_flips_the_workspace_sidebar(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, "正文".to_string(), None));
    redraw(cx);
    redraw(cx);

    let toggle = cx
        .debug_bounds("status-bar-sidebar-toggle")
        .expect("状态栏应有左侧栏开关");
    let open_before = editor.read_with(cx, |editor, _cx| editor.workspace.is_open);

    cx.simulate_mouse_down(toggle.center(), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(toggle.center(), MouseButton::Left, Modifiers::none());
    redraw(cx);
    redraw(cx);

    let open_after = editor.read_with(cx, |editor, _cx| editor.workspace.is_open);
    assert_eq!(open_after, !open_before, "点击左侧栏开关应翻转侧栏开合");

    let toggle = cx
        .debug_bounds("status-bar-sidebar-toggle")
        .expect("开合后开关仍在状态栏上");
    cx.simulate_mouse_down(toggle.center(), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(toggle.center(), MouseButton::Left, Modifiers::none());
    redraw(cx);
    redraw(cx);

    let open_restored = editor.read_with(cx, |editor, _cx| editor.workspace.is_open);
    assert_eq!(open_restored, open_before, "再点一次应回到原开合状态");
}

/// 状态栏引用的图标必须登记进资产表（main.rs 的 VeloraAssets 显式枚举），
/// 漏登记在真机上渲染为空，而按钮存在性断言逮不住它。
#[test]
fn status_bar_toggle_icons_are_registered_in_the_asset_source() {
    use gpui::AssetSource as _;
    let loaded = crate::VeloraAssets.load("icon/workspace/panel-left.svg");
    assert!(loaded.is_ok_and(|bytes| bytes.is_some()));
}
