use super::common::*;
use crate::editor::FocusIsland;

#[gpui::test]
async fn audit_projection_find_during_rendered_import_reaches_the_tail(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let marker = "末尾匹配 needle 76dc";
    let mut source = (0..2_100)
        .map(|index| format!("paragraph {index}\n\n"))
        .collect::<String>();
    let marker_start = source.len();
    source.push_str(marker);
    let expected = marker_start..source.len();
    let editor = cx.add_window(|_window, cx| Editor::from_markdown(cx, source, None));
    editor.update(cx, |editor, window, cx| {
        assert!(editor.document.pending_tail().is_some(), "查找开始时末段应仍待续建");
        editor.on_find_in_document(&crate::components::FindInDocument, window, cx);
        assert!(editor.document.pending_tail().is_none(), "查找已强制物化尾部");
        editor.workspace.search_query = marker.to_owned();
        editor.schedule_workspace_search(cx);
        assert_eq!(editor.document_match_at(0), Some(expected.clone()), "搜索引擎须命中正确字节");
        editor.on_find_next_match(&crate::components::FindNextMatch, window, cx);

        let active_text = editor.active_entity_id.and_then(|id| {
            editor.document.block_entity_by_id(id).map(|block| block.read(cx).display_text().to_owned())
        });
        let selection = editor.capture_source_selection_snapshot(cx).range;
        assert_eq!(
            (active_text.as_deref(), selection),
            (Some(marker), expected),
            "第一次查找应定位并选中刚被强制物化的末段",
        );
    }).unwrap();
}

#[gpui::test]
async fn core_repair_cold_blank_rows_fill_the_viewport_without_cursor_repaints(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let source = format!("{}sentinel", "\n".repeat(80));
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, source, None));
    editor.update(cx, |editor, cx| {
        editor.open_document_find(cx);
        editor.pending_scroll_active_block_into_view = false;
        editor.pending_scroll_recheck_after_layout = false;
        editor.scroll_recheck_task = None;
    });
    for _ in 0..4 { redraw(cx); }
    cx.update(|_, cx| {
        let mut theme = cx.global::<ThemeManager>().current().clone();
        theme.dimensions.block_gap = 6.0;
        theme.dimensions.block_padding_y = 0.0;
        cx.global_mut::<ThemeManager>().set_theme(theme);
    });
    let requested = std::rc::Rc::new(std::cell::Cell::new(false));
    let _subscription = cx.update(|_, cx| cx.observe(&editor, {
        let requested = requested.clone();
        move |_, _| requested.set(true)
    }));
    editor.update(cx, |editor, cx| {
        editor.cold_fill_frames = 0;
        editor.scroll_recheck_task = None;
        cx.notify();
    });
    redraw(cx);
    requested.set(false);
    for _ in 0..8 {
        cx.executor().advance_clock(Duration::from_millis(16));
        cx.run_until_parked();
        let notify = requested.replace(false);
        if notify { redraw(cx); }
    }
    editor.read_with(cx, |editor, cx| {
        let sentinel = editor.document.visible_blocks().last().unwrap().entity.clone();
        assert!(editor.entity_is_mounted(sentinel.entity_id()), "实际可放进视口的后文不能被冷启动 spacer 遮住");
        let bounds = sentinel.read(cx).last_bounds.unwrap();
        let viewport = editor.scroll_handle.bounds();
        assert!(bounds.top() < viewport.bottom() && bounds.bottom() > viewport.top(), "后文应进入视口");
    });
}

#[gpui::test]
async fn core_repair_stable_frames_do_not_rescan_all_row_heights(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let source = (0..1000).map(|index| format!("paragraph {index}\n\n")).collect::<String>();
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, source, None));
    for _ in 0..5 { redraw(cx); }
    let before = crate::editor::render::stride_probe::rows();
    for _ in 0..5 { redraw(cx); }
    let visited = crate::editor::render::stride_probe::rows() - before;
    assert_eq!(visited, 0, "排版和滚动未变的帧不应重扫全文行高与滚动权重");
    assert!(editor.read_with(cx, |editor, _| editor.prev_mounted_run.is_some()));
}

#[gpui::test]
#[ignore = "慢用例（>1s）：本地默认跳过，CI 跑"]
async fn scrolling_a_ten_mib_document_limits_row_height_index_work(cx: &mut TestAppContext) {
    use crate::editor::render::stride_probe;

    init_editor_test_app(cx);
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/perf/ten-mib.md");
    let source = fs::read_to_string(fixture).expect("先生成 10 MiB 性能夹具");
    let (editor, view) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, source, None));
    editor.update(view, |editor, cx| {
        editor.workspace.is_open = false;
        editor.flush_pending_materialization(cx);
    });
    for _ in 0..6 { redraw(view); }

    let mut peak_updates = 0;
    let mut measured_steps = 0;
    let mut durations = Vec::new();
    for _ in 0..24 {
        let before = stride_probe::rows();
        let started = Instant::now();
        editor.update(view, |editor, cx| editor.scroll_viewport_by(px(-320.0), cx));
        redraw(view);
        redraw(view);
        durations.push(started.elapsed());
        let updates = stride_probe::rows() - before;
        peak_updates = peak_updates.max(updates);
        measured_steps += usize::from(updates > 0);
    }
    durations.sort_unstable();
    let rows = editor.read_with(view, |editor, _| {
        assert!(editor.scroll_handle.offset().y < px(-1000.0));
        editor.rendered_row_plan.as_ref().expect("存在正文行计划").rows.len()
    });
    assert!(rows > 100_000 && measured_steps > 0, "探针须在长文档首次量出新行高");
    eprintln!("10 MiB 滚动 {rows} 行，{measured_steps} 步触发行高更新，单步最多更新 {peak_updates} 项，中位耗时 {:?}", durations[durations.len() / 2]);
    assert!(peak_updates < rows / 8, "一处量高变化更新了近整份行高索引，共 {peak_updates} 项");
}

#[gpui::test]
async fn core_repair_visual_search_targets_finish_scroll_without_taking_query_focus(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let mut pending = Vec::new();
    for visual in ["$$\nneedle + 1\n$$", "```mermaid\ngraph TD\nneedle-->end\n```"] {
        let source = format!("intro\n\n{}{}\n\ntail", (0..60).map(|index| format!("paragraph {index}\n\n")).collect::<String>(), visual);
        let range_start = source.find("needle").unwrap();
        let (editor, window_cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, source.clone(), None));
        redraw(window_cx);
        editor.update(window_cx, |editor, cx| {
            editor.open_document_find(cx);
            editor.jump_to_document_search_range(range_start..range_start + 6, cx);
        });
        for _ in 0..100 {
            redraw(window_cx);
            window_cx.executor().advance_clock(Duration::from_millis(16));
            window_cx.run_until_parked();
        }
        editor.read_with(window_cx, |editor, cx| {
            if editor.pending_scroll_active_block_into_view || editor.pending_scroll_placement != crate::editor::ScrollPlacement::IntoView {
                pending.push(visual);
            }
            let host = editor.document.block_entity_by_id(editor.active_entity_id.unwrap()).unwrap();
            assert!(editor.entity_is_mounted(host.entity_id()));
            assert!(!host.read(cx).has_text_layout(), "搜索焦点保持在查询框时，目标需走视觉呈现");
            let bounds = editor.scroll_target_bounds(&host, true, cx).unwrap();
            let viewport = editor.scroll_handle.bounds();
            assert!(bounds.top() < viewport.bottom() && bounds.bottom() > viewport.top(), "视觉命中目标需进入当前视口");
        });
        window_cx.simulate_input("Z");
        redraw(window_cx);
        assert_eq!(editor.read_with(window_cx, |editor, _| editor.buffer.text()), source);
        assert!(editor.read_with(window_cx, |editor, _| editor.workspace.search_query.contains('Z')));
    }
    assert!(pending.is_empty(), "无文字布局的目标无限续帧：{pending:?}");
}

#[gpui::test]
async fn core_repair_missing_scroll_geometry_also_consumes_the_retry_budget(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, "body".into(), None));
    redraw(cx);
    let missing = cx.new(|cx| crate::components::Block::with_record(cx, BlockRecord::paragraph("missing")));
    editor.update(cx, |editor, _| {
        editor.active_entity_id = Some(missing.entity_id());
        editor.pending_focus = None;
        editor.pending_scroll_active_block_into_view = true;
        editor.pending_scroll_placement = crate::editor::ScrollPlacement::Center;
        editor.pending_scroll_recheck_after_layout = false;
        editor.scroll_settle_frames = 2;
    });
    for _ in 0..4 {
        cx.update(|window, cx| editor.update(cx, |editor, cx| editor.apply_pending_scroll_into_view(window, cx)));
    }
    assert!(!editor.read_with(cx, |editor, _| editor.pending_scroll_active_block_into_view));
    assert!(editor.read_with(cx, |editor, _| editor.scroll_recheck_task.is_none()));
}

#[gpui::test]
async fn core_repair_changed_row_plan_rejects_previous_frame_geometry(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, "# first\n\nbody\n\n# second".into(), None));
    redraw(cx);
    redraw(cx);
    editor.update(cx, |editor, _| {
        let run = editor.prev_mounted_run.unwrap();
        assert!(editor.mounted_run_is_addressable(run));
        editor.fold_state_version += 1;
        assert!(!editor.mounted_run_is_addressable(run), "结构版本变化后旧几何不能继续参与命中与量高");
    });
}

/// 焦点岛在并回挂载区之前沿用创建时的引导高度：中间行量高只会改变
/// 挂载区与岛之间的间隔，不该把岛本身一格一格地推走。
#[test]
fn focus_island_lead_freezes_until_it_merges_into_the_run() {
    let mut lock = None;
    let mut first = FocusIsland { row: 5, lead_h: 80.0 };
    Editor::freeze_focus_island_lead(&mut lock, Some(&mut first));
    assert_eq!(first.lead_h, 80.0);

    let mut remeasured = FocusIsland { row: 5, lead_h: 95.0 };
    Editor::freeze_focus_island_lead(&mut lock, Some(&mut remeasured));
    assert_eq!(remeasured.lead_h, 80.0, "同一岛的引导高度应冻结");

    Editor::freeze_focus_island_lead(&mut lock, None);
    assert_eq!(lock, None, "并回挂载区后锁应释放");

    let mut reappeared = FocusIsland { row: 5, lead_h: 200.0 };
    Editor::freeze_focus_island_lead(&mut lock, Some(&mut reappeared));
    assert_eq!(reappeared.lead_h, 200.0, "重新出现时接受新的估计高度");
}

