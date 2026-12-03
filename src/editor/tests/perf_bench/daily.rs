use super::*;
use gpui::point;

#[cfg(target_os = "macos")]
#[gpui::test]
#[ignore = "墙钟预算闸门：日常文档交互"]
async fn audit_daily_workspace_typing_session(outer: &mut TestAppContext) {
    let mut context = TestAppContext::build_with_text_system(
        outer.dispatcher.clone(),
        Some("daily-text-session"),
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
            let (editor, view) =
                cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
            redraw(view);
            let start = Instant::now();
            editor.update_in(view, |editor, window, cx| {
                editor.open_workspace_file(path.clone(), window, cx)
            });
            let routed = start.elapsed().as_nanos();
            view.update(|window, cx| window.draw(cx).clear(cx));
            let first_scene = start.elapsed().as_nanos();
            view.run_until_parked();
            let first = editor.read_with(view, |editor, cx| {
                assert!(editor.buffer.matches_text(&text));
                assert!(editor.workspace.search_query.is_empty());
                assert!(editor.prev_mounted_run.is_some());
                assert!(
                    editor
                        .document
                        .first_root()
                        .unwrap()
                        .read(cx)
                        .last_bounds
                        .is_some()
                );
                editor.document.first_root().unwrap().clone()
            });
            println!(
                "daily-open\t{size_kib}\t{}\t{paragraphs}\t{run}\t{routed}\t{first_scene}",
                text.len()
            );
            editor.update(view, |editor, _| editor.focus_block(first.entity_id()));
            first.update(view, |block, cx| block.move_to(0, cx));
            redraw(view);
            let mut inserted = String::new();
            for (key, value) in ["日", "常", "x", "a", "文", "b", "字", "c"]
                .into_iter()
                .cycle()
                .take(32)
                .enumerate()
            {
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
            let max_scroll =
                editor.read_with(view, |editor, _| editor.scroll_handle.max_offset().y);
            assert!(max_scroll > px(200.0));
            let mut last_top = 0usize;
            for frame in 1..=32 {
                editor.update(view, |editor, cx| {
                    editor
                        .scroll_handle
                        .set_offset(point(px(0.0), -max_scroll * (frame as f32 / 40.0)));
                    cx.notify();
                });
                let started = Instant::now();
                view.update(|window, cx| window.draw(cx).clear(cx));
                let elapsed = started.elapsed().as_nanos();
                last_top =
                    editor.read_with(view, |editor, _| editor.prev_mounted_run.unwrap().row_start);
                println!("daily-scroll\t{size_kib}\t{run}\t{frame}\t{elapsed}\t{last_top}");
            }
            assert!(last_top > 0, "滚动应换上新的正文行");
            editor.read_with(view, |editor, _| {
                assert!(editor.buffer.matches_text(&format!("{inserted}{text}")))
            });
            view.update(|window, _| window.remove_window());
            view.run_until_parked();
        }
        fs::remove_file(path).unwrap();
    }
    context.quit();
}

#[cfg(target_os = "macos")]
#[gpui::test]
#[ignore = "墙钟预算闸门：纯文本连续输入与绘制"]
async fn audit_daily_txt_typing_session(outer: &mut TestAppContext) {
    let mut context = TestAppContext::build_with_text_system(
        outer.dispatcher.clone(),
        Some("daily-txt-session"),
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
            let (editor, view) =
                cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
            redraw(view);
            let open_start = Instant::now();
            editor.update_in(view, |editor, window, cx| {
                editor.open_workspace_file(path.clone(), window, cx)
            });
            let routed = open_start.elapsed().as_nanos();
            view.update(|window, cx| window.draw(cx).clear(cx));
            let first_scene = open_start.elapsed().as_nanos();
            assert!(editor.read_with(view, |editor, cx| editor.document.first_root().unwrap().read(cx).last_bounds.is_some()));
            view.run_until_parked();
            println!("txt-open\t{size_kib}\t{run}\t{routed}\t{first_scene}\t{}", open_start.elapsed().as_nanos());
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
            for (key, value) in ["日", "常", "x", "a", "文", "b", "字", "c"]
                .into_iter()
                .cycle()
                .take(32)
                .enumerate()
            {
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
            editor.read_with(view, |editor, _| {
                assert!(editor.buffer.matches_text(&format!("{inserted}{text}")))
            });
            view.update(|window, _| window.remove_window());
            view.run_until_parked();
        }
        fs::remove_file(path).expect("清理隔离纯文本");
    }
    context.quit();
}

