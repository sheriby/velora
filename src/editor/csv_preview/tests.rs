use std::fs;

use crate::editor::Editor;
use crate::editor::tests::common::{init_editor_test_app, redraw, temp_export_path};
use gpui::{App, Modifiers, MouseButton, TestAppContext};

use super::{CsvCell, CsvRows};

const CSV: &str = include_str!("../../../fixtures/csv-editing.csv");

#[gpui::test]
fn csv_grid_scrolls_horizontally_from_the_body(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (_, cx) = cx
        .add_window_view(|_, cx| Editor::from_file_source(cx, CSV.into(), Some("宽表.csv".into())));
    cx.simulate_resize(gpui::size(gpui::px(680.0), gpui::px(500.0)));
    redraw(cx);
    redraw(cx);
    let grid = cx.debug_bounds("csv-grid").expect("CSV 网格");
    let start = cx.debug_bounds("csv-header-1").expect("备注表头");
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: grid.center(),
        delta: gpui::ScrollDelta::Lines(gpui::point(0.0, -3.0)),
        modifiers: Modifiers {
            shift: true,
            ..Modifiers::none()
        },
        touch_phase: gpui::TouchPhase::Moved,
    });
    redraw(cx);
    let after_shift = cx
        .debug_bounds("csv-header-1")
        .expect("备注表头仍在滚动范围内");
    assert!(
        after_shift.left() < start.left(),
        "Shift 加滚轮应横向移动表格"
    );

    cx.simulate_event(gpui::ScrollWheelEvent {
        position: grid.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(-64.0), gpui::px(0.0))),
        modifiers: Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
    });
    redraw(cx);
    let after_horizontal = cx
        .debug_bounds("csv-header-1")
        .expect("备注表头仍在滚动范围内");
    let body = cx.debug_bounds("csv-cell-0-1").expect("备注单元格");
    assert!(
        after_horizontal.left() < after_shift.left(),
        "横向手势应继续移动表格"
    );
    assert!(
        (after_horizontal.left() - body.left()).abs() < gpui::px(1.0),
        "表头和数据列应同步滚动"
    );
}

#[gpui::test]
fn csv_grid_keeps_long_multiline_cells_on_one_line_with_a_newline_marker(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (_, cx) = cx.add_window_view(|_, cx| {
        let source = format!(
            "备注,数量\n\"{}\n第二行\n第三行\",1\n短文本,2\n",
            "长地址ABC0123456789".repeat(12)
        );
        Editor::from_file_source(cx, source, Some("多行.csv".into()))
    });
    redraw(cx);
    redraw(cx);
    let text = cx.debug_bounds("csv-cell-text-1-0").expect("长文本的首行");
    let marker = cx
        .debug_bounds("csv-newline-1-0")
        .expect("截断时仍要显示换行标记");
    let cell = cx.debug_bounds("csv-cell-0-0").expect("首条记录");
    let next = cx.debug_bounds("csv-cell-1-0").expect("普通单行记录");
    assert_eq!(
        cell.size.height, next.size.height,
        "多行内容不应改变表格行高"
    );
    assert_eq!(marker.top(), text.top());
    assert!(text.right() <= marker.left() && marker.right() <= cell.right());
    assert!(cx.debug_bounds("csv-newline-2-0").is_none());
}

#[gpui::test]
fn csv_editing_a_cell_updates_the_source_and_can_be_undone(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        Editor::from_file_source(cx, CSV.into(), Some("水果.csv".into()))
    });
    redraw(cx);
    redraw(cx);
    let position = cx
        .debug_bounds("csv-cell-0-1")
        .expect("应显示备注单元格")
        .center();
    cx.simulate_event(gpui::MouseDownEvent {
        button: MouseButton::Left,
        position,
        modifiers: Modifiers::none(),
        click_count: 2,
        first_mouse: false,
    });
    cx.simulate_event(gpui::MouseUpEvent {
        button: MouseButton::Left,
        position,
        modifiers: Modifiers::none(),
        click_count: 2,
    });
    redraw(cx);
    cx.simulate_input("酸,甜");
    cx.simulate_keystrokes("enter");
    redraw(cx);
    let expected = CSV.replace("甜,脆", "酸,甜");
    assert!(
        editor.read_with(cx, |editor, _| editor.buffer.matches_text(&expected)),
        "提交后只有目标单元格发生变化"
    );
    assert!(cx.debug_bounds("csv-table-preview").is_some());

    cx.simulate_keystrokes("ctrl-z");
    redraw(cx);
    assert!(
        editor.read_with(cx, |editor, _| editor.buffer.matches_text(CSV)),
        "表格内撤销后应恢复原文件内容"
    );
}