#[gpui::test]
async fn core_repair_focus_island_relearns_its_real_height(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let markdown = format!("```rust\n{}\n```\n\n{}", "let value = 1;\n".repeat(80), (0..200).map(|index| format!("paragraph {index}\n\n")).collect::<String>());
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, markdown, None));
    for _ in 0..4 { redraw(cx); }
    for _ in 0..6 {
        editor.update(cx, |editor, _| editor.scroll_handle.set_offset(gpui::point(px(0.0), -editor.scroll_handle.max_offset().y)));
        redraw(cx);
    }
    editor.update(cx, |editor, _| {
        let run = editor.prev_mounted_run.unwrap();
        assert!(run.row_start > 0, "首块需成为离屏焦点岛");
        let plan = editor.rendered_row_plan.as_ref().unwrap();
        editor.row_stride_cache.remove(&plan.first_ids[0]);
        plan.set_stride(0, 1.0);
    });
    redraw(cx);
    editor.read_with(cx, |editor, _| {
        let plan = editor.rendered_row_plan.as_ref().unwrap();
        assert!(editor.row_stride_cache.get(&plan.first_ids[0]).is_some_and(|height| *height > 1.0), "挂载的焦点岛应恢复真实高度");
    });
}

/// 1046 行源码已读到末行，滑块仍在半屏附近，后续拖动几乎全落在文末留白。
#[gpui::test]
async fn scrollbar_reaches_the_end_when_the_last_source_line_is_visible(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let source = include_str!("../../../vendor/gpui/crates/gpui_macos/src/platform.rs");
    let path = temp_markdown_path("scrollbar-source-platform").with_extension("rs");
    let (editor, cx) =
        cx.add_window_view(|_window, cx| Editor::from_file_source(cx, source.into(), Some(path)));
    cx.update(|window, _cx| window.resize(gpui::size(px(935.0), px(650.0))));
    for _ in 0..4 {
        redraw(cx);
    }
    editor.update(cx, |editor, cx| {
        editor.pending_scroll_active_block_into_view = false;
        editor.pending_scroll_recheck_after_layout = false;
        let last = editor
            .document
            .visible_blocks()
            .last()
            .expect("代码文档应有末块")
            .entity
            .clone();
        let bounds = last.read(cx).last_bounds.expect("末块应完成布局");
        let viewport = editor.scroll_handle.bounds();
        let target = editor.scroll_handle.offset().y - (bounds.bottom() - viewport.bottom());
        editor
            .scroll_handle
            .set_offset(gpui::point(px(0.0), target));
        editor.bump_scrollbar_visibility(cx);
    });
    for _ in 0..4 {
        redraw(cx);
    }
    editor.read_with(cx, |editor, _cx| {
        let position = -f32::from(editor.scroll_handle.offset().y);
        let max = f32::from(editor.scroll_handle.max_offset().y);
        let progress = editor.scrollbar_document_position(position, false)
            / editor.scrollbar_document_position(max, false);
        println!("源码文末：位置 {position} / {max}，滑块进度 {progress}");
        assert!(
            progress > 0.95,
            "最后一行已在视口内时，滑块应接近底部，实际进度 {progress}"
        );
    });
    let thumb = cx
        .debug_bounds("editor-scrollbar-thumb")
        .expect("滑块应绘制");
    let viewport = editor.read_with(cx, |editor, _cx| editor.scroll_handle.bounds());
    assert!(
        viewport.bottom() - thumb.bottom() < viewport.size.height * 0.05,
        "末行可见时滑块也应在轨道底部附近"
    );
    editor.update(cx, |editor, cx| {
        editor.scroll_handle.set_offset(gpui::Point::default());
        editor.bump_scrollbar_visibility(cx);
    });
    for _ in 0..4 {
        redraw(cx);
    }
    let thumb = cx
        .debug_bounds("editor-scrollbar-thumb")
        .expect("滑块应绘制");
    let press = gpui::point(thumb.center().x, thumb.top() + px(1.0));
    let travel = viewport.size.height - thumb.size.height;
    cx.simulate_mouse_down(press, gpui::MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        gpui::point(press.x, viewport.top() + travel * 0.5 + px(1.0)),
        Some(gpui::MouseButton::Left),
        Modifiers::none(),
    );
    for _ in 0..4 {
        redraw(cx);
    }
    editor.read_with(cx, |editor, cx| {
        let center = editor.scroll_handle.bounds().center();
        let line = editor
            .document
            .visible_blocks()
            .iter()
            .find_map(|visible| {
                let block = visible.entity.read(cx);
                let bounds = block.last_bounds?;
                if center.y < bounds.top() || center.y > bounds.bottom() {
                    return None;
                }
                let offset = block.index_for_mouse_position(center);
                let prefix = block
                    .display_text()
                    .get(..offset)
                    .expect("命中偏移应是 UTF-8 边界");
                Some(
                    block.source_line_start()
                        + crate::components::element::source_line_count(prefix)
                        - 1,
                )
            })
            .expect("视口中心应有源码");
        let progress = line as f32 / editor.buffer.line_count() as f32;
        assert!(
            (0.4..0.6).contains(&progress),
            "滑块中点应显示源码中段，实际行 {line}，进度 {progress}"
        );
    });
    cx.simulate_mouse_move(
        gpui::point(press.x, viewport.top() + travel + px(1.0)),
        Some(gpui::MouseButton::Left),
        Modifiers::none(),
    );
    for _ in 0..4 {
        redraw(cx);
    }
    cx.simulate_mouse_up(
        gpui::point(press.x, viewport.top() + travel + px(1.0)),
        gpui::MouseButton::Left,
        Modifiers::none(),
    );
    editor.read_with(cx, |editor, cx| {
        let viewport = editor.scroll_handle.bounds();
        let last = editor
            .document
            .visible_blocks()
            .last()
            .expect("应有末块")
            .entity
            .read(cx);
        let bottom = last.last_bounds.expect("末块应绘制").bottom();
        assert!(
            bottom > viewport.top() && bottom <= viewport.bottom(),
            "拖到底时末行仍应可见"
        );
        assert!(
            (editor.scroll_handle.max_offset().y + editor.scroll_handle.offset().y).abs()
                < px(1.0),
            "滑块底端应对应实际滚动终点"
        );
    });
}

#[gpui::test]
async fn scrollbar_weights_follow_measured_table_height(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let table = format!(
        "| cell | value |\n| --- | --- |\n{}",
        (0..12)
            .map(|index| format!("| cell {index} | value {index} |\n"))
            .collect::<String>()
    );
    let source = format!("intro\n\n{table}\n\nend\n");
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, source, None));
    for _ in 0..8 { redraw(cx); }

    editor.read_with(cx, |editor, cx| {
        let plan = editor.rendered_row_plan.as_ref().expect("应有行计划");
        let table_row = plan
            .rows
            .iter()
            .position(|row| row.entities().any(|entity| entity.read(cx).kind() == crate::components::BlockKind::Table))
            .expect("表格行应标记为动态高度");
        let stride = plan.strides().get(table_row).copied().expect("表格应有实测高度");
        let scrollbar_weight = plan.scrollbar_strides.borrow()[table_row];
        assert_eq!(scrollbar_weight, stride, "表格实测高度必须进入滚动条权重");
        assert!(stride > 30.0, "测试表格应实际占据多行高度");
        let _ = cx;
    });
}

#[gpui::test]
async fn source_scrollbar_weights_refresh_after_inserting_a_line(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let path = temp_markdown_path("scrollbar-source-edit").with_extension("rs");
    let (editor, cx) = cx.add_window_view(|_window, cx| {
        Editor::from_file_source(
            cx,
            "let greeting = \"你好🌿\";\nlet tail = 1;".into(),
            Some(path),
        )
    });
    redraw(cx);
    redraw(cx);
    let before = editor.read_with(cx, |editor, _cx| {
        let plan = editor.rendered_row_plan.as_ref().expect("应有行计划");
        (plan.row_meta_version, plan.scrollbar_strides.borrow()[0])
    });
    cx.simulate_keystrokes("enter");
    redraw(cx);
    redraw(cx);
    editor.read_with(cx, |editor, cx| {
        let plan = editor.rendered_row_plan.as_ref().expect("应有行计划");
        assert!(plan.row_meta_version > before.0, "源码增删行应使行计划失效");
        assert_eq!(
            plan.scrollbar_strides.borrow()[0],
            before.1 * 1.5,
            "两行变三行后滑块权重应按行数更新"
        );
        let block = editor.document.visible_blocks()[0].entity.read(cx);
        assert_eq!(block.last_layout.as_deref().expect("源码应绘制").len(), 3);
        assert!(block.display_text().contains("你好🌿"));
    });
}

#[test]
fn scroll_offset_mapping_scales_bottom_padding_and_preserves_inverse() {
    assert_eq!(Editor::map_scroll_offset(110.0, &[100.0], &[10.0]), 11.0);
    assert_eq!(Editor::map_scroll_offset(11.0, &[10.0], &[100.0]), 110.0);
    assert_eq!(
        Editor::map_scroll_offset(132.0, &[100.0, 20.0], &[10.0, 10.0]),
        22.0
    );
    assert_eq!(
        Editor::map_scroll_offset(22.0, &[10.0, 10.0], &[100.0, 20.0]),
        132.0
    );
}

#[test]
fn centered_column_ratio_stays_full_before_shrink_start() {
    let theme = Theme::default_theme();
    assert_eq!(Editor::centered_column_ratio(900.0, &theme.dimensions), 1.0);
    assert_eq!(
        Editor::centered_column_ratio(theme.dimensions.centered_shrink_start, &theme.dimensions),
        1.0
    );
}

#[test]
fn centered_column_ratio_reaches_new_minimum() {
    let theme = Theme::default_theme();
    let ratio =
        Editor::centered_column_ratio(theme.dimensions.centered_shrink_end, &theme.dimensions);
    assert!((ratio - 0.58).abs() < f32::EPSILON);
}

#[test]
fn scrollbar_geometry_and_inverse_mapping_stay_aligned() {
    let geometry = Editor::scrollbar_geometry(400.0, 600.0, 300.0);
    assert_eq!(geometry.track_height, 400.0);
    assert!(geometry.thumb_height >= 28.0);
    assert!((geometry.thumb_top - (400.0 - geometry.thumb_height) * 0.5).abs() < 0.001);

    let scroll_y = Editor::scroll_offset_for_thumb_top(
        geometry.thumb_top,
        geometry.track_height,
        geometry.thumb_height,
        geometry.max_scroll_y,
    );
    assert!((scroll_y - 300.0).abs() < 0.001);
}

