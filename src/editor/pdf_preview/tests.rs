use super::{
    Annotation, AnnotationChange, AnnotationTarget, PdfTestDirectory, annotation_path,
    change_annotations, normalize_visual_rects, raster_quality, read_annotations,
};
use crate::editor::Editor;
use gpui_pdf::NormRect;
use std::fs;
use std::path::Path;

fn add_note(
    path: &Path,
    page: usize,
    quote: &str,
    occurrence: usize,
    note: &str,
) -> anyhow::Result<Vec<Annotation>> {
    change_annotations(
        path,
        AnnotationChange::Add {
            page,
            quote: quote.into(),
            occurrence,
            note: note.into(),
        },
    )
}

#[test]
fn pdf_annotations_round_trip_with_notes_and_legacy_compat() {
    let root = PdfTestDirectory::new();
    let pdf = root.path().join("原文.pdf");
    let original = include_bytes!("../../../fixtures/pdf/reading.pdf");
    fs::write(&pdf, original).unwrap();
    let store = root.path().join("separate").join("annotations.json");
    assert!(read_annotations(&store).unwrap().is_empty());

    // 旧版 JSON（没有 note 字段，且包含遗留 area 记录）也能无报错读取。
    let legacy = r#"[
        {"id": 11, "page": 0, "target": {"kind": "text", "quote": "legacy quote", "occurrence": 0}},
        {"id": 12, "page": 0, "target": {"kind": "area", "x": 0.1, "y": 0.2, "width": 0.3, "height": 0.2}}
    ]"#;
    fs::create_dir_all(store.parent().unwrap()).unwrap();
    fs::write(&store, legacy).unwrap();
    let parsed = read_annotations(&store).unwrap();
    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed[0].note, "");
    assert!(parsed[0].text_target().is_some());
    assert!(parsed[1].text_target().is_none());

    let after_add = add_note(&store, 0, "Velora draft evidence", 0, "核对引用数据").unwrap();
    let created = after_add.last().unwrap().clone();
    assert_eq!(created.page, 0);
    assert_eq!(created.note, "核对引用数据");
    assert_eq!(created.text_target(), Some(("Velora draft evidence", 0)));

    let after_update = change_annotations(
        &store,
        AnnotationChange::Update {
            id: created.id,
            note: "已核对完毕".into(),
        },
    )
    .unwrap();
    assert_eq!(
        after_update
            .iter()
            .find(|item| item.id == created.id)
            .unwrap()
            .note,
        "已核对完毕"
    );

    let after_remove = change_annotations(&store, AnnotationChange::Remove(created.id)).unwrap();
    assert!(after_remove.iter().all(|item| item.id != created.id));
    assert_eq!(fs::read(pdf).unwrap(), original);
}

#[test]
fn pdf_never_overwrites_corrupt_annotation_data() {
    let root = PdfTestDirectory::new();
    let store = root.path().join("annotations.json");
    fs::write(&store, "invalid JSON").unwrap();
    assert!(add_note(&store, 0, "quote", 0, "note").is_err());
    assert_eq!(fs::read_to_string(store).unwrap(), "invalid JSON");
}

#[test]
fn pdf_fixture_exposes_renderable_text() {
    let bytes = include_bytes!("../../../fixtures/pdf/reading.pdf");
    let document = gpui_pdf::parse(std::sync::Arc::new(bytes.to_vec())).unwrap();
    let text = gpui_pdf::extract_page_text(&document, 0).unwrap();
    assert!(text.text().contains("Velora draft evidence"));
    let image = gpui_pdf::render_page(&document, 0, 1.0).unwrap();
    assert!(image.size(0).width > gpui::DevicePixels(0));
}

#[test]
fn pdf_raster_quality_caps_high_dpi_work() {
    assert_eq!(raster_quality(1.0), 1.0);
    assert_eq!(raster_quality(1.5), 1.0);
    assert_eq!(2.0 * raster_quality(2.0), 1.5);
    assert_eq!(3.0 * raster_quality(3.0), 1.5);
}