#[test]
fn csv_field_edits_preserve_other_bytes_and_fill_missing_cells() {
    let source = "\n标题,第二列,第三列\n\n\"旧\",\"保持引号\",\n\"第一行\n第二行\",末尾";
    let records = CsvRows::parse(source).expect("读取记录");
    let edited = |record, column, text| {
        let cell = CsvCell { record, column };
        let span = records.record_span(cell).expect("定位记录");
        let (range, replacement) = records
            .replace_cell(cell, &source[span.clone()], text)
            .expect("定位并编码字段");
        let mut result = source.to_owned();
        result.replace_range(
            span.start + range.start..span.start + range.end,
            &replacement,
        );
        result
    };
    assert_eq!(edited(0, 0, "新表头"), source.replace("标题", "新表头"));
    assert_eq!(edited(1, 0, "新"), source.replace("\"旧\"", "\"新\""));
    assert_eq!(edited(1, 2, "已填"), source.replace("\",\n", "\",已填\n"));
    assert_eq!(edited(2, 1, "A\nB"), source.replace("末尾", "\"A\nB\""));
    assert_eq!(edited(2, 2, "新列"), format!("{source},新列"));
}

#[gpui::test]
fn csv_short_table_keeps_the_unused_viewport_outside_the_grid(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (_, cx) = cx.add_window_view(|_, cx| {
        Editor::from_file_source(
            cx,
            "地区,数量\n上海,1\n杭州,2\n".into(),
            Some("短表.csv".into()),
        )
    });
    redraw(cx);
    redraw(cx);
    let grid = cx.debug_bounds("csv-grid").expect("应有表格边框");
    let viewport = cx.debug_bounds("csv-table-preview").expect("应有正文区域");
    let last = cx.debug_bounds("csv-cell-1-0").expect("应显示最后一条记录");
    assert!(grid.bottom() - last.bottom() < gpui::px(24.0));
    assert!(viewport.bottom() - grid.bottom() > gpui::px(100.0));
}

#[gpui::test]
fn csv_ctrl_tab_edits_source_and_refreshes_the_table(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let path = temp_export_path("水果", "CSV");
    let original = format!("\u{feff}{}", CSV.replace('\n', "\r\n"));
    fs::write(&path, &original).expect("写入带 BOM 和 CRLF 的 CSV");
    let cleanup = path.clone();
    cx.on_quit(move || fs::remove_file(cleanup).expect("移除 CSV 夹具"));
    let (editor, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let document = crate::editor::encoding::load_document(&path).expect("打开 CSV");
        Editor::from_loaded_document(cx, document, Some(path.clone()))
    });
    redraw(cx);
    redraw(cx);
    assert!(
        cx.debug_bounds("csv-table-preview").is_some(),
        "打开 CSV 应直接呈现表格"
    );
    editor.read_with(cx, |editor, cx| {
        let table = displayed_csv(editor, cx);
        assert_eq!(
            table.header.iter().take(3).collect::<Vec<_>>(),
            ["名称", "备注", "数量"]
        );
        assert_eq!(table.rows[0].get(1), Some("甜,脆"));
        assert_eq!(table.rows[0].get(3), Some("000001"));
        assert_eq!(table.rows[1].get(1), Some("第一行\n第二行 \"引号\""));
        assert_eq!(table.rows[1].get(2), Some(""));
        assert_eq!(table.rows.len(), 48);
        assert_eq!(table.columns, 12);
    });

    cx.simulate_input("误输入");
    assert_eq!(editor.read_with(cx, |editor, _| editor.buffer.text()), CSV);
    cx.simulate_keystrokes("ctrl-tab");
    redraw(cx);
    assert!(
        cx.debug_bounds("csv-table-preview").is_none(),
        "Ctrl+Tab 应切到源码"
    );

    cx.simulate_input("新");
    let edited = format!("新{CSV}");
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.buffer.text()),
        edited
    );

    cx.simulate_keystrokes("ctrl-tab");
    redraw(cx);
    redraw(cx);
    assert!(
        cx.debug_bounds("csv-table-preview").is_some(),
        "Ctrl+Tab 应切回表格"
    );
    editor.read_with(cx, |editor, cx| {
        assert_eq!(displayed_csv(editor, cx).header.get(0), Some("新名称"));
        assert_eq!(editor.buffer.text(), edited);
    });

    cx.simulate_keystrokes("ctrl-s");
    redraw(cx);
    let saved = fs::read_to_string(path).expect("读取保存后的 CSV");
    assert_eq!(saved, format!("\u{feff}{}", edited.replace('\n', "\r\n")));
}