#[test]
fn scrollbar_geometry_handles_a_newly_mounted_short_viewport() {
    let geometry = Editor::scrollbar_geometry(20.0, 100.0, 0.0);
    assert_eq!(geometry.track_height, 20.0);
    assert_eq!(geometry.thumb_height, 20.0);
}

#[test]
fn scrollbar_offset_mapping_clamps_to_track_bounds() {
    let geometry = Editor::scrollbar_geometry(300.0, 450.0, 0.0);
    assert_eq!(
        Editor::scroll_offset_for_thumb_top(
            -25.0,
            geometry.track_height,
            geometry.thumb_height,
            geometry.max_scroll_y,
        ),
        0.0
    );
    assert_eq!(
        Editor::scroll_offset_for_thumb_top(
            999.0,
            geometry.track_height,
            geometry.thumb_height,
            geometry.max_scroll_y,
        ),
        geometry.max_scroll_y
    );
}

/// Equal-height rows as per-row footprints, the input `rendered_window` takes.
fn uniform_strides(count: usize, height: f32) -> Vec<f32> {
    vec![height; count]
}

#[test]
fn rendered_window_culls_offscreen_rows() {
    // 100 rows of 50px (total 5000). Scroll 2000, viewport 400 -> band [2000, 2400].
    let strides = uniform_strides(100, 50.0);
    let window = Editor::rendered_window(&strides, 2000.0, 400.0, 0.0, None);

    // Row i spans [50i, 50i+50). bottom>=2000 -> i>=39; top<=2400 -> i<=48.
    assert_eq!(window.run_start, 39);
    assert_eq!(window.run_end, 49);
    assert!((window.top_h - 1950.0).abs() < 0.01);
    assert!((window.bottom_h - 2550.0).abs() < 0.01);
}

#[test]
fn rendered_window_keeps_focus_row_mounted() {
    let strides = uniform_strides(100, 50.0);
    // Viewport at the top, caret parked far below at row 80.
    let window = Editor::rendered_window(&strides, 0.0, 400.0, 0.0, Some(80));

    // The caret rides its own island; the rows above it stay culled.
    assert_eq!(window.run_start, 0);
    assert_eq!(window.run_end, 9);
    let island = window.focus_island.expect("caret row stays mounted");
    assert_eq!(island.row, 80);
    assert!((island.lead_h - 3550.0).abs() < 0.01);
}

#[test]
fn rendered_window_focus_above_run_does_not_widen_it() {
    // Reading downward leaves the caret at the top of the document, so the rows
    // between it and the viewport must stay culled.
    let strides = uniform_strides(100, 50.0);
    let window = Editor::rendered_window(&strides, 2000.0, 400.0, 0.0, Some(0));

    assert_eq!(window.run_start, 39);
    assert_eq!(window.run_end, 49);
    let island = window.focus_island.expect("caret row stays mounted");
    assert_eq!(island.row, 0);
    assert_eq!(island.lead_h, 0.0);
    assert!((window.top_h - 1900.0).abs() < 0.01);
}

#[test]
fn rendered_window_focus_inside_run_needs_no_island() {
    let strides = uniform_strides(100, 50.0);
    let window = Editor::rendered_window(&strides, 2000.0, 400.0, 0.0, Some(42));

    assert_eq!(window.run_start, 39);
    assert_eq!(window.run_end, 49);
    assert_eq!(window.focus_island, None);
}

#[test]
fn rendered_window_tracks_current_scroll_offset() {
    // Scrolling by one row's height shifts the mounted run by exactly one row.
    let strides = uniform_strides(100, 50.0);

    let low = Editor::rendered_window(&strides, 2000.0, 400.0, 0.0, None);
    let high = Editor::rendered_window(&strides, 2050.0, 400.0, 0.0, None);

    assert_eq!(low.run_start, 39);
    assert_eq!(low.run_end, 49);
    assert_eq!(high.run_start, low.run_start + 1);
    assert_eq!(high.run_end, low.run_end + 1);
}

#[test]
fn rendered_window_has_no_spacer_at_document_edges() {
    let strides = uniform_strides(50, 40.0); // total 2000

    let at_top = Editor::rendered_window(&strides, 0.0, 400.0, 0.0, None);
    assert_eq!(at_top.run_start, 0);
    assert_eq!(at_top.top_h, 0.0);
    assert!(at_top.bottom_h > 0.0);

    let at_bottom = Editor::rendered_window(&strides, 1600.0, 400.0, 0.0, None);
    assert_eq!(at_bottom.run_end, 50);
    assert_eq!(at_bottom.bottom_h, 0.0);
    assert!(at_bottom.top_h > 0.0);
}

#[test]
fn rendered_window_preserves_total_height() {
    let strides = uniform_strides(200, 37.0);
    let total: f32 = strides.iter().sum();

    for &(scroll_y, viewport_height, focus) in &[
        (0.0f32, 500.0f32, None),
        (3000.0, 500.0, None),
        (37.0 * 150.0, 37.0 * 5.0, Some(10usize)),
    ] {
        let window = Editor::rendered_window(&strides, scroll_y, viewport_height, 200.0, focus);
        let rendered: f32 = strides[window.run_start..window.run_end].iter().sum();
        let island: f32 = window
            .focus_island
            .map_or(0.0, |island| island.lead_h + strides[island.row]);
        assert!(
            (window.top_h + rendered + island + window.bottom_h - total).abs() < 0.01,
            "height invariant broken at scroll {scroll_y}"
        );
    }
}

#[test]
fn rendered_window_estimated_row_keeps_culling_active() {
    // Row 60 is an estimated (unmeasured) row; it must not disable culling.
    let mut strides = uniform_strides(100, 50.0);
    strides[60] = 20.0;

    let window = Editor::rendered_window(&strides, 0.0, 400.0, 0.0, None);
    assert_eq!(window.run_start, 0);
    assert!(
        window.run_end < strides.len(),
        "a single estimated row must not disable culling"
    );
}

#[test]
fn rendered_window_all_estimated_windows_near_top() {
    // Cold start: all rows estimated. At the top the window still covers the
    // first rows, so the viewport is never blank while heights are learned.
    let strides = uniform_strides(500, 20.0);

    let window = Editor::rendered_window(&strides, 0.0, 400.0, 0.0, None);
    assert_eq!(window.run_start, 0);
    assert!(window.run_end < strides.len());
    // A viewport-plus-band worth of rows, not the whole document.
    assert!(window.run_end >= 20);
}

#[test]
fn rendered_window_cold_start_covers_the_viewport() {
    // 冷启动时 stride 仍是估计值，run 起点被放在视口上方 overdraw 处。旧实现
    // 把「起点 + COLD_RUN_MAX_ROWS 行」当成挂载上限，12 行的估计高度连视口
    // 顶部都到不了，整屏落在 spacer 上（用户报「长文档滚动到下方全是空白，
    // 等几秒才渲染」）。现在上限只削预挂载：视口顶部必须始终有挂载行，
    // 底部要么被铺满、要么明确要求续帧。
    let estimate = 28.0;
    let viewport = 800.0;
    let overdraw = 800.0;
    let strides = uniform_strides(500, estimate); // 总高 14000，全部为估计值
    let total: f32 = strides.iter().sum();

    for scroll_y in [0.0, 700.0, 2_800.0, 7_000.0, 12_000.0] {
        let window = Editor::rendered_window(&strides, scroll_y, viewport, overdraw, None);
        let mounted_top: f32 = strides[..window.run_start].iter().sum();
        let mounted_bottom: f32 = strides[..window.run_end].iter().sum();
        let viewport_bottom = (scroll_y + viewport).min(total);
        assert!(
            mounted_bottom > scroll_y,
            "scroll {scroll_y}: 视口顶部落在 spacer 上（挂载 {mounted_top}..{mounted_bottom}px）"
        );
        assert!(
            mounted_bottom >= viewport_bottom || window.needs_fill,
            "scroll {scroll_y}: 视口底部 {viewport_bottom}px 是 spacer，且没有要求续帧"
        );
    }
}

#[test]
fn rendered_window_cold_start_still_bounds_the_mount() {
    // 修正不能把冷启动保护整个取消掉：挂载量 = 视口整段 + 两侧预挂载
    // COLD_RUN_MAX_ROWS 行。它随视口高度增长，不随文档长度增长（5 千行
    // 文档也只挂视口那一段）；视口比行预算宽时视口自身也必须整段在内。
    let estimate = 28.0;
    let strides = uniform_strides(5_000, estimate);
    let window = Editor::rendered_window(&strides, 70_000.0, 800.0, 800.0, None);
    let mounted = window.run_end - window.run_start;
    let overdraw_rows = 12; // COLD_RUN_MAX_ROWS
    let viewport_rows = (800.0 / estimate).ceil() as usize + 2;
    assert!(
        mounted <= 2 * overdraw_rows + viewport_rows,
        "挂载 {mounted} 行，超出视口加两侧预挂载的预算"
    );
    assert!(
        mounted * 10 < 5_000,
        "挂载随文档长度增长了：{mounted} 行 / 5000 行"
    );
}

#[test]
fn rendered_window_cap_never_trims_into_the_viewport() {
    // 源码模式一行实测恰好等于估算值（15px 字号 × 1.6 行高不足 28，空块被
    // min_h 撑到 28）。旧上限把终点钉在「视口首行 + 24 行」，一屏 37 行的
    // 视口下沿永远落在 spacer 上，而续帧量到的只有已挂载的那段——没挂载
    // 的行永远量不到，永远无法收敛。
    let strides = uniform_strides(31, 28.0);
    let window = Editor::rendered_window(&strides, 0.0, 1016.0, 800.0, None);
    assert_eq!(window.run_start, 0);
    assert_eq!(
        window.run_end, 31,
        "视口比上限的行预算宽时，视口内的行也必须整段挂载"
    );
    assert!(!window.needs_fill, "视口已整段挂载，不需要续帧");
}