#[test]
fn pdf_normalize_visual_rects_fixes_type3_thin_baseline_rects() {
    let page_h = 792.0;
    // 模拟 Chromium macOS 导出 PDF 的 Type3 字形：3 行基线间距 20pt，每行高度退化为 1pt。
    let thin = vec![
        NormRect {
            x: 0.1,
            y: (200.0 - 1.0) / page_h,
            w: 0.7,
            h: 1.0 / page_h,
        },
        NormRect {
            x: 0.1,
            y: (220.0 - 1.0) / page_h,
            w: 0.7,
            h: 1.0 / page_h,
        },
        NormRect {
            x: 0.1,
            y: (240.0 - 1.0) / page_h,
            w: 0.4,
            h: 1.0 / page_h,
        },
    ];
    let fixed = normalize_visual_rects(thin.clone(), page_h);
    assert_eq!(fixed.len(), 3);
    for (orig, norm) in thin.iter().zip(&fixed) {
        let height_pt = norm.h * page_h;
        assert!(
            height_pt >= 12.0 && height_pt <= 20.0,
            "退化基线应展开到正常字高，实际 {height_pt}pt"
        );
        assert!((norm.x - orig.x).abs() < 1e-6);
        assert!((norm.w - orig.w).abs() < 1e-6);
        let orig_baseline = orig.y + orig.h;
        assert!(norm.y < orig_baseline && norm.y + norm.h > orig_baseline);
    }

    // 正常轮廓字体框（高度 12pt）保持原样。
    let normal = vec![NormRect {
        x: 0.1,
        y: 100.0 / page_h,
        w: 0.5,
        h: 12.0 / page_h,
    }];
    let untouched = normalize_visual_rects(normal.clone(), page_h);
    assert_eq!(untouched, normal);
}

