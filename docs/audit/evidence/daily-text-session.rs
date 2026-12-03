use super::common::*;
use gpui::point;

#[cfg(target_os = "macos")]
#[gpui::test]
#[ignore = "日常文档交互的墙钟测量"]
async fn audit_daily_workspace_typing_session(outer: &mut TestAppContext) {
    let mut context = TestAppContext::build_with_text_system(
        outer.dispatcher.clone(), Some("daily-text-session"),
        Arc::new(gpui_apple::AppleTextSystem::new()),
    );
    let cx = &mut context;
    init_editor_test_app(cx);
    for size_kib in [10, 100, 1024] {
        let mut text = String::new();
        let mut paragraphs = 0usize;
        while text.len() < size_kib * 1024 {
            text.push_str(&format!("第 {paragraphs} 段记录。今天一起核对文字和标点。 We wrote a few words in this paragraph.\n\n"));
            paragraphs += 1;
        }
        let path = temp_markdown_path("daily-typing");
        fs::write(&path, text.as_bytes()).expect("写临时正文");
        for run in 0..5 {
            let (editor, view) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
            redraw(view);
            let start = Instant::now();
            editor.update_in(view, |editor, window, cx| editor.open_workspace_file(path.clone(), window, cx));
            let routed = start.elapsed().as_nanos();
            view.update(|window, cx| window.draw(cx).clear(cx));
            let first_scene = start.elapsed().as_nanos();
            view.run_until_parked();
            let first = editor.read_with(view, |editor, cx| {
                assert!(editor.buffer.matches_text(&text));
                assert!(editor.workspace.search_query.is_empty());
                assert!(editor.prev_mounted_run.is_some());
                assert!(editor.document.first_root().unwrap().read(cx).last_bounds.is_some());
                editor.document.first_root().unwrap().clone()
            });
            println!("daily-open\t{size_kib}\t{}\t{paragraphs}\t{run}\t{routed}\t{first_scene}", text.len());
            editor.update(view, |editor, _| editor.focus_block(first.entity_id()));
            first.update(view, |block, cx| block.move_to(0, cx));
            redraw(view);
            let mut inserted = String::new();
            for (key, value) in ["日", "常", "x", "a", "文", "b", "字", "c"].into_iter().cycle().take(32).enumerate() {
                let started = Instant::now();
                view.simulate_input(value);
                let dispatch = started.elapsed().as_nanos();
                view.update(|window, cx| window.draw(cx).clear(cx));
                let through_draw = started.elapsed().as_nanos();
                inserted.push_str(value);
                editor.read_with(view, |editor, cx| {
                    assert_eq!(editor.buffer.slice(0..inserted.len()), inserted);
                    assert_eq!(editor.buffer.byte_len(), text.len() + inserted.len());
                    assert_eq!(editor.active_entity_id, Some(first.entity_id()));
                    assert!(first.read(cx).last_bounds.is_some());
                });
                println!("daily-input\t{size_kib}\t{run}\t{key}\t{dispatch}\t{through_draw}");
            }
            let max_scroll = editor.read_with(view, |editor, _| editor.scroll_handle.max_offset().y);
            assert!(max_scroll > px(200.0));
            let mut last_top = 0usize;
            for frame in 1..=32 {
                editor.update(view, |editor, cx| {
                    editor.scroll_handle.set_offset(point(px(0.0), -max_scroll * (frame as f32 / 40.0)));
                    cx.notify();
                });
                let started = Instant::now();
                view.update(|window, cx| window.draw(cx).clear(cx));
                let elapsed = started.elapsed().as_nanos();
                last_top = editor.read_with(view, |editor, _| editor.prev_mounted_run.unwrap().row_start);
                println!("daily-scroll\t{size_kib}\t{run}\t{frame}\t{elapsed}\t{last_top}");
            }
            assert!(last_top > 0, "滚动应换上新的正文行");
            editor.read_with(view, |editor, _| assert!(editor.buffer.matches_text(&format!("{inserted}{text}"))));
            view.update(|window, _| window.remove_window());
            view.run_until_parked();
        }
        fs::remove_file(path).unwrap();
    }
    context.quit();
}

#[cfg(target_os = "macos")]
#[gpui::test]
#[ignore = "纯文本连续输入与绘制的墙钟测量"]
async fn audit_daily_txt_typing_session(outer: &mut TestAppContext) {
    let mut context = TestAppContext::build_with_text_system(
        outer.dispatcher.clone(), Some("daily-txt-session"),
        Arc::new(gpui_apple::AppleTextSystem::new()),
    );
    let cx = &mut context;
    init_editor_test_app(cx);
    for size_kib in [10usize, 100, 1024] {
        let mut text = String::new();
        let mut paragraphs = 0usize;
        while text.len() < size_kib * 1024 {
            text.push_str(&format!("第 {paragraphs} 段记录。今天一起核对文字和标点。 We wrote a few words in this paragraph.\n\n"));
            paragraphs += 1;
        }
        let path = temp_markdown_path("daily-txt").with_extension("txt");
        fs::write(&path, &text).expect("写入隔离纯文本");
        for run in 0..5 {
            let (editor, view) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
            redraw(view);
            editor.update_in(view, |editor, window, cx| editor.open_workspace_file(path.clone(), window, cx));
            view.run_until_parked();
            let first = editor.read_with(view, |editor, _| {
                assert!(matches!(editor.view_mode, ViewMode::Source));
                assert!(editor.workspace.search_query.is_empty());
                assert!(editor.buffer.matches_text(&text));
                editor.document.first_root().unwrap().clone()
            });
            editor.update(view, |editor, _| editor.focus_block(first.entity_id()));
            first.update(view, |block, cx| block.move_to(0, cx));
            redraw(view);
            let mut inserted = String::new();
            for (key, value) in ["日", "常", "x", "a", "文", "b", "字", "c"].into_iter().cycle().take(32).enumerate() {
                let start = Instant::now();
                view.simulate_input(value);
                let input_ns = start.elapsed().as_nanos();
                view.update(|window, cx| window.draw(cx).clear(cx));
                let input_draw_ns = start.elapsed().as_nanos();
                inserted.push_str(value);
                view.update(|window, cx| {
                    let editor = editor.read(cx);
                    assert_eq!(editor.buffer.slice(0..inserted.len()), inserted);
                    assert_eq!(editor.buffer.byte_len(), text.len() + inserted.len());
                    assert!(first.read(cx).focus_handle.is_focused(window));
                    assert!(first.read(cx).last_bounds.is_some());
                });
                println!("daily-txt-input\t{size_kib}\t{run}\t{key}\t{input_ns}\t{input_draw_ns}");
            }
            editor.read_with(view, |editor, _| assert!(editor.buffer.matches_text(&format!("{inserted}{text}"))));
            view.update(|window, _| window.remove_window());
            view.run_until_parked();
        }
        fs::remove_file(path).expect("清理隔离纯文本");
    }
    context.quit();
}