#[gpui::test]
async fn scrolling_a_long_document_keeps_the_viewport_filled(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    // 长文档滚到中段与底部：挂载行必须一直铺到视口底部。旧实现下 12 行的
    // 估计高度盖不住视口，读者看到的是整屏 spacer，要等好几秒才渲染出来。
    let markdown = (0..400)
        .map(|index| format!("## Section {index}\n\nParagraph body for section {index}.\n"))
        .collect::<Vec<_>>()
        .join("\n");
    let (editor, cx) = cx.add_window_view(|_window, cx| Editor::from_markdown(cx, markdown, None));
    redraw(cx);
    redraw(cx);

    for fraction in [0.5_f32, 1.0] {
        editor.update(cx, |editor, _cx| {
            let max = editor.scroll_handle.max_offset().y;
            editor
                .scroll_handle
                .set_offset(gpui::point(gpui::px(0.0), -max * fraction));
        });
        // 冷启动续帧走 16ms 定时器；推进时钟再画两帧，等同真实滚动后的补帧。
        cx.executor().advance_clock(Duration::from_millis(16));
        redraw(cx);
        redraw(cx);

        editor.read_with(cx, |editor, _cx| {
            let run = editor.prev_mounted_run.expect("a run was mounted");
            let viewport = editor
                .last_scroll_viewport_size
                .expect("the viewport size was measured");
            let scroll_y = f32::from(-editor.scroll_handle.offset().y);
            let viewport_bottom = scroll_y + f32::from(viewport.height);
            let last_child = run.child_base + run.row_end - run.row_start - 1;
            let bottom = f32::from(
                editor
                    .scroll_handle
                    .bounds_for_item(last_child)
                    .expect("the mounted run has layout bounds")
                    .bottom(),
            );
            assert!(
                bottom + 0.5 >= viewport_bottom,
                "滚动到 {:.0}% 时挂载内容止于 {bottom}px，视口底部 {viewport_bottom}px 是 spacer",
                fraction * 100.0
            );
        });
    }
}

#[test]
fn rendered_window_scrolled_past_estimates_mounts_trailing_run() {
    // Rows the window has never mounted are lower bounds, so the scroll offset
    // can sit past their running sum. The tail must still fill the viewport.
    let strides = uniform_strides(100, 20.0); // total 2000
    let window = Editor::rendered_window(&strides, 9000.0, 400.0, 200.0, None);

    assert_eq!(window.run_end, 100);
    assert_eq!(window.bottom_h, 0.0);
    let mounted: f32 = strides[window.run_start..window.run_end].iter().sum();
    assert!(
        mounted >= 600.0,
        "a viewport plus overdraw must stay mounted, got {mounted}px"
    );
}

#[gpui::test]
async fn footprints_are_dropped_when_the_scroll_column_changes_shape(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    // Footprints are read back by child index, so anything added to the scroll
    // column would pair them with the wrong rows. The count has to be re-checked
    // rather than assumed, or the mismatch is silent.
    let markdown = (0..60)
        .map(|index| format!("## Section {index}\n\nParagraph {index}.\n"))
        .collect::<Vec<_>>()
        .join("\n");
    let (editor, cx) = cx.add_window_view(|_window, cx| Editor::from_markdown(cx, markdown, None));
    for _ in 0..3 {
        redraw(cx);
    }

    editor.read_with(cx, |editor, _cx| {
        let run = editor.prev_mounted_run.expect("a run was mounted");
        assert!(
            editor.mounted_run_is_addressable(run),
            "the run the column just emitted must be readable"
        );
        for drift in [run.child_count + 1, run.child_count - 1] {
            assert!(
                !editor.mounted_run_is_addressable(MountedRun {
                    child_count: drift,
                    ..run
                }),
                "a column emitting {drift} children instead of {} must not be trusted",
                run.child_count
            );
        }
    });
}

#[gpui::test]
async fn reading_to_the_bottom_leaves_the_caret_row_behind(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    // Scrolling never moves the caret, so it stays where the document loaded.
    // The rows between it and the viewport must not ride along.
    let markdown = (0..200)
        .map(|index| format!("## Section {index}\n\nParagraph body for section {index}.\n"))
        .collect::<Vec<_>>()
        .join("\n");
    let (editor, cx) = cx.add_window_view(|_window, cx| Editor::from_markdown(cx, markdown, None));
    for _ in 0..3 {
        redraw(cx);
    }

    for _ in 0..10 {
        editor.update(cx, |editor, _cx| {
            let max = editor.scroll_handle.max_offset().y;
            editor
                .scroll_handle
                .set_offset(gpui::point(gpui::px(0.0), -max));
        });
        redraw(cx);
        redraw(cx);
    }

    editor.read_with(cx, |editor, _cx| {
        let run = editor.prev_mounted_run.expect("a run was mounted");
        let (run_start, run_end) = (run.row_start, run.row_end);
        let rows = editor.document.visible_blocks().len();
        assert!(
            run_start > 0,
            "the caret's row dragged the whole prefix on screen"
        );
        assert!(
            run_end - run_start < rows / 4,
            "{} of {rows} rows mounted at the bottom of the document",
            run_end - run_start
        );
    });
}

#[gpui::test]
async fn document_present_on_the_first_frame_is_measured_at_the_real_width(
    cx: &mut TestAppContext,
) {
    init_editor_test_app(cx);
    // Launching with a file renders one frame before the scroll bounds exist,
    // collapsing the content column to its floor so every block wraps a
    // character per line. Caching those footprints would size the document from
    // a layout the reader never sees.
    let markdown = (0..40)
        .map(|index| {
            format!(
                "## Section {index}\n\nA paragraph with enough words in it to wrap many times over \
                 once the content column narrows to a sliver.\n"
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let (editor, cx) = cx.add_window_view(|_window, cx| Editor::from_markdown(cx, markdown, None));

    for _ in 0..4 {
        redraw(cx);
    }

    editor.read_with(cx, |editor, _cx| {
        let widest = editor
            .row_stride_cache
            .values()
            .fold(0.0f32, |widest, stride| widest.max(*stride));
        assert!(
            widest > 0.0 && widest < 200.0,
            "headings and one-line paragraphs cannot be {widest}px tall; \
             the first frame's collapsed column was cached"
        );
        let run = editor.prev_mounted_run.expect("a run was mounted");
        assert_eq!(
            run.row_start, 0,
            "the top of the document must stay mounted"
        );
        assert!(
            run.row_end > 8,
            "only {} rows mounted, so the viewport is mostly spacer",
            run.row_end
        );
    });
}

#[gpui::test]
async fn starting_and_ending_scrollbar_drag_updates_editor_state(cx: &mut TestAppContext) {
    let editor = cx.new(|cx| Editor::from_markdown(cx, "alpha".to_string(), None));

    editor.update(cx, |editor, cx| {
        editor.pending_scroll_active_block_into_view = true;
        editor.pending_scroll_recheck_after_layout = true;

        editor.start_scrollbar_drag(12.0, 320.0, 64.0, 500.0, cx);
        assert_eq!(
            editor.scrollbar_drag,
            Some(crate::editor::ScrollbarDragSession {
                thumb_top: 0.0,
                pointer_offset_y: 12.0,
                track_height: 320.0,
                thumb_height: 64.0,
                max_scroll_y: 500.0,
            })
        );
        assert!(!editor.pending_scroll_active_block_into_view);
        assert!(!editor.pending_scroll_recheck_after_layout);

        editor.update_scrollbar_drag(172.0, cx);
        let offset_y = -f32::from(editor.scroll_handle.offset().y);
        assert!(offset_y > 0.0);

        editor.end_scrollbar_drag(cx);
        assert!(editor.scrollbar_drag.is_none());
    });
}


/// 源码模式里连打回车，视口下沿的行必须挂上、行号必须完整：旧实现下这些行
/// 挂不上——文末连打回车，中间十几行行号消失，切一次模式再切回来才恢复。
///
/// 回车新建的是逐行空块，实测行高恰好等于行计划的估算值 `block_min_height`；
/// 冷启动上限的 known 只数实测值**严格大于**估算值的行，这样的行永远不算
/// 已知，上限永不解除，挂载被永久钉在 `viewport_first + 2×COLD_RUN_MAX_ROWS`
/// 行内，`needs_fill` 续帧每帧算出同一个窗口，视口底部就落在 spacer 上。
#[gpui::test]
async fn mashing_enter_at_the_end_of_source_mode_keeps_viewport_rows_mounted(
    cx: &mut TestAppContext,
) {
    init_editor_test_app(cx);
    let (editor, cx) =
        cx.add_window_view(|_window, cx| Editor::from_markdown(cx, "alpha".to_string(), None));
    for _ in 0..3 {
        redraw(cx);
    }
    editor.update(cx, |editor, cx| editor.toggle_view_mode(cx));
    for _ in 0..3 {
        redraw(cx);
    }

    // 光标到文末，连打 30 次回车：回车新建逐行空块，快过渲染帧的一批挤在
    // 同一次更新里，其余逐帧。
    let mash = |count: usize, editor: &gpui::Entity<Editor>, cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| {
            for _ in 0..count {
                let last = editor.read_with(cx, |editor, _cx| {
                    editor.document.root_blocks().last().cloned().expect("有根块")
                });
                last.update(cx, |block, cx| {
                    block.move_to(block.visible_len(), cx);
                    block.on_newline(&Newline, window, cx);
                });
            }
        });
    };
    mash(10, &editor, cx);
    redraw(cx);
    mash(10, &editor, cx);
    redraw(cx);
    mash(10, &editor, cx);

    // 收帧：滚动 settle 与冷启动续帧的 16ms 计时全部放完
    for _ in 0..12 {
        cx.executor().advance_clock(Duration::from_millis(16));
        redraw(cx);
    }

    editor.read_with(cx, |editor, _cx| {
        let rows = editor.document.visible_blocks().len();
        let run = editor.prev_mounted_run.expect("挂载过行");
        eprintln!(
            "RED-GREEN rows={rows} run=[{}..{}] child_base={} child_count={}",
            run.row_start, run.row_end, run.child_base, run.child_count
        );
        // 31 行 × 28px 远小于测试视口：每一行都必须挂在窗口里。任何一行落在
        // spacer 上，用户看到的就是那行没有行号。
        assert_eq!(
            run.row_end, rows,
            "源码模式连打回车后共 {rows} 行，只挂载到第 {} 行，其余行没有行号",
            run.row_end
        );
        assert_eq!(run.row_start, 0, "文档顶部也必须挂载");
    });
}

// 首次读到高代码块时，实测高度替换最低行高，旧的像素比例会让滑块倒退。
#[gpui::test]
async fn first_pass_down_a_long_document_never_moves_the_scrollbar_backwards(
    cx: &mut TestAppContext,
) {
    init_editor_test_app(cx);
    let mut markdown = String::new();
    for index in 0..160 {
        markdown.push_str(&format!(
            "段落 {index}：这是一段长文档中的正文，用于验证首次滚动的稳定性。\n\n"
        ));
        if index % 20 == 19 {
            markdown.push_str("```rust\n");
            for line in 0..80 {
                markdown.push_str(&format!("let value_{line} = {line};\n"));
            }
            markdown.push_str("```\n\n");
        }
    }
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, markdown, None));
    for _ in 0..4 {
        redraw(cx);
    }
    let mut previous_thumb_top = 0.0;
    let mut previous_scroll = 0.0;
    for step in 0..100 {
        let position = editor.read_with(cx, |editor, _| editor.scroll_handle.bounds().center());
        cx.simulate_event(gpui::ScrollWheelEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(-240.0))),
            modifiers: gpui::Modifiers::none(),
            touch_phase: gpui::TouchPhase::default(),
        });
        for frame in 0..3 {
            redraw(cx);
            let thumb = cx.debug_bounds("editor-scrollbar-thumb").expect("滚动条");
            let (scroll, top) = editor.read_with(cx, |editor, _| {
                (
                    f32::from(-editor.scroll_handle.offset().y),
                    f32::from(thumb.top() - editor.scroll_handle.bounds().top()),
                )
            });
            assert!(
                scroll + 0.5 >= previous_scroll,
                "往下读时正文滚动位置不能倒退：{previous_scroll} → {scroll}"
            );
            assert!(
                top + 0.5 >= previous_thumb_top,
                "首次向下滚动第 {step} 步第 {frame} 帧滑块倒退：{previous_thumb_top} → {top}，正文位置 {scroll}"
            );
            previous_scroll = scroll;
            previous_thumb_top = top;
        }
    }
}