#[gpui::test]
fn pdf_selection_first_annotation_supports_add_edit_and_right_click_delete(
    cx: &mut gpui::TestAppContext,
) {
    use crate::editor::tests::common::{init_editor_test_app, redraw};
    use gpui::{Modifiers, MouseButton, point, px, size};
    use gpui_kit::test::TestWindowExt as _;

    init_editor_test_app(cx);
    let directory = PdfTestDirectory::new();
    let _config = crate::config::override_test_config_root(directory.path().join("config"));
    let path = directory.path().join("reading.pdf");
    let original = include_bytes!("../../../fixtures/pdf/reading.pdf");
    fs::write(&path, original).unwrap();
    let store = annotation_path(&path).unwrap();

    let (editor, visual) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    visual.simulate_resize(size(px(1200.0), px(760.0)));
    visual.update(|window, cx| {
        window.activate_window();
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file(path.clone(), window, cx);
        });
    });
    redraw(visual);
    redraw(visual);

    // 顶栏不再提供多余的区域高亮按钮，且有添加批注入口。
    assert!(visual.debug_bounds("pdf-area").is_none());
    assert!(visual.debug_bounds("pdf-add-annotation").is_some());

    // 先拖选文字：只选中文本、浮出选区工具栏，不会直接写入批注。
    let text_bounds = {
        let preview = editor.read_with(visual, |editor, _| editor.pdf_preview.clone().unwrap());
        let rect = preview.read_with(visual, |preview, _| {
            let page_text = match preview.page_text.get(&0) {
                Some(super::TextSlot::Ready(pt)) => pt,
                _ => panic!("首页文本层应已提取"),
            };
            let located = page_text.locate("Velora draft evidence", 0);
            assert!(!located.is_empty());
            preview.page_rect_to_screen(0, located[0]).unwrap()
        });
        rect
    };
    let drag_start = point(text_bounds.left() + px(4.0), text_bounds.center().y);
    let drag_end = point(text_bounds.right() - px(4.0), text_bounds.center().y);
    visual.update(|window, cx| {
        window.drag(drag_start, drag_end, cx);
    });
    redraw(visual);
    assert!(
        read_annotations(&store).unwrap().is_empty(),
        "仅选中文字不应自动创建批注"
    );

    // 右键选中文字打开选区右键菜单（包含添加批注与复制），关闭后继续走浮动工具栏。
    visual.simulate_mouse_down(text_bounds.center(), MouseButton::Right, Modifiers::none());
    visual.simulate_mouse_up(text_bounds.center(), MouseButton::Right, Modifiers::none());
    redraw(visual);
    assert!(
        visual
            .debug_bounds("pdf-selection-context-menu-panel")
            .is_some(),
        "PDF 选中文字后右键应打开选区菜单"
    );
    visual.update(|_, cx| {
        editor.update(cx, |editor, cx| editor.dismiss_contextual_overlays(cx));
    });
    redraw(visual);

    // 浮出选区工具栏，点「添加批注」弹出真正的批注输入框。
    let toolbar_add = visual
        .debug_bounds("toolbar-add-annotation")
        .expect("PDF 选中文字后应浮出包含添加批注的选区工具栏");
    visual.simulate_click(toolbar_add.center(), Modifiers::none());
    redraw(visual);
    assert!(editor.read_with(visual, |editor, _| editor.modal_is_open()));
    visual.simulate_input("第一条 PDF 批注");
    redraw(visual);
    let save = visual.debug_bounds("annotation-save").unwrap();
    visual.simulate_click(save.center(), Modifiers::none());
    redraw(visual);
    redraw(visual);

    let saved = read_annotations(&store).unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].note, "第一条 PDF 批注");
    assert!(matches!(saved[0].target, AnnotationTarget::Text { .. }));
    let annotation_id = saved[0].id;

    // 渲染出高亮与右侧便签气泡。
    let highlight_bounds = visual
        .debug_bounds("pdf-annotation-highlight")
        .expect("已保存的批注应绘制高亮");
    assert!(
        visual.debug_bounds("pdf-annotation-bubble").is_some(),
        "PDF 批注应在右侧显示便签气泡"
    );

    // 左键点击高亮：打开「编辑批注」输入框，而不是删除确认框！
    visual.simulate_click(highlight_bounds.center(), Modifiers::none());
    redraw(visual);
    let modal_title = editor.read_with(visual, |editor, _| {
        editor.modal_spec().expect("点击批注应打开编辑框").title.clone()
    });
    assert!(
        modal_title.contains("编辑") || modal_title.contains("Edit"),
        "点击批注应进入编辑，实际标题：{modal_title}"
    );
    visual.simulate_input("（已补充）");
    redraw(visual);
    let save = visual.debug_bounds("annotation-save").unwrap();
    visual.simulate_click(save.center(), Modifiers::none());
    redraw(visual);
    redraw(visual);

    let updated = read_annotations(&store).unwrap();
    assert_eq!(updated.len(), 1);
    assert_eq!(updated[0].note, "第一条 PDF 批注（已补充）");

    // 左键点击右侧便签气泡同样打开编辑框，取消后不丢失批注。
    let bubble_bounds = visual.debug_bounds("pdf-annotation-bubble").unwrap();
    visual.simulate_click(bubble_bounds.center(), Modifiers::none());
    redraw(visual);
    assert!(editor.read_with(visual, |editor, _| editor.modal_is_open()));
    visual.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.dismiss_modal(0, window, cx));
    });
    redraw(visual);
    assert_eq!(read_annotations(&store).unwrap().len(), 1);

    // 右键点击高亮打开批注菜单并删除，原 PDF 字节保持不变。
    let highlight_bounds = visual.debug_bounds("pdf-annotation-highlight").unwrap();
    visual.simulate_mouse_down(
        highlight_bounds.center(),
        MouseButton::Right,
        Modifiers::none(),
    );
    visual.simulate_mouse_up(
        highlight_bounds.center(),
        MouseButton::Right,
        Modifiers::none(),
    );
    redraw(visual);
    assert!(
        visual
            .debug_bounds("pdf-annotation-context-menu-panel")
            .is_some(),
        "右键点击 PDF 批注应打开批注菜单"
    );
    visual.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor.dismiss_contextual_overlays(cx);
            let preview_id = editor.pdf_preview.as_ref().unwrap().entity_id();
            editor.delete_pdf_annotation(preview_id, annotation_id, cx);
        });
    });
    redraw(visual);
    assert!(read_annotations(&store).unwrap().is_empty());
    assert_eq!(fs::read(path).unwrap(), original);
}