#[cfg(target_os = "macos")]
#[gpui::test]
#[ignore = "墙钟预算闸门：只记录日常正文稳定帧和滚动帧的耗时与工作量"]
async fn daily_render_focus_lookup_benchmark(cx: &mut TestAppContext) {
    use crate::editor::tree::FOCUS_BLOCK_VISITS;

    let mut text_context = TestAppContext::build_with_text_system(
        cx.dispatcher.clone(),
        Some("daily_render_focus_lookup_benchmark"),
        Arc::new(gpui_apple::AppleTextSystem::new()),
    );
    let cx = &mut text_context;
    init_editor_test_app(cx);
    for paragraphs in [2_048usize, 16_384] {
        for round in 0..3 {
            let source = (0..paragraphs)
                .map(|index| format!("第 {index} 段普通正文，键盘编辑和滚动应保持相同内容。 An ordinary paragraph.\n\n"))
                .collect::<String>();
            let bytes = source.len();
            let original = source.clone();
            let (editor, cx) = cx.add_window_view(move |_, cx| {
                Editor::from_markdown_with_chunk_budget(cx, source, None, usize::MAX)
            });
            redraw(cx);
            let caret_id = cx.update(|window, cx| {
                editor.update(cx, |editor, cx| {
                    window.activate_window();
                    let id = editor
                        .document
                        .root_blocks()
                        .iter()
                        .rev()
                        .find(|block| !block.read(cx).display_text().is_empty())
                        .expect("预置正文应有末段")
                        .entity_id();
                    editor.focus_block(id);
                    id
                })
            });
            redraw(cx);
            editor.update(cx, |editor, cx| {
                let quarter = editor.scroll_handle.max_offset().y / 4.0;
                editor.set_vertical_scroll_offset(-quarter, cx);
            });
            for _ in 0..8 {
                redraw(cx);
            }
            let before_selection = editor.read_with(cx, |editor, cx| {
                editor.capture_source_selection_snapshot(cx).range
            });
            let before_scroll = editor.read_with(cx, |editor, _| editor.scroll_handle.offset().y);
            cx.update(|window, cx| {
                assert_eq!(
                    editor.read(cx).document.focused_block_entity_id(window, cx),
                    Some(caret_id),
                );
            });

            for (scenario, scroll) in [("steady", false), ("scroll", true)] {
                let mut durations = Vec::with_capacity(48);
                let mut block_visits = 0;
                for _ in 0..48 {
                    cx.update(|window, cx| {
                        if scroll {
                            editor
                                .update(cx, |editor, cx| editor.scroll_viewport_by(px(-24.0), cx));
                        }
                        let visits_before = FOCUS_BLOCK_VISITS.get();
                        let started = Instant::now();
                        window.draw(cx).clear(cx);
                        durations.push(started.elapsed().as_nanos());
                        let visits_after = FOCUS_BLOCK_VISITS.get();
                        block_visits += visits_after - visits_before;
                    });
                }
                assert_eq!(block_visits, 0);
                println!("render_samples,{paragraphs},{round},{scenario},{durations:?}");
                durations.sort_unstable();
                let mean = durations.iter().sum::<u128>() as f64 / durations.len() as f64;
                let percentile = |p: usize| durations[(durations.len() * p).div_ceil(100) - 1];
                editor.read_with(cx, |editor, cx| {
                    assert!(editor.buffer.matches_text(&original));
                    assert_eq!(editor.capture_source_selection_snapshot(cx).range, before_selection);
                    let mounted = editor.prev_mounted_run.expect("正文应存在挂载行");
                    assert!(mounted.row_start > 0 && mounted.row_end - mounted.row_start < 300);
                    println!(
                        "daily-render,{},bytes={},round={},scenario={},frames={},focus_visits={},mean_ns={:.0},p50_ns={},p95_ns={},p99_ns={},offset={},mounted={}..{},caret={}..{}",
                        paragraphs, bytes, round + 1, scenario, durations.len(), block_visits, mean,
                        percentile(50), percentile(95), percentile(99),
                        f32::from(editor.scroll_handle.offset().y), mounted.row_start, mounted.row_end,
                        before_selection.start, before_selection.end,
                    );
                });
            }
            editor.read_with(cx, |editor, _| {
                assert!(editor.scroll_handle.offset().y < before_scroll - px(100.0));
            });
            cx.update(|window, _| window.remove_window());
        }
    }
    cx.quit();
}