#[gpui::test]
async fn measuring_rows_while_dragging_does_not_move_the_thumb_away_from_the_pointer(
    cx: &mut TestAppContext,
) {
    init_editor_test_app(cx);
    let markdown = (0..160)
        .map(|index| {
            format!(
                "## 标题 {index}\n\n{}\n\n",
                "较长正文需要换行显示。".repeat(20)
            )
        })
        .collect::<String>();
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, markdown, None));
    for _ in 0..4 {
        redraw(cx);
    }
    editor.update(cx, |editor, cx| editor.bump_scrollbar_visibility(cx));
    redraw(cx);
    let thumb = cx.debug_bounds("editor-scrollbar-thumb").expect("滑块");
    let viewport = editor.read_with(cx, |editor, _| editor.scroll_handle.bounds());
    let desired_top = f32::from(viewport.size.height) * 0.5;
    let press = gpui::point(thumb.center().x, thumb.top() + gpui::px(1.0));
    cx.simulate_mouse_down(press, gpui::MouseButton::Left, gpui::Modifiers::none());
    cx.simulate_mouse_move(
        gpui::point(press.x, viewport.top() + gpui::px(desired_top + 1.0)),
        Some(gpui::MouseButton::Left),
        gpui::Modifiers::none(),
    );
    for _ in 0..4 {
        redraw(cx);
        let thumb = cx.debug_bounds("editor-scrollbar-thumb").expect("滑块");
        let top = editor.read_with(cx, |editor, _| {
            f32::from(thumb.top() - editor.scroll_handle.bounds().top())
        });
        assert!(
            (top - desired_top).abs() <= 1.0,
            "鼠标不动时，渲染更新不能把滑块移走：目标 {desired_top}，实际 {top}"
        );
        editor.read_with(cx, |editor, _| {
            let drag = editor.scrollbar_drag.expect("拖动中");
            let expected = Editor::scroll_offset_for_thumb_top(
                drag.thumb_top,
                drag.track_height,
                drag.thumb_height,
                drag.max_scroll_y,
            );
            let actual = editor
                .scrollbar_document_position(-f32::from(editor.scroll_handle.offset().y), false);
            assert!(
                (actual - expected).abs() < 1.0,
                "正文位置必须跟随滑块，不能只固定滑块外观：{actual} / {expected}"
            );
        });
    }
}

#[gpui::test]
async fn the_last_mounted_row_also_caches_its_real_height(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let markdown = format!("```rust\n{}\n```", "let value = 1;\n".repeat(80));
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, markdown, None));
    for _ in 0..4 {
        redraw(cx);
    }
    editor.read_with(cx, |editor, _| {
        let plan = editor.rendered_row_plan.as_ref().expect("行计划");
        let run = editor.prev_mounted_run.expect("挂载区");
        let id = plan.first_ids.get(run.row_end - 1).expect("最后一行");
        assert!(
            editor.row_stride_cache.contains_key(id),
            "最后一行不能因为没有后继行就一直使用最低高度估计"
        );
    });
}

/// ⌘± 缩放改变生效字号后，行计划与逐行量高缓存必须按新字号失效：行计划的键
/// 以前不含字号，`centered_width` 又只随视口宽变——缩放后计划命中、量高缓存
/// 一行不清，除当前挂载 run 外的 stride 与滚动条权重仍是旧字号高度，要滚过
/// 一遍才自洽（评审报告维度四建议 10）。断形状（清缓存次数），不断墙钟。
#[gpui::test]
async fn zooming_clears_the_row_stride_cache(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    // 缩放走真实入口会落盘 config：指到独立临时目录，不与并发用例互写。
    let config_root = std::env::temp_dir()
        .join(format!("velora-zoom-cache-{}", std::process::id()))
        .join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir_all(&config_root).expect("create config root");
    let _config_root = crate::config::override_test_config_root(config_root.clone());
    cx.update(|cx| crate::config::EditorSettings::install_test_settings(cx, true));
    let (editor, cx) = cx.add_window_view(|_window, cx| {
        Editor::from_markdown(cx, "# 标题\n\n段落一\n\n段落二\n\n段落三\n".to_string(), None)
    });
    redraw(cx);
    redraw(cx);
    let before =
        editor.read_with(cx, |editor, _| editor.row_stride_cache_clears.get());

    editor.update(cx, |editor, cx| {
        editor.zoom_by(10, cx); // ⌘+ 的真实入口（set_zoom_percent + refresh_windows）
    });
    redraw(cx);

    let after = editor.read_with(cx, |editor, _| editor.row_stride_cache_clears.get());
    assert!(
        after > before,
        "生效字号变化必须像列宽变化一样清逐行量高缓存（before={before}, after={after}）"
    );
}

/// 视口顶对应的缓冲区行号。两种视图是同一份缓冲区的两份投影，切视图前后
/// 这个数应该停在原地——它是「读者正看着哪一段」的坐标，与光标无关。
///
/// 只认当前挂载的块：`last_bounds` 不会随块滚出视口清掉（曾画过就一直留着上次
/// 的窗口坐标），拿它当「这一块在视口里」会把陈旧的文档开头认成落点。
fn source_line_at_viewport_top(editor: &Editor, cx: &gpui::App) -> Option<usize> {
    let viewport_top = editor.scroll_handle.bounds().top();
    for entry in editor.document.visible_blocks() {
        let id = entry.entity.entity_id();
        if !editor.entity_is_mounted(id) {
            continue;
        }
        let block = entry.entity.read(cx);
        let Some(bounds) = block.last_bounds else {
            continue;
        };
        if bounds.bottom() <= viewport_top {
            continue;
        }
        let y = viewport_top.max(bounds.top());
        let local = block.index_for_mouse_position(gpui::point(bounds.left() + px(1.0), y));
        let span = editor.document.source_span_of(id)?;
        let offset = if editor.view_mode == ViewMode::Source {
            span.start + local.min(span.len())
        } else {
            let content = block.current_range_to_markdown_range(local..local).start;
            let mapping = editor.source_mapping_for_entity(id, cx)?;
            let last = mapping.content_to_source.len().saturating_sub(1);
            span.start + mapping.content_to_source[content.min(last)]
        };
        return Some(editor.buffer.line_of(offset));
    }
    None
}

fn settle_view_frames(cx: &mut VisualTestContext) {
    for _ in 0..8 {
        cx.executor().advance_clock(Duration::from_millis(16));
        redraw(cx);
    }
}