#[gpui::test]
fn csv_workspace_tabs_restore_their_own_view_and_content(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let first = temp_export_path("水果", "csv");
    let second = temp_export_path("订单", "csv");
    fs::write(&first, CSV).expect("写入第一个 CSV");
    fs::write(&second, "订单,数量\nA001,7\n").expect("写入第二个 CSV");
    let cleanup = [first.clone(), second.clone()];
    cx.on_quit(move || {
        for path in cleanup {
            fs::remove_file(path).expect("移除 CSV 夹具");
        }
    });

    let (editor, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        Editor::from_markdown(cx, String::new(), None)
    });
    editor.update_in(cx, |editor, window, cx| {
        editor.open_workspace_file(first.clone(), window, cx)
    });
    redraw(cx);
    redraw(cx);
    editor.read_with(cx, |editor, cx| {
        assert_eq!(displayed_csv(editor, cx).header.get(0), Some("名称"));
    });
    cx.simulate_keystrokes("ctrl-tab");
    redraw(cx);

    editor.update_in(cx, |editor, window, cx| {
        editor.open_workspace_file(second.clone(), window, cx)
    });
    redraw(cx);
    redraw(cx);
    editor.read_with(cx, |editor, cx| {
        assert_eq!(displayed_csv(editor, cx).header.get(0), Some("订单"));
    });

    editor.update_in(cx, |editor, window, cx| {
        editor.open_workspace_file(first.clone(), window, cx)
    });
    redraw(cx);
    assert!(
        cx.debug_bounds("csv-table-preview").is_none(),
        "切回标签后应保留源码视图"
    );
    assert_eq!(editor.read_with(cx, |editor, _| editor.buffer.text()), CSV);
}

fn displayed_csv<'a>(editor: &'a Editor, cx: &'a App) -> &'a CsvRows {
    let preview = editor.csv_preview.as_ref().expect("CSV 预览已加载");
    let table = preview.table.as_ref().expect("CSV 记录应已装入表格");
    &table.read(cx).delegate().records
}

#[gpui::test]
fn csv_status_bar_switches_between_table_and_source(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        Editor::from_file_source(cx, CSV.into(), Some("水果.csv".into()))
    });
    redraw(cx);

    for preview_visible in [false, true] {
        let target = cx
            .debug_bounds("status-bar-view-mode-toggle")
            .expect("CSV 应显示右下角的视图切换按钮")
            .center();
        cx.simulate_mouse_down(target, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(target, MouseButton::Left, Modifiers::none());
        redraw(cx);
        assert_eq!(
            cx.debug_bounds("csv-table-preview").is_some(),
            preview_visible
        );
    }
    assert_eq!(editor.read_with(cx, |editor, _| editor.buffer.text()), CSV);
    assert!(!editor.read_with(cx, |editor, _| editor.document_dirty));
}