fn make_daily_edit_fixture(paragraphs: usize, has_footnote: bool) -> (String, [String; 3]) {
    let targets = ["首部目标标记", "中部目标标记", "末部目标标记"].map(str::to_string);
    let positions = [0, paragraphs / 2, paragraphs - 1];
    let mut source = String::new();
    for index in 0..paragraphs {
        if let Some(position) = positions.iter().position(|number| *number == index) {
            source.push_str(&targets[position]);
            source.push_str("：项目进展和 English 笔记接着写。");
            if has_footnote {
                source.push_str("[^audit]");
            }
        } else {
            if index % 16 == 1 {
                source.push_str("## 一则笔记\n\n");
            }
            source.push_str("讨论过程和 English 摘要。任务记录还有若干内容。");
            if index % 19 == 2 {
                source.push_str(" 这一项有 **重点** 和术语。");
            }
        }
        source.push_str("\n\n");
    }
    if has_footnote {
        source.push_str("[^audit]: 参考来源，末尾说明。\n");
    }
    (source, targets)
}

#[gpui::test]
#[ignore = "墙钟预算闸门：单线程重复测量段首脚注重用"]
async fn audit_daily_footnote_registry_ab(_test_cx: &mut TestAppContext) {
    #[cfg(target_os = "macos")]
    let mut real_text_context = TestAppContext::build_with_text_system(
        gpui::TestDispatcher::new(0),
        Some("audit_daily_footnote_registry_ab"),
        Arc::new(gpui_apple::AppleTextSystem::new()),
    );
    #[cfg(target_os = "macos")]
    let cx = &mut real_text_context;
    #[cfg(not(target_os = "macos"))]
    let cx = _test_cx;
    init_editor_test_app(cx);
    cx.update(|cx| {
        crate::config::EditorSettings::init(cx, true);
        crate::config::EditorSettings::set_autosave_in_memory(false, cx);
    });

    let paragraphs = 8192;
    let (source, targets) = make_daily_edit_fixture(paragraphs, true);
    let (editor, view) = cx.add_window_view(|_, cx| {
        Editor::from_markdown_with_chunk_budget(cx, source.clone(), None, usize::MAX)
    });
    redraw(view);
    let roots = editor.read_with(view, |editor, _| {
        assert!(editor.workspace.search_query.is_empty());
        assert!(editor.document.pending_tail().is_none());
        editor.document.root_count()
    });
    println!(
        "footnote_ab\tparagraphs\tbytes\troots\tposition\tmode\ttrial\tinput_ns\tinput_draw_ns\tregistry_rebuilds"
    );
    for (position, tag) in targets.iter().enumerate() {
        let target = editor.read_with(view, |editor, cx| {
            editor
                .document
                .root_blocks()
                .iter()
                .find(|block| block.read(cx).display_text().starts_with(tag))
                .expect("探针脚注段落")
                .clone()
        });
        let insert_at = source.find(tag).expect("脚注段落有原始字节");
        editor.update(view, |editor, _| editor.focus_block(target.entity_id()));
        target.update(view, |block, cx| block.move_to(0, cx));
        redraw(view);
        redraw(view);
        view.update(|window, cx| {
            let block = target.read(cx);
            assert!(block.last_bounds.is_some());
            assert!(block.focus_handle.is_focused(window));
        });
        let expected_display = target.read_with(view, |block, _| block.display_text().to_string());
        assert!(expected_display.ends_with('¹'));
        let mut expected_source = source.clone();
        expected_source.insert(insert_at, 'x');
        for trial in 0..14 {
            {
                let before =
                    editor.read_with(view, |editor, _| editor.reference_registry_rebuilds.get());
                let started = Instant::now();
                view.simulate_input("x");
                let input = started.elapsed().as_nanos();
                view.update(|window, cx| window.draw(cx).clear(cx));
                let input_draw = started.elapsed().as_nanos();
                let rebuilds = editor.read_with(view, |editor, cx| {
                    assert_eq!(editor.buffer.text(), expected_source);
                    assert_eq!(editor.footnote_registry.ordinal("audit"), Some(1));
                    let block = target.read(cx);
                    assert_eq!(block.display_text(), format!("x{expected_display}"));
                    assert_eq!(block.cursor_offset(), 1);
                    editor.reference_registry_rebuilds.get() - before
                });
                assert_eq!(rebuilds, 0);
                if trial != 0 {
                    let mode = "local";
                    println!(
                        "footnote_ab\t{paragraphs}\t{}\t{roots}\t{position}\t{mode}\t{trial}\t{input}\t{input_draw}\t{rebuilds}",
                        source.len()
                    );
                }

                view.dispatch_action(DeleteBack);
                redraw(view);
                editor.read_with(view, |editor, cx| {
                    assert_eq!(editor.buffer.text(), source);
                    assert_eq!(target.read(cx).display_text(), expected_display);
                });
            }
        }
    }
}