/// 1500 行软换行正文：渲染态是一块长段落，源码态切成 512 行的三根投影块——
/// 两种视图的行结构完全不同，唯一能对上的坐标是缓冲区字节偏移。
fn soft_wrapped_source_lines(lines: usize) -> String {
    (0..lines)
        .map(|index| format!("第 {index} 行正文"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn scroll_viewport_to_fraction(editor: &gpui::Entity<Editor>, cx: &mut VisualTestContext, fraction: f32) {
    // 走用户滚动的真实入口：
    // `set_vertical_scroll_offset` 会作废还在排队的「把光标块滚进视口」，
    // 和鼠标滚轮/拖滑块是同一条语义（`on_editor_scroll_wheel`）。
    editor.update(cx, |editor, cx| {
        let max = editor.scroll_handle.max_offset().y;
        editor.set_vertical_scroll_offset(-max * fraction, cx);
    });
    settle_view_frames(cx);
}

/// 光标留在文档开头、读者正滚在中段时切视图模式：视口要停在同一处内容上。
///
/// 旧实现切完只把**光标**所在块滚进视口（`pending_scroll_active_block_into_view`），
/// 光标留在文档开头时，切一次模式就被拽回顶部。
#[gpui::test]
async fn switching_to_source_mode_keeps_the_reading_position(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx.add_window_view(|_window, cx| {
        Editor::from_markdown(cx, soft_wrapped_source_lines(1500), None)
    });
    redraw(cx);
    redraw(cx);

    scroll_viewport_to_fraction(&editor, cx, 0.5);
    let before = editor
        .read_with(cx, |editor, cx| source_line_at_viewport_top(editor, cx))
        .expect("视口顶应落在已绘制的块上");
    assert!(before > 100, "前提：视口已滚到中段（第 {before} 行）");

    editor.update(cx, |editor, cx| editor.toggle_view_mode(cx));
    settle_view_frames(cx);

    let after = editor
        .read_with(cx, |editor, cx| source_line_at_viewport_top(editor, cx))
        .expect("视口顶应落在已绘制的块上");
    assert!(
        after.abs_diff(before) <= 2,
        "切到源码模式后视口顶应停在原来那一行附近：切前第 {before} 行，切后第 {after} 行"
    );
}

/// 反向的一半：源码模式里滚着看，切回渲染视图也要停在原地。
#[gpui::test]
async fn switching_back_to_rendered_mode_keeps_the_reading_position(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx.add_window_view(|_window, cx| {
        Editor::from_markdown(cx, soft_wrapped_source_lines(1500), None)
    });
    redraw(cx);
    redraw(cx);
    editor.update(cx, |editor, cx| editor.toggle_view_mode(cx));
    settle_view_frames(cx);

    scroll_viewport_to_fraction(&editor, cx, 0.5);
    let before = editor
        .read_with(cx, |editor, cx| source_line_at_viewport_top(editor, cx))
        .expect("视口顶应落在已绘制的块上");
    assert!(before > 100, "前提：视口已滚到中段（第 {before} 行）");

    editor.update(cx, |editor, cx| editor.toggle_view_mode(cx));
    settle_view_frames(cx);

    let after = editor
        .read_with(cx, |editor, cx| source_line_at_viewport_top(editor, cx))
        .expect("视口顶应落在已绘制的块上");
    assert!(
        after.abs_diff(before) <= 2,
        "切回渲染模式后视口顶应停在原来那一行附近：切前第 {before} 行，切后第 {after} 行"
    );
}

/// 每块每帧不许做整份主题的字号派生（评审报告维度四建议 5）：块渲染以前
/// 各自 clone 整份 Theme（约 4KB）再 apply_scaled_typography——六块文档三帧
/// 就是二十来次整份克隆。外壳与块共用 ThemeManager 的派生 Arc 后，稳定帧不再派生。
#[gpui::test]
async fn stable_frames_derive_theme_once(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (_editor, cx) = cx.add_window_view(|_window, cx| {
        Editor::from_markdown(cx, "一\n\n二\n\n三\n\n四\n\n五\n".to_string(), None)
    });
    redraw(cx);
    redraw(cx);

    let before = crate::config::preferences::probe::scaled_derives();
    redraw(cx);
    let derives = crate::config::preferences::probe::scaled_derives() - before;
    assert_eq!(
        derives, 0,
        "稳定帧应复用派生主题，实际仍派生 {derives} 次"
    );
}

/// 源码模式切回渲染模式：视口顶要停在同一处内容上。
///
/// 夹具必须是**多块**文档：单块文档整篇就是一个块，块级几何永远是新鲜的，
/// 抓不到「视口顶落在了哪一块」这件事上的陈旧坐标——`last_bounds` 不会随块
/// 滚出视口清掉，曾画过的块会一直留着上次的窗口坐标，按它挑落点就会把文档
/// 开头认成读者正看的地方。
#[gpui::test]
async fn toggling_view_mode_round_trip_keeps_the_reading_position(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let markdown = (0..240)
        .map(|index| {
            format!(
                "## 小节 {index}\n\n小节 {index} 的正文，带 `代码` 与 [链接](https://example.com)。\n\n- 列表项 {index}\n- 另一项\n\n---\n\n"
            )
        })
        .collect::<String>();
    let (editor, cx) = cx.add_window_view(|_window, cx| Editor::from_markdown(cx, markdown, None));
    // 先让行高量定：冷启动的 stride 是估计值，按它算出的滚动上限远小于全文，
    // 这时候设的「滚到一半」只滚了一点点。
    settle_view_frames(cx);
    settle_view_frames(cx);

    scroll_viewport_to_fraction(&editor, cx, 0.5);
    let start = editor
        .read_with(cx, |editor, cx| source_line_at_viewport_top(editor, cx))
        .expect("视口顶应落在已挂载的块上");
    assert!(start > 200, "前提：视口已滚到中段（第 {start} 行）");

    editor.update(cx, |editor, cx| editor.toggle_view_mode(cx));
    settle_view_frames(cx);
    let source = editor
        .read_with(cx, |editor, cx| source_line_at_viewport_top(editor, cx))
        .expect("源码模式应有落点");
    assert!(
        source.abs_diff(start) <= 2,
        "切到源码模式后视口顶应停在原来那一行附近：切前第 {start} 行，切后第 {source} 行"
    );

    editor.update(cx, |editor, cx| editor.toggle_view_mode(cx));
    settle_view_frames(cx);
    let back = editor
        .read_with(cx, |editor, cx| source_line_at_viewport_top(editor, cx))
        .expect("渲染模式应有落点");
    assert!(
        back.abs_diff(start) <= 2,
        "切回渲染模式后视口顶应停在原来那一行附近：切前第 {start} 行，切后第 {back} 行"
    );
}

fn check_nested_view_mode_anchor(cx: &mut TestAppContext, start_in_source: bool) {
    init_editor_test_app(cx);
    let anchor = "子条目 18 的正文";
    let mut markdown = String::from("光标保留在开头。\n\n");
    for index in 0..600 {
        markdown.push_str(&format!("前文第 {index} 段。\n\n"));
    }
    markdown.push_str("- 父条目\n");
    for index in 0..32 {
        markdown.push_str(&format!("  - 子条目 {index} 的正文\n"));
    }
    markdown.push('\n');
    for index in 0..600 {
        markdown.push_str(&format!("后文第 {index} 段。\n\n"));
    }
    let anchor_offset = markdown.find(anchor).expect("夹具包含目标子条目");
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, markdown, None));
    settle_view_frames(cx);
    let caret = "光标".len();
    editor.update(cx, |editor, cx| {
        let first = editor.document.first_root().expect("首段").clone();
        first.update(cx, |block, _| block.selected_range = caret..caret);
        editor.focus_block(first.entity_id());
        if start_in_source {
            editor.toggle_view_mode_from_ui(cx);
        }
        editor.toggle_reading_mode(cx);
    });
    settle_view_frames(cx);

    let (block, local, anchor_line) = editor.read_with(cx, |editor, cx| {
        let (block, local) = if start_in_source {
            editor.block_and_display_offset_for_source_offset(anchor_offset, cx)
                .expect("源码投影包含目标行")
        } else {
            let block = editor.document.visible_blocks().iter()
                .find(|entry| entry.entity.read(cx).display_text() == anchor)
                .expect("渲染投影包含目标子条目").entity.clone();
            (block, 0)
        };
        (block, local, editor.buffer.line_of(anchor_offset))
    });
    editor.update(cx, |editor, cx| {
        let (top, _) = editor.estimated_row_span_for_block(block.entity_id()).expect("目标行");
        editor.set_vertical_scroll_offset(-px(top), cx);
    });
    settle_view_frames(cx);
    editor.update(cx, |editor, cx| {
        let bounds = block.read(cx).visible_range_bounds(local..local).expect("目标行的文字几何");
        let delta = bounds.top() - editor.scroll_handle.bounds().top() + px(1.0);
        editor.set_vertical_scroll_offset(editor.scroll_handle.offset().y - delta, cx);
    });
    settle_view_frames(cx);

    for source in [start_in_source, !start_in_source] {
        editor.read_with(cx, |editor, cx| {
            assert!(editor.is_read_only());
            assert_eq!(editor.view_mode == ViewMode::Source, source);
            assert_eq!(editor.capture_source_selection_snapshot(cx).range, caret..caret);
            if source {
                assert_eq!(source_line_at_viewport_top(editor, cx), Some(anchor_line));
            } else {
                let (top, _, _) = editor.block_at_viewport_top(cx).expect("视口顶部的正文块");
                assert_eq!(top.read(cx).display_text(), anchor, "视口应停在同一条嵌套列表项");
            }
        });
        if source == start_in_source {
            editor.update(cx, |editor, cx| editor.toggle_view_mode_from_ui(cx));
            settle_view_frames(cx);
        }
    }
    let scroll_before_editing = editor.read_with(cx, |editor, _| editor.scroll_handle.offset().y);
    editor.update(cx, |editor, cx| editor.toggle_reading_mode(cx));
    settle_view_frames(cx);
    editor.read_with(cx, |editor, cx| {
        assert!(!editor.is_read_only());
        assert_eq!(editor.capture_source_selection_snapshot(cx).range, caret..caret);
        assert_eq!(editor.scroll_handle.offset().y, scroll_before_editing);
    });
}

#[gpui::test]
fn view_mode_preserves_nested_scroll_anchor_into_source(cx: &mut TestAppContext) {
    check_nested_view_mode_anchor(cx, false);
}

#[gpui::test]
fn view_mode_preserves_nested_scroll_anchor_into_rendered(cx: &mut TestAppContext) {
    check_nested_view_mode_anchor(cx, true);
}


/// 拖动滚动条期间文档变短：冻结的上限不能把滚动偏移带到当前可滚范围之外。
#[gpui::test]
async fn scrollbar_drag_clamps_to_the_current_max_after_the_document_shrinks(
    cx: &mut TestAppContext,
) {
    init_editor_test_app(cx);
    let source = (0..300)
        .map(|index| format!("line {index}\n\n"))
        .collect::<String>();
    let (editor, cx) = cx.add_window_view(|_, cx| {
        Editor::from_markdown(cx, source, None)
    });
    for _ in 0..3 {
        redraw(cx);
    }
    editor.update(cx, |editor, cx| {
        let max = f32::from(editor.scroll_handle.max_offset().y).max(1.0);
        editor.start_scrollbar_drag(0.0, 320.0, 64.0, max, cx);
        editor.update_scrollbar_drag(300.0, cx);
    });
    redraw(cx);
    // 文档大幅变短：当前可滚上限跟着缩水。
    editor.update(cx, |editor, cx| {
        let total = editor.buffer.byte_len();
        editor.buffer.edit(0..total, "短文档\n");
        editor.rebuild_document_from_buffer(cx);
        editor.mark_dirty_written_back(cx);
    });
    redraw(cx);
    editor.read_with(cx, |editor, _cx| {
        let offset = f32::from(editor.scroll_handle.offset().y);
        let max = f32::from(editor.scroll_handle.max_offset().y);
        assert!(
            offset >= -max - 0.5,
            "拖动偏移越过了当前上限：offset {offset}，当前 max {}",
            -max
        );
    });
}

/// 「这块挂载了吗」按可见下标直接定位行，不再逐行扫挂载成员：
/// 换模式取视口锚时会对每个可见块问一遍，线性扫描是 O(可见块×挂载行)。
#[gpui::test]
async fn mount_check_locates_the_row_by_visible_index(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let markdown = (0..1500)
        .map(|index| format!("段落 {index}\n\n"))
        .collect::<String>();
    let (editor, cx) = cx.add_window_view(|_, cx| {
        Editor::from_markdown(cx, markdown, None)
    });
    redraw(cx);
    redraw(cx);
    crate::editor::window_state::MOUNT_ENTITY_PROBES.with(|probes| probes.set(0));
    editor.read_with(cx, |editor, cx| {
        let _ = editor.block_at_viewport_top(cx);
    });
    let probes = crate::editor::window_state::MOUNT_ENTITY_PROBES.with(|probes| probes.get());
    assert!(
        probes <= 5000,
        "一次视口锚换算比较了 {probes} 个行成员：挂载判断仍在逐行扫"
    );
}

/// 行高不均匀的文档里跳到靠后的块：落点按行计划实测前缀，一次跳到位，
/// 不该先按「块序号 / 总块数」平均比例偏出几屏再爬回来。
#[gpui::test]
async fn jumping_to_a_late_block_lands_on_its_measured_row(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let mut source = String::from("```rust\n");
    for index in 0..600 {
        source.push_str(&format!("let value_{index} = {index};\n"));
    }
    source.push_str("```\n\n");
    for index in 0..60 {
        source.push_str(&format!("段落 {index}\n\n"));
    }
    let (editor, cx) = cx.add_window_view(|_, cx| {
        Editor::from_markdown(cx, source, None)
    });
    redraw(cx);
    redraw(cx);
    let target = editor.read_with(cx, |editor, cx| {
        editor
            .document
            .visible_blocks()
            .iter()
            .find(|visible| visible.entity.read(cx).display_text() == "段落 50")
            .map(|visible| visible.entity.clone())
            .expect("目标段落")
    });
    editor.update(cx, |editor, cx| {
        editor.focus_block(target.entity_id());
        editor.pending_scroll_active_block_into_view = true;
        editor.pending_scroll_placement = crate::editor::ScrollPlacement::Top;
        editor.pending_scroll_recheck_after_layout = false;
        editor.scroll_settle_frames = 8;
        cx.notify();
    });
    // 直接走一次「目标未挂载」的滚动交还：目标此刻没有任何几何，落点只能估计。
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.apply_pending_scroll_into_view(window, cx);
        });
    });
    // 只画一帧：下一帧目标就有真实几何、会被精确对齐，掩掉首跳的偏差。
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();
    editor.read_with(cx, |editor, cx| {
        let viewport = editor.scroll_handle.bounds();
        let target_top = target
            .read(cx)
            .last_bounds
            .map(|bounds| bounds.top())
            .expect("目标应已挂载并绘制");
        assert!(
            (f32::from(target_top - viewport.top())).abs() <= f32::from(viewport.size.height),
            "首跳后目标离视口顶 {target_top:?}（视口 {viewport:?}）：估计落点偏出一屏"
        );
    });
}