#[gpui::test]
fn pdf_scroll_top_and_overlays_render_without_panic(cx: &mut gpui::TestAppContext) {
    use crate::editor::tests::common::{init_editor_test_app, redraw};
    use gpui::{point, px, size};

    init_editor_test_app(cx);
    let directory = PdfTestDirectory::new();
    let _config = crate::config::override_test_config_root(directory.path().join("config"));
    let path = directory.path().join("reading.pdf");
    fs::write(&path, include_bytes!("../../../fixtures/pdf/reading.pdf")).unwrap();

    let (editor, visual) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    visual.simulate_resize(size(px(1100.0), px(500.0)));
    visual.update(|window, cx| {
        window.activate_window();
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file(path.clone(), window, cx);
        });
    });
    redraw(visual);
    redraw(visual);
    visual.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.with_pdf_view(window, cx, |preview, cx| {
                preview.set_zoom(2.0, cx);
                preview.scroll.set_offset(point(px(0.0), px(-600.0)));
                preview.toggle_search(cx);
                cx.notify();
            });
        });
    });
    redraw(visual);
    redraw(visual);
}

#[gpui::test]
fn pdf_highlight_only_saves_without_modal_or_empty_note_bubble(cx: &mut gpui::TestAppContext) {
    use crate::editor::tests::common::{init_editor_test_app, redraw};
    use gpui::{Modifiers, point, px, size};
    use gpui_kit::test::TestWindowExt as _;

    init_editor_test_app(cx);
    let directory = PdfTestDirectory::new();
    let _config = crate::config::override_test_config_root(directory.path().join("config"));
    let path = directory.path().join("reading.pdf");
    fs::write(&path, include_bytes!("../../../fixtures/pdf/reading.pdf")).unwrap();
    let store = annotation_path(&path).unwrap();

    let (editor, visual) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    visual.simulate_resize(size(px(1200.0), px(760.0)));
    visual.update(|window, cx| {
        window.activate_window();
        editor.update(cx, |editor, cx| {
            editor.open_workspace_file(path.clone(), window, cx);
        });
    });
    redraw(visual);
    redraw(visual);
    assert!(visual.debug_bounds("pdf-add-highlight").is_some());

    let text_bounds = {
        let preview = editor.read_with(visual, |editor, _| editor.pdf_preview.clone().unwrap());
        preview.read_with(visual, |preview, _| {
            let page_text = match preview.page_text.get(&0) {
                Some(super::TextSlot::Ready(pt)) => pt,
                _ => panic!("首页文本层应已提取"),
            };
            let located = page_text.locate("Velora draft evidence", 0);
            preview.page_rect_to_screen(0, located[0]).unwrap()
        })
    };
    visual.update(|window, cx| {
        window.drag(
            point(text_bounds.left() + px(4.0), text_bounds.center().y),
            point(text_bounds.right() - px(4.0), text_bounds.center().y),
            cx,
        );
    });
    redraw(visual);

    // 点击选区工具栏里的「高亮」：直接高亮，不弹批注输入框，也不在右侧生成空白便签。
    let toolbar_highlight = visual
        .debug_bounds("toolbar-highlight")
        .expect("PDF 选区工具栏应提供纯高亮按钮");
    visual.simulate_click(toolbar_highlight.center(), Modifiers::none());
    redraw(visual);
    redraw(visual);
    assert!(!editor.read_with(visual, |editor, _| editor.modal_is_open()));
    let saved = read_annotations(&store).unwrap();
    assert_eq!(saved.len(), 1);
    assert!(saved[0].note.is_empty());
    assert!(visual.debug_bounds("pdf-annotation-highlight").is_some());
    assert!(
        visual.debug_bounds("pdf-annotation-bubble").is_none(),
        "纯高亮不应在右侧显示空白便签气泡"
    );
}