fn create_test_window<'a>(
    cx: &'a mut TestAppContext,
    workspace: &std::path::Path,
    original: &std::path::Path,
) -> (gpui::Entity<Editor>, &'a mut VisualTestContext) {
    let (editor, view) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
    editor.update_in(view, |editor, window, cx| {
        editor.set_workspace_root(workspace.to_path_buf(), cx);
        editor.open_workspace_file(original.to_path_buf(), window, cx);
    });
    redraw(view);
    (editor, view)
}

fn open_new_tab(
    editor: &gpui::Entity<Editor>,
    view: &mut VisualTestContext,
    path: &std::path::Path,
) -> (usize, bool) {
    editor.update_in(view, |editor, window, cx| {
        editor.open_workspace_file(path.to_path_buf(), window, cx);
        assert_eq!(editor.file_path.as_deref(), Some(path));
        (
            editor.document.root_count(),
            editor.document.pending_tail().is_some(),
        )
    })
}

fn verify_after_drain(
    editor: &gpui::Entity<Editor>,
    view: &mut VisualTestContext,
    expected: &str,
    paragraphs: usize,
) -> usize {
    let (count, offset, tail) = editor.read_with(view, |editor, cx| {
        assert!(editor.document.pending_tail().is_none());
        assert!(editor.buffer.matches_text(expected));
        assert!(editor.document.root_count() >= paragraphs);
        let mut previous_end = 0;
        for root in editor.document.root_blocks() {
            let span = editor
                .document
                .source_span_of(root.entity_id())
                .expect("根块缺精确源区间");
            assert!(span.start >= previous_end, "源区间失序：{span:?}");
            previous_end = span.end;
            assert_eq!(editor.buffer.slice(span), root.read(cx).display_text());
        }
        let offset = expected.rfind("We wrote").expect("目标位于尾段");
        let tail = editor
            .block_id_at_source_offset(offset, cx)
            .expect("尾段应有源码锚点");
        let last_span = editor.document.source_span_of(tail).unwrap();
        assert!(last_span.contains(&offset) && last_span.end > expected.len() - 5);
        (editor.document.root_count(), offset, tail)
    });
    editor.update(view, |editor, cx| {
        editor.jump_to_document_search_range(offset..offset + 2, cx);
        assert_eq!(editor.active_entity_id, Some(tail));
        assert_eq!(
            editor.capture_source_selection_snapshot(cx).range,
            offset..offset + 2
        );
    });
    count
}