/// 标签现场还没交还时改变视口尺寸：不能把「回到上次阅读位置」丢掉，
/// 也不能顺手把视口拽向活动块（交还本身会按新视口量尺寸）。
#[gpui::test]
async fn resizing_the_viewport_keeps_a_pending_scroll_restore(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx.add_window_view(|_, cx| {
        Editor::from_markdown(cx, "alpha\n\nbeta".to_string(), None)
    });
    redraw(cx);
    editor.update(cx, |editor, cx| {
        editor.last_scroll_viewport_size = Some(gpui::size(gpui::px(800.0), gpui::px(600.0)));
        editor.pending_scroll_restore = Some(crate::editor::DocumentView {
            view_mode: crate::editor::ViewMode::Rendered,
            csv_table_visible: false,
            content_len: 0,
            content_version: 0,
            scroll_y: 120.0,
            row_anchor: None,
            row_layout: None,
            editing_state: None,
            selection: crate::editor::UndoSelectionSnapshot {
                range: 0..0,
                reversed: false,
            },
        });
        let refocus_before = editor.pending_scroll_active_block_into_view;
        editor.sync_scroll_viewport(gpui::size(gpui::px(700.0), gpui::px(600.0)), cx);
        assert!(
            editor.pending_scroll_restore.is_some(),
            "视口尺寸变化把尚未交还的阅读现场取消了"
        );
        assert_eq!(
            editor.pending_scroll_active_block_into_view, refocus_before,
            "resize 顺手发起了「滚到活动块」，会顶掉现场交还"
        );
    });
}

/// 交还现场把挂载上界钉在旧行号上；键盘/滚轮滚到它上方之后，上面的行必须
/// 重新挂载（否则视口上方整段是 spacer 空白，且不会自愈）。
#[gpui::test]
async fn scrolling_above_the_restored_row_releases_the_mount_floor(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let markdown = (0..300)
        .map(|index| format!("段落 {index}\n\n"))
        .collect::<String>();
    let (editor, cx) = cx.add_window_view(|_, cx| {
        Editor::from_markdown(cx, markdown, None)
    });
    redraw(cx);
    redraw(cx);
    let (floor_top, first_id) = editor.read_with(cx, |editor, _cx| {
        let plan = editor.rendered_row_plan.as_ref().expect("行计划");
        let prefix = plan.stride_prefix();
        let floor = 150usize.min(plan.rows.len().saturating_sub(1));
        (
            prefix.nonnegative.offset_at(floor).unwrap_or_default(),
            editor.document.visible_blocks()[0].entity.entity_id(),
        )
    });
    editor.update(cx, |editor, _cx| {
        editor.restored_row_start = Some(150);
        let mut offset = editor.scroll_handle.offset();
        offset.y = gpui::px(-floor_top);
        editor.scroll_handle.set_offset(offset);
    });
    redraw(cx);
    // 用户滚回顶部：钳制应当放开，第一段重新挂载。
    editor.update(cx, |editor, _cx| {
        let mut offset = editor.scroll_handle.offset();
        offset.y = gpui::px(0.0);
        editor.scroll_handle.set_offset(offset);
    });
    redraw(cx);
    editor.read_with(cx, |editor, _cx| {
        assert!(
            editor.entity_is_mounted(first_id),
            "滚回顶部后第一段仍未挂载：挂载上界还钉在交还行上"
        );
    });
}

/// 带行内记号的渲染块换到源码模式：视口锚点必须走源码映射，
/// 不能退回「显示偏移当源码偏移」的兜底（那会落进记号中间）。
#[gpui::test]
async fn switching_to_source_mode_uses_the_source_mapping_for_a_markup_block(
    cx: &mut TestAppContext,
) {
    init_editor_test_app(cx);
    let markdown = (0..200)
        .map(|index| format!("段落 {index} __粗__ `code`\n\n"))
        .collect::<String>();
    let (editor, cx) = cx.add_window_view(|_, cx| {
        Editor::from_markdown(cx, markdown, None)
    });
    redraw(cx);
    redraw(cx);
    editor.update(cx, |editor, _cx| {
        let mut offset = editor.scroll_handle.offset();
        offset.y = gpui::px(-600.0);
        editor.scroll_handle.set_offset(offset);
    });
    redraw(cx);
    editor.update(cx, |editor, cx| editor.toggle_view_mode(cx));
    redraw(cx);
    redraw(cx);
    editor.read_with(cx, |editor, _cx| {
        assert_eq!(
            editor.view_anchor_mapping_fallbacks.get(),
            0,
            "带行内记号的块拿不到源码映射：视口锚点退回了块首"
        );
    });
}


/// 冷启动续挂的 8 帧上限只是约束高频重排：到顶后要降频续挂（每 250ms 一帧）
/// 直到铺满，不能无限期放弃。这里直接验证续挂调度本身：重复请求只保留一个
/// 任务，到点清掉任务并再刷一帧。连续 8 帧 needs_fill 的极端行高夹具造不出来，
/// paint 分支的触发条件未单测。
#[gpui::test]
async fn cold_fill_cap_schedules_a_single_low_frequency_retry(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, "# a\n".into(), None));
    redraw(cx);
    editor.update(cx, |editor, cx| {
        editor.schedule_cold_fill_retry(cx);
        editor.schedule_cold_fill_retry(cx);
        assert!(
            editor.cold_fill_retry_task.is_some(),
            "到顶后应安排低频续挂"
        );
    });
    cx.executor().advance_clock(Duration::from_millis(300));
    cx.run_until_parked();
    editor.read_with(cx, |editor, _| {
        assert!(
            editor.cold_fill_retry_task.is_none(),
            "续挂到点后应清任务并再刷一帧"
        );
    });
}

/// issue#16 的语料：长文档 + 一堆标题，行高不均匀（长短段落 + 代码块），
/// 跳转落点既远又落在估计偏差大的区域。
fn outline_jump_source(sections: usize) -> String {
    let mut source = String::new();
    for section in 0..sections {
        source.push_str(&format!("# 第 {section} 节\n\n"));
        for line in 0..(section % 7) {
            source.push_str(&format!("正文第 {line} 行，用来制造不均匀的行高。\n\n"));
        }
        if section % 11 == 0 {
            source.push_str("```\n");
            for line in 0..12 {
                source.push_str(&format!("let value_{line} = {line};\n"));
            }
            source.push_str("```\n\n");
        }
    }
    source
}

/// 打开大纲面板并点指定标题（走的是和大纲点击同一个入口）。
fn click_outline_heading_named(
    editor: &mut Editor,
    source: &str,
    heading: &str,
    cx: &mut gpui::Context<Editor>,
) {
    let line = source
        .lines()
        .position(|line| line == heading)
        .expect("目标标题");
    editor.workspace.is_open = true;
    editor.workspace.active_tab = crate::editor::workspace::WorkspaceTab::Outline;
    editor.sync_workspace_outline(cx);
    editor.open_outline_node(format!("outline:{line}"), line, cx);
}

/// 打开大纲面板并点「第 100 节」（走的是和大纲点击同一个入口）。
fn click_outline_heading(editor: &mut Editor, source: &str, cx: &mut gpui::Context<Editor>) {
    click_outline_heading_named(editor, source, "# 第 100 节", cx);
}