#[cfg(target_os = "macos")]
#[gpui::test]
#[ignore = "墙钟预算闸门：工作区打开分批对照"]
async fn audit_daily_new_workspace_open_ab(outer: &mut TestAppContext) {
    let mut context = TestAppContext::build_with_text_system(
        outer.dispatcher.clone(),
        Some("daily-workspace-open-ab"),
        Arc::new(gpui_apple::AppleTextSystem::new()),
    );
    let cx = &mut context;
    init_editor_test_app(cx);
    let audit_root =
        std::env::temp_dir().join(format!("daily-workspace-open-{}", uuid::Uuid::new_v4()));
    let workspace = audit_root.join("workspace");
    fs::create_dir_all(&workspace).unwrap();
    let workspace = crate::file_url::canonical_path(workspace);
    let _config = crate::config::override_test_config_root(audit_root.join("config"));
    let original = workspace.join("original.md");
    fs::write(&original, "已打开工作区里的原标签。\n").unwrap();

    for size_kib in [100, 1024] {
        let mut text = String::new();
        let mut paragraphs = 0usize;
        while text.len() < size_kib * 1024 {
            text.push_str(&format!("第 {paragraphs} 段记录。今天一起核对文字和标点。 We wrote a few words in this paragraph.\n\n"));
            paragraphs += 1;
        }
        let path = workspace.join(format!("{size_kib}.md"));
        fs::write(&path, text.as_bytes()).unwrap();
        for run in 0..7 {
            {
                let (editor, view) = create_test_window(cx, &workspace, &original);
                crate::editor::render::PLANNED_VISIBLE_BLOCKS.set(0);
                let start = Instant::now();
                let (initial_roots, has_pending) = open_new_tab(&editor, view, &path);
                let routed = start.elapsed().as_nanos();
                view.update(|window, cx| window.draw(cx).clear(cx));
                let first_scene = start.elapsed().as_nanos();
                let valid_first_scene = editor.read_with(view, |editor, cx| {
                    editor.prev_mounted_run.is_some()
                        && editor
                            .document
                            .first_root()
                            .unwrap()
                            .read(cx)
                            .last_bounds
                            .is_some()
                });
                view.run_until_parked();
                let through_drain = start.elapsed().as_nanos();
                editor.read_with(view, |editor, _| {
                    println!("open-row-plan\t{size_kib}\t{run}\t{}\t{}\t{}",
                        editor.row_plan_rebuilds.get(), editor.row_plan_nanos.get(),
                        crate::editor::render::PLANNED_VISIBLE_BLOCKS.get());
                });
                assert!(valid_first_scene, "正文首帧应排版至少首段");
                assert!(has_pending);
                let count = verify_after_drain(&editor, view, &text, paragraphs);
                assert_eq!(initial_roots, 128);
                println!(
                    "workspace-open-ab\t{size_kib}\t{}\t{run}\ttrue\t{initial_roots}\t{count}\t{routed}\t{first_scene}\t{through_drain}",
                    text.len()
                );
                view.update(|window, _| window.remove_window());
                view.run_until_parked();
            }
        }

        for trial in 0..7 {
            let (editor, view) = create_test_window(cx, &workspace, &original);
            let (_, has_pending) = open_new_tab(&editor, view, &path);
            view.update(|window, cx| window.draw(cx).clear(cx));
            assert!(has_pending);
            editor.update(view, |editor, cx| {
                let first = editor.document.first_root().unwrap().clone();
                first.update(cx, |block, cx| block.move_to(0, cx));
                editor.focus_block(first.entity_id());
            });
            view.update(|window, cx| window.draw(cx).clear(cx));
            view.update(|window, cx| {
                let editor = editor.read(cx);
                assert!(editor.document.pending_tail().is_some());
                assert!(editor.document.first_root().unwrap().read(cx).focus_handle.is_focused(window));
            });
            let key_start = Instant::now();
            view.update(|window, cx| {
                assert!(window.dispatch_keystroke(gpui::Keystroke::parse("先").unwrap(), cx));
            });
            view.update(|window, cx| window.draw(cx).clear(cx));
            println!(
                "first-key\t{size_kib}\t{trial}\t{}",
                key_start.elapsed().as_nanos()
            );
            view.run_until_parked();
            let expected = format!("先{text}");
            verify_after_drain(&editor, view, &expected, paragraphs);
            println!("workspace-open-ab-edit\t{size_kib}\ttrue\tOK");
            view.update(|window, _| window.remove_window());
            view.run_until_parked();
        }
        for trial in 0..7 {
            let (editor, view) = create_test_window(cx, &workspace, &original);
            open_new_tab(&editor, view, &path);
            view.update(|window, cx| window.draw(cx).clear(cx));
            let handle = view.update(|window, _| window.window_handle());
            let timings = std::rc::Rc::new(std::cell::Cell::new(None));
            let result = timings.clone();
            editor.update(view, |editor, cx| {
                let first = editor.document.first_root().unwrap().clone();
                first.update(cx, |block, cx| block.move_to(0, cx));
                editor.focus_block(first.entity_id());
                editor.materialization_step_hook = Some(Box::new(move |_, cx| {
                    let queued = Instant::now();
                    cx.spawn(async move |this, cx| {
                        handle.update(cx, |_, window, cx| {
                            let roots = this.upgrade().unwrap().read(cx).document.root_count();
                            let wait = queued.elapsed().as_nanos();
                            assert!(window.dispatch_keystroke(gpui::Keystroke::parse("先").unwrap(), cx));
                            window.draw(cx).clear(cx);
                            result.set(Some((roots, wait, queued.elapsed().as_nanos())));
                        }).unwrap();
                    }).detach();
                }));
            });
            view.update(|window, cx| window.draw(cx).clear(cx));
            view.run_until_parked();
            let (dispatch_roots, queue_ns, scene_ns) = timings.get().expect("排队的首键到达真实窗口");
            let expected = format!("先{text}");
            let total = verify_after_drain(&editor, view, &expected, paragraphs);
            if size_kib == 1024 { assert!(dispatch_roots < total, "排队首键应在全文就绪前派发"); }
            println!("queued-key\t{size_kib}\t{trial}\t{dispatch_roots}\t{total}\t{queue_ns}\t{scene_ns}");
            for location in ["末段", "首段"] {
                if location == "首段" {
                    editor.update(view, |editor, cx| {
                        editor.jump_to_document_search_range(0.."先".len(), cx);
                        editor.set_vertical_scroll_offset(px(0.0), cx);
                    });
                    redraw(view);
                }
                let selection = editor.read_with(view, |editor, cx| editor.capture_source_selection_snapshot(cx));
                editor.update_in(view, |editor, window, cx| editor.open_workspace_file(original.clone(), window, cx));
                view.update(|window, cx| window.draw(cx).clear(cx));
                let start = Instant::now();
                let (initial, pending) = open_new_tab(&editor, view, &path);
                view.update(|window, cx| window.draw(cx).clear(cx));
                let scene = start.elapsed().as_nanos();
                assert_eq!(editor.read_with(view, |editor, cx| editor.capture_source_selection_snapshot(cx)), selection);
                view.run_until_parked();
                let drain = start.elapsed().as_nanos();
                verify_after_drain(&editor, view, &expected, paragraphs);
                println!("cached-open\t{size_kib}\t{trial}\t{location}\t{initial}\t{pending}\t{scene}\t{drain}");
            }
            view.update(|window, _| window.remove_window());
            view.run_until_parked();
        }
        fs::remove_file(path).unwrap();
    }
    context.quit();
    fs::remove_dir_all(audit_root).unwrap();
}