/// issue#16：Windows 全屏下点大纲跳转后正文上下抖、滚轮像失灵。
/// 视口尺寸持续微动时，「布局重算后再校验」会逐帧续满校验预算，跳转请求永远
/// 收不掉，于是每帧都按跳转目标重新对齐一次。
#[gpui::test]
async fn an_outline_jump_settles_even_when_the_viewport_keeps_changing_size(
    cx: &mut TestAppContext,
) {
    init_editor_test_app(cx);
    let source = outline_jump_source(120);
    let (editor, cx) = cx.add_window_view(|_, cx| {
        Editor::from_markdown(cx, source.clone(), None)
    });
    cx.simulate_resize(gpui::size(px(1600.0), px(1200.0)));
    for _ in 0..2 {
        redraw(cx);
    }
    editor.update(cx, |editor, cx| click_outline_heading(editor, &source, cx));
    let mut moved_frames = 0;
    let mut previous_offset: Option<f32> = None;
    for frame in 0..120 {
        redraw(cx);
        let height = if frame % 2 == 0 { 1200.0 } else { 1200.6 };
        editor.update(cx, |editor, cx| {
            editor.sync_scroll_viewport(gpui::size(px(1600.0), px(height)), cx);
        });
        let offset = editor.read_with(cx, |editor, _| f32::from(editor.scroll_handle.offset().y));
        if previous_offset.is_some_and(|previous| (previous - offset).abs() > 0.5) {
            moved_frames += 1;
        }
        previous_offset = Some(offset);
    }
    editor.read_with(cx, |editor, _| {
        // 视口每帧都变时，resize 会一直重新发起「让活动块可见」的请求（这是对的），
        // 但落点口径必须已经退化：跳转的绝对对齐不能被无限续命，否则每一帧都按
        // 跳转目标重新居中一次——用户看到的就是正文疯狂上下抖。
        assert_eq!(
            editor.pending_scroll_placement,
            crate::editor::ScrollPlacement::IntoView,
            "视口每帧微动时跳转对齐没退化成最小可见调整：每帧重新居中=正文抖"
        );
    });
    assert!(
        moved_frames <= 8,
        "跳转后视口被反复拽动 {moved_frames} 帧（共 120 帧），用户看到的正是上下抖"
    );
}

/// issue#16 的另一半：抖动期间滚轮完全无效。跳转请求还挂着时用户滚轮，
/// 必须由用户接管（正文停在用户滚到的位置），不能下一帧又被拽回跳转目标。
#[gpui::test]
async fn wheel_scroll_takes_over_from_a_pending_outline_jump(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let source = outline_jump_source(120);
    let (editor, cx) = cx.add_window_view(|_, cx| {
        Editor::from_markdown(cx, source.clone(), None)
    });
    cx.simulate_resize(gpui::size(px(1600.0), px(1200.0)));
    for _ in 0..2 {
        redraw(cx);
    }
    editor.update(cx, |editor, cx| click_outline_heading(editor, &source, cx));
    editor.read_with(cx, |editor, _| {
        assert!(
            editor.pending_scroll_active_block_into_view,
            "跳转请求应处于挂起状态（用户此刻滚轮要能接管）"
        );
    });
    let position = editor.read_with(cx, |editor, _| editor.scroll_handle.bounds().center());
    cx.simulate_event(gpui::ScrollWheelEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-600.0))),
        modifiers: Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
    });
    editor.read_with(cx, |editor, _| {
        assert!(
            !editor.pending_scroll_active_block_into_view,
            "滚轮必须当场作废挂着的跳转请求，否则下一帧又被拽回目标（滚轮看着像失灵）"
        );
    });
    redraw(cx);
    let after_wheel = editor.read_with(cx, |editor, _| f32::from(editor.scroll_handle.offset().y));
    for _ in 0..6 {
        redraw(cx);
    }
    editor.read_with(cx, |editor, _| {
        let settled = f32::from(editor.scroll_handle.offset().y);
        assert!(
            (settled - after_wheel).abs() <= 1.0,
            "滚轮之后视口又被跳转拽走：{after_wheel} → {settled}"
        );
    });
}

/// issue#16 的实际形态：对齐残差是布局量化来的 0.3px 级余数，每帧反号。
/// 写下去就是两帧互相抵消的两态震荡——正文每帧挪半个设备像素、请求永远收不掉
/// （Windows 全屏那次取证日志里实测 0.33/0.67 两个值来回 179 帧）。
#[test]
fn sub_pixel_alignment_residual_counts_as_aligned() {
    // 取证日志里来回的就是这两个值
    assert!(!Editor::alignment_correction_is_worth_applying(0.34));
    assert!(!Editor::alignment_correction_is_worth_applying(-0.34));
    // 一直到收敛判据边界都不写
    assert!(!Editor::alignment_correction_is_worth_applying(1.9));
    // 真正需要跳的那一截照常写
    assert!(Editor::alignment_correction_is_worth_applying(2.1));
    assert!(Editor::alignment_correction_is_worth_applying(31.0));
}

/// issue#16 的另一半：目标块没挂载时落点只能靠估算，估算随中间行的实测
/// 行高逐帧漂移。距离不再缩小就当到位——否则「这一帧动过就续预算」会把
/// 请求一路拖到帧数上限，每帧半屏地来回蹭。
#[test]
fn estimate_stops_when_the_distance_stops_shrinking() {
    assert!(Editor::estimate_made_progress(f32::INFINITY, 500.0));
    assert!(Editor::estimate_made_progress(500.0, 100.0));
    // 停在原处、反向漂移都不算进展
    assert!(!Editor::estimate_made_progress(100.0, 100.0));
    assert!(!Editor::estimate_made_progress(100.0, 100.5));
    assert!(!Editor::estimate_made_progress(0.0, 0.0));
}

/// 跳转可以在上一条请求收掉之前换目标（连着点两个大纲标题）。估算距离若跨请求
/// 沿用，新目标第一帧就比旧距离远，`estimate_made_progress` 判成「没有进展」、
/// 请求当帧被收掉——用户点了大纲，正文一动不动。
///
/// 夹具里一条请求跑不满两帧估算（paint 会先把目标块挂上来，之后走精确对齐），
/// 所以这里直接把「上一条请求留下的距离」写进去，复现用户连点时的那一帧。
#[gpui::test]
async fn a_new_jump_does_not_inherit_the_previous_estimate_distance(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let source = outline_jump_source(400);
    let (editor, cx) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, source.clone(), None));
    cx.simulate_resize(gpui::size(px(1600.0), px(800.0)));
    for _ in 0..2 {
        redraw(cx);
    }
    editor.update(cx, |editor, cx| {
        editor.scroll_estimate_distance = 40.0;
        click_outline_heading_named(editor, &source, "# 第 300 节", cx);
    });
    for _ in 0..10 {
        redraw(cx);
    }
    editor.read_with(cx, |editor, _| {
        let offset = f32::from(editor.scroll_handle.offset().y);
        assert!(
            offset < -10_000.0,
            "新跳转沿用了上一条请求的估算距离，正文没滚过去（offset={offset}）"
        );
        assert!(
            !editor.pending_scroll_active_block_into_view,
            "跳转结束后请求应当收掉"
        );
    });
}

#[gpui::test]
async fn audit_render_focus_follows_window_and_current_document_membership(cx: &mut TestAppContext) {
    use crate::editor::tree::FOCUS_BLOCK_VISITS;


    init_editor_test_app(cx);
    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::from_markdown(cx, "first\n\nlast".into(), None));
    cx.update(|window, cx| editor.update(cx, |editor, cx| {
        let first = editor.document.first_root().unwrap().clone();
        let last = editor.document.root_blocks().last().unwrap().clone();
        let outside = cx.focus_handle();
        let last_focus = last.read(cx).focus_handle.clone();
        window.focus(&last_focus, cx);
        assert_eq!(editor.document.focused_block_entity_id(window, cx), Some(last.entity_id()));
        let visits = FOCUS_BLOCK_VISITS.get();
        assert_eq!(editor.document.focused_block_entity_id(window, cx), Some(last.entity_id()));
        assert_eq!(FOCUS_BLOCK_VISITS.get(), visits);
        window.focus(&outside, cx);
        assert_eq!(editor.document.focused_block_entity_id(window, cx), None);
        let first_focus = first.read(cx).focus_handle.clone();
        window.focus(&first_focus, cx);
        assert_eq!(editor.document.focused_block_entity_id(window, cx), Some(first.entity_id()));
        editor.document.replace_root_range(0..1, Vec::new(), cx);
        assert_eq!(editor.document.focused_block_entity_id(window, cx), None);
        window.blur(cx);
        assert_eq!(editor.document.focused_block_entity_id(window, cx), None);
    }));

}

#[gpui::test]
fn audit_res04_cached_geometry_stores_equal_unvisited_rows_once(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let text = "相同段落\n\n".repeat(4096);
    let (editor, view) = cx.add_window_view(|_, cx|
        Editor::from_markdown_with_chunk_budget(cx, text, None, usize::MAX));
    for _ in 0..3 { redraw(view); }
    editor.read_with(view, |editor, cx| {
        let saved = editor.capture_document_view(&editor.buffer.text(), cx);
        let rows = &saved.row_layout.as_ref().unwrap().rows;
        eprintln!("视图测量记录 {}，逻辑行 {}", rows.len(), rows.iter().map(|row| row.count).sum::<usize>());
        assert!(rows.len() < 128, "保存一个首屏为 4096 个段落保留了 {} 条测量记录", rows.len());
    });
}

#[gpui::test]
fn audit_perf02_row_heights_follow_table_and_inline_image_edits(cx: &mut TestAppContext) {
    init_editor_test_app(cx);
    let text = "正文\n\n| 表头 |\n| --- |\n| 内容 |";
    let (editor, view) = cx.add_window_view(|_, cx| Editor::from_markdown(cx, text.into(), None));
    redraw(view);
    editor.update(view, |editor, cx| {
        let roots = editor.document.root_blocks();
        let paragraph = roots.first().unwrap().clone();
        let table = roots.last().unwrap();
        let table_index = editor
            .document
            .visible_index_for_entity_id(table.entity_id())
            .unwrap();
        assert!(
            editor.document.row_spacing_at(table_index).dynamic_height,
            "表格测高必须进入滚动映射"
        );
        let index = editor
            .document
            .visible_index_for_entity_id(paragraph.entity_id())
            .unwrap();
        for (source, dynamic) in [("![说明](local.png)", true), ("普通段", false)] {
            let version = editor.document.row_meta_version();
            paragraph.update(cx, |block, _| {
                block
                    .record
                    .set_title(crate::components::InlineTextTree::plain(source));
                block.sync_render_cache();
            });
            editor
                .document
                .refresh_row_spacing_for(paragraph.entity_id(), cx);
            assert_eq!(
                editor.document.row_spacing_at(index).dynamic_height,
                dynamic
            );
            assert_ne!(editor.document.row_meta_version(), version);
        }
    });
}