#[gpui::test]
#[ignore = "墙钟预算闸门：文本首中末段的输入、退格与换行"]
fn daily_edit_positions(outer: &mut TestAppContext) {
    let mut context = TestAppContext::build_with_text_system(
        outer.dispatcher.clone(),
        Some("文本编辑位置"),
        Arc::new(gpui_apple::AppleTextSystem::new()),
    );
    init_editor_test_app(&mut context);
    let mut text = String::new();
    for index in 0.. {
        text.push_str(&format!("第 {index} 段记录。今天一起核对文字和标点。 We wrote a few words in this paragraph.\n\n"));
        if text.len() >= 1024 * 1024 {
            break;
        }
    }
    for extension in ["md", "txt"] {
        let path = temp_markdown_path("daily-positions").with_extension(extension);
        fs::write(&path, &text).unwrap();
        for position in ["首", "中", "末"] {
            for action in ["输入", "退格", "换行"] {
                for trial in 0..7 {
                    let (editor, view) = context
                        .add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
                    editor.update_in(view, |editor, window, cx| {
                        editor.open_workspace_file(path.clone(), window, cx)
                    });
                    view.run_until_parked();
                    let target = editor.read_with(view, |editor, cx| {
                        let candidates: Vec<_> = editor
                            .document
                            .root_blocks()
                            .iter()
                            .filter(|block| block.read(cx).display_text().starts_with("第 "))
                            .collect();
                        match position {
                            "首" => candidates.first(),
                            "中" => candidates.get(candidates.len() / 2),
                            _ => candidates.last(),
                        }
                        .copied()
                        .unwrap()
                        .clone()
                    });
                    editor.update(view, |editor, _| editor.focus_block(target.entity_id()));
                    let offset = target.read_with(view, |block, _| {
                        if extension == "txt" && position != "首" {
                            let text = block.display_text();
                            let lines: Vec<_> =
                                text.match_indices("第 ").map(|(start, _)| start).collect();
                            let start = if position == "中" {
                                lines[lines.len() / 2]
                            } else {
                                *lines.last().unwrap()
                            };
                            start + "第 ".len()
                        } else {
                            "第 ".len()
                        }
                    });
                    target.update(view, |block, cx| block.move_to(offset, cx));
                    redraw(view);
                    view.update(|window, cx| {
                        assert!(target.read(cx).focus_handle.is_focused(window))
                    });
                    let start = Instant::now();
                    match action {
                        "输入" => view.simulate_input("文"),
                        "退格" => view.simulate_keystrokes("backspace"),
                        _ => view.simulate_keystrokes("enter"),
                    }
                    let dispatch = start.elapsed().as_nanos();
                    view.update(|window, cx| window.draw(cx).clear(cx));
                    let draw = start.elapsed().as_nanos();
                    let actual = editor.read_with(view, |editor, _| editor.buffer.text());
                    assert_ne!(actual, text, "{extension} {position} {action} 必须实际写入");
                    match action {
                        "输入" => assert_eq!(actual.len(), text.len() + "文".len()),
                        "退格" => assert_eq!(actual.len(), text.len() - 1),
                        _ => assert!(actual.lines().count() > text.lines().count()),
                    }
                    println!(
                        "position\t{extension}\t{position}\t{action}\t{trial}\t{dispatch}\t{draw}"
                    );
                    view.update(|window, _| window.remove_window());
                    view.run_until_parked();
                }
            }
        }
        fs::remove_file(path).unwrap();
    }
    context.quit();
}

#[gpui::test]
#[ignore = "墙钟预算闸门：原生文本系统下的巨型表格和长软折行 CPU 场景"]
async fn daily_large_block_redraw(outer: &mut TestAppContext) {
    let mut context = TestAppContext::build_with_text_system(
        outer.dispatcher.clone(),
        Some("daily-large-block"),
        Arc::new(gpui_apple::AppleTextSystem::new()),
    );
    init_editor_test_app(&mut context);
    for rows in [100, 1000, 4000, 0] {
        let source = if rows == 0 {
            "中文 glyph 👩‍💻 ".repeat(2048)
        } else {
            format!(
                "{}{}{}",
                "| H ".repeat(8) + "|\n",
                "| --- ".repeat(8) + "|\n",
                ("| 字 ".repeat(8) + "|\n").repeat(rows)
            )
        };
        let bytes = source.len();
        let started = Instant::now();
        let (editor, view) = context.add_window_view(|_, cx| {
            Editor::from_markdown_with_chunk_budget(cx, source, None, usize::MAX)
        });
        let block = editor.read_with(view, |editor, _| {
            editor.document.first_root().unwrap().clone()
        });
        if rows == 0 {
            editor.update(view, |editor, _| editor.focus_block(block.entity_id()));
        }
        view.update(|window, cx| window.draw(cx).clear(cx));
        println!(
            "large-block-open {rows} {bytes} {}",
            started.elapsed().as_nanos()
        );
        for _ in 0..3 {
            redraw(view);
        }
        for trial in 0..11 {
            let started = Instant::now();
            view.update(|window, cx| {
                block.update(cx, |_, cx| cx.notify());
                window.draw(cx).clear(cx);
            });
            let elapsed = started.elapsed();
            println!("large-block-frame {rows} {trial} {}", elapsed.as_nanos());
            view.run_until_parked();
        }
        drop(block);
        drop(editor);
        view.update(|window, _| window.remove_window());
        view.run_until_parked();
    }
}
