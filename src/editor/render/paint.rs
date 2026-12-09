use super::{annotation::AnnotationRail, *};
use crate::components::{
    SplitEditorLeft, SplitEditorRight, SplitEditorUp, SplitEditorDown,
    BlockDown, BlockUp, End, FileHistory, FormatDocument, Home, JumpToBottom, JumpToTop, MoveLeft, MoveRight,
    PageDown, PageUp, SelectEnd, SelectHome, SelectLeft, SelectRight,
    WordMoveLeft, WordMoveRight, WordSelectLeft, WordSelectRight,
};
use crate::editor::vim;

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.modal_key_interceptor.is_none() {
            // 辅助浮层的旧键位先于 keymap 派发；Kit 模态中的输入由焦点范围接管。
            let editor = cx.entity().downgrade();
            let window_handle = window.window_handle();
            self.modal_key_interceptor = Some(cx.intercept_keystrokes(
                move |event: &gpui::KeystrokeEvent, window, cx| {
                    if window.window_handle() != window_handle
                        || gpui_kit::base::active_focus_trap(window, cx).is_some()
                    {
                        return;
                    }
                    let keystroke = &event.keystroke;
                    let _ = editor.update(cx, |editor, cx| {
                        let mut consumed = editor.csv_edit_key_down(keystroke, window, cx);
                        consumed = consumed || editor.mermaid_preview_key_down(keystroke, window, cx);
                        consumed = consumed || editor.file_history_key_down(keystroke, cx);
                        if !consumed {
                            consumed = editor.wikilink_completion_key_down(keystroke, cx);
                        }
                        if !consumed {
                            consumed = editor.latex_completion_key_down(keystroke, cx);
                        }
                        if consumed {
                            cx.stop_propagation();
                            return;
                        }
                        // 是否处理按键由「本文档是否有聚焦块」决定；split_active
                        // 只是分屏的显示状态，不能挡住聚焦组的 vim 拦截。
                        // vim 的普通/可视/替换模式吞键：阻断 keymap 派发与 IME 插字。
                        if editor.vim_key_down(keystroke, window, cx) {
                            cx.stop_propagation();
                        }
                    });
                },
            ));
        }

        self.window_handle = Some(window.window_handle());
        if self.editor_settings_subscription.is_none() {
            self.editor_settings_subscription =
                Some(cx.observe_global::<crate::config::EditorSettings>(|editor, cx| {
                    editor.vim_set_enabled(crate::config::EditorSettings::vim(cx).enable, cx);
                    editor.sync_critic_markup_preference(cx);
                }));
        }
        #[cfg(not(test))]
        if self.split_parent.is_none() { self.maybe_check_updates_on_startup(window, cx); }
        if self.system_appearance_subscription.is_none() {
            self.system_appearance_subscription =
                Some(cx.observe_window_appearance(window, |_editor, window, cx| {
                    let appearance = window.appearance();
                    cx.update_global::<ThemeManager, _>(|manager, _cx| {
                        manager.set_system_appearance(appearance)
                    });
                    cx.refresh_windows();
                }));
        }
        if self.split_parent.is_none() { self.install_close_guard(cx, window); }
        self.sync_mermaid_preview_theme(window, cx);
        self.sync_formula_preview_theme(cx);
        if self.split_workspace.is_some() {
            return self.render_split_workspace(window, cx);
        }
        if let Some(binding) = self.active_entity_id.and_then(|id| self.table_cell_binding(id))
            && let Some(runtime) = &binding.table_block.read(cx).table_runtime
            && runtime.rows.len() >= 128 && runtime.pinned_row.replace(binding.position.body_row_index()) != binding.position.body_row_index()
        {
            binding.table_block.update(cx, |_, cx| cx.notify());
        }
        if !self.split_active || self.pdf_is_active() {
            self.pending_focus = None;
        } else if !self.csv_table_is_visible() {
            self.apply_pending_focus(window, cx);
        }
        if !self.pdf_is_active() && !self.csv_table_is_visible() {
            self.apply_pending_scroll_into_view(window, cx);
        }
        // 命令行浮层的失焦收起：它只由 Enter/Esc 清除过，点了正文之后
        // 还挂在底部并继续吃键。
        self.vim_close_cmdline_if_blurred(window, cx);
        self.apply_pending_workspace_search_focus(window, cx);
        self.apply_pending_formula_editor(window, cx);
        if self.vim_enabled {
            vim::command::apply_pending_vim_cmdline(self, window, cx);
        }
        self.refresh_selection_snapshot_if_changed(cx);
        self.sync_pending_save(window, cx);
        self.sync_pending_save_as(window, cx);
        self.sync_pending_workspace_tab_activation(window, cx);
        self.sync_pending_decision_modal(window, cx);
        if self.split_parent.is_none() { self.sync_window_edited_state(window); }

        let layout_theme = cx.global::<ThemeManager>().derived_theme(cx);
        // 字号设置 + 界面缩放（⌘+/⌘-/⌘0）都套在这份派生里；派生不变时直接
        // 复用缓存，不每帧深拷一份约 200 字段的 Theme。
        let theme = self.cached_paint_theme(&layout_theme, cx);
        let strings = cx.global::<I18nManager>().strings_arc();
        let content_area = if self.pdf_is_active() {
            self.render_git_document(cx)
                .unwrap_or_else(|| self.render_pdf_preview(window, cx))
        } else {
            let text = self.render_text_document_content(&layout_theme, &theme, &strings, window, cx);
            self.render_git_document(cx).unwrap_or(text)
        };
        self.render_editor_shell(content_area, &theme, window, cx)
    }
}

impl Editor {
    fn render_text_document_content(
        &mut self,
        layout_theme: &std::sync::Arc<Theme>,
        theme: &Theme,
        strings: &std::sync::Arc<crate::i18n::I18nStrings>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let viewport_bounds = self.scroll_handle.bounds();
        let viewport_size = viewport_bounds.size;
        self.sync_scroll_viewport(viewport_size, cx);
        self.sync_outline_follow_scroll(
            self.scroll_handle.bounds().top(),
            cx,
        );

        let fonts = crate::config::EditorSettings::fonts(cx);
        let body_font_family = if fonts.markdown_family == "theme" {
            &theme.typography.body_font_family
        } else {
            &fonts.markdown_family
        };
        let csv_table = self.csv_table_is_visible();

        let d = &theme.dimensions;
        let editor_padding = d.editor_padding;
        // P4b：键命中时整帧复用行结构计划；未命中（行元数据/折叠/大纲/模式
        // 变化后的第一帧）才做一次全文档扫描。键用行元数据的版本而不是文档修订：
        // 打字只改块内文字时行元数据不动，计划就该照用。
        let rendered_mode = self.view_mode == crate::editor::ViewMode::Rendered;
        // 键含生效字号：⌘±/字号设置只改 theme.typography，行元数据与列宽都不动，
        // 不带它的话缩放后计划照命中、量高沿用旧字号（评审报告维度四建议 10）。
        let effective_text_size = theme.typography.text_size;
        let plan_key = (
            self.document.row_meta_version(),
            self.fold_state_version,
            self.toc_state_version,
            rendered_mode,
            d.block_gap,
            self.document.visible_blocks().len(),
            effective_text_size,
        );
        let same_layout = |plan: &super::RenderedRowPlan| {
            plan.fold_version == plan_key.1
                && plan.toc_version == plan_key.2
                && plan.rendered_mode == rendered_mode
                && plan.block_gap == plan_key.4
                && plan.text_size == plan_key.6
        };
        let cached_plan = self
            .rendered_row_plan
            .as_ref()
            .filter(|plan| {
                same_layout(plan)
                    && plan.row_meta_version == plan_key.0
                    && plan.visible_len == plan_key.5
            })
            .cloned();
        let plan_rebuilt = cached_plan.is_none();
        let mut appended_from = None;
        let rendered_row_plan = match cached_plan {
            Some(plan) => plan,
            None => {
                self.row_plan_rebuilds.set(self.row_plan_rebuilds.get() + 1);
                let plan_started = std::time::Instant::now();
                let can_extend = self.rendered_row_plan.as_ref().is_some_and(|plan| {
                    same_layout(plan) && std::sync::Arc::strong_count(plan) == 1
                        && self.can_extend_rendered_plan(plan)
                });
                let prefix = if can_extend {
                    self.rendered_row_plan.take().and_then(std::sync::Arc::into_inner)
                } else {
                    None
                };
                let kept = match &prefix {
                    Some(prefix) => (prefix.visible_len..plan_key.5)
                        .map(|index| index as u32)
                        .collect(),
                    None => self.apply_heading_fold_filter(cx),
                };
                let suffix = self.build_rendered_row_plan(
                    &kept,
                    plan_key.0,
                    plan_key.1,
                    plan_key.2,
                    rendered_mode,
                    plan_key.4,
                    plan_key.5,
                    plan_key.6,
                    cx,
                );
                let plan = std::sync::Arc::new(if let Some(mut prefix) = prefix {
                    appended_from = Some(prefix.rows.len());
                    prefix.append(suffix);
                    prefix
                } else {
                    suffix
                });
                self.rendered_row_plan = Some(plan.clone());
                self.row_plan_nanos.set(
                    self.row_plan_nanos.get()
                        + plan_started.elapsed().as_nanos().min(u64::MAX as u128) as u64,
                );
                plan
            }
        };
        let rows = &rendered_row_plan.rows;
        // The focused row is always kept mounted so its caret is not blurred; a
        // table cell maps to its containing table block's row. 跳转滚动进行中
        // （pending_scroll_active_block_into_view）时焦点通常已交还查询框，
        // 此刻必须把活动块（滚动目标）也钉在窗口里：否则目标滑出绘制窗口、
        // 边界被丢弃，精确居中失去坐标，估算爬行与之互相拉锯，向上跳回
        // 开头的命中会停在半路。
        let focused_visible_index = self
            .focused_edit_target_entity_id(window, cx)
            .and_then(|id| {
                self.document.visible_index_for_entity_id(id).or_else(|| {
                    self.table_cell_binding(id).and_then(|binding| {
                        self.document
                            .visible_index_for_entity_id(binding.table_block.entity_id())
                    })
                })
            })
            .or_else(|| {
                if !self.pending_scroll_active_block_into_view {
                    return None;
                }
                self.active_entity_id
                    .and_then(|id| self.document.visible_index_for_entity_id(id))
            });
        let focus_mode_active = self.focus_mode
            && self.view_mode == crate::editor::ViewMode::Rendered
            && !self.code_tab_active()
            && self.cross_block_selection.is_none();
        let editor = cx.entity().downgrade();
        let scroll_trigger_padding = (d.block_min_height * 0.75).max(16.0);
        let mut max_scroll_y = f32::from(self.scroll_handle.max_offset().y.max(px(0.0)));
        let viewport_height = f32::from(viewport_bounds.size.height.max(px(1.0)));
        // Extra room below the last block so the lowest line can be scrolled up
        // to the viewport center instead of being pinned to the bottom edge.
        let scroll_beyond_bottom = viewport_height * 0.5;
        let viewport_width = f32::from(viewport_bounds.size.width.max(px(1.0)));

        // 行号视图（代码文件 / 切到源码的文档）：列宽吃满内容盒，不再居中留白。
        // 行号左边的空 = 滚动区左 padding（减半后 12）+ 块壳自身 block_padding_x
        // （12），合计 24——原来 24+12+12=48，留白太大、整小一半。
        let source_view =
            self.code_document || self.view_mode == crate::editor::ViewMode::Source;
        let centered_width = if source_view {
            (viewport_width - d.editor_padding * 1.5).max(1.0)
        } else {
            Self::writing_column_width(viewport_width, &theme.dimensions, cx)
        };
        let mut current_scroll_y = (-f32::from(self.scroll_handle.offset().y)).clamp(0.0, max_scroll_y);

        // Spacing metadata is read on demand instead of pre-collected into a
        // Vec<RenderedRowSpacingInfo> sized to all visible blocks. For long
        // documents this skips a ~tens-of-KB allocation per frame; per-block
        // entity.read_with is a cheap immutable lock + 7-field struct copy.
        // P7：行元数据（起始下标/行距/行首 id/footprint）全部来自计划，
        // 未变更帧零重算。
        let row_starts = &rendered_row_plan.visible_starts;
        let row_top_gaps = &rendered_row_plan.gaps;
        let row_first_ids = &rendered_row_plan.first_ids;
        // The focused row is always kept mounted so its caret is not blurred; a
        // table cell maps to its containing table block's row.
        let focus_row = focused_visible_index.map(|visible_index| {
            row_starts
                .partition_point(|&start| start <= visible_index)
                .saturating_sub(1)
        });

        // A row's first block keys its cached footprint.

        // On a structural edit the row indices no longer match last frame, so the
        // cache refresh below is skipped; its block-keyed entries still hold.
        // P4b：只有计划重建的帧才需要比较（其余帧 id 序列必然一致）。
        let structural_change = plan_rebuilt
            && (rows.len() != self.prev_visible_block_ids.len()
                || rows
                    .iter()
                    .zip(&self.prev_visible_block_ids)
                    .any(|(row, prev)| row.first_id != *prev));
        if let Some(suffix) = appended_from
            .filter(|start| *start == self.prev_visible_block_ids.len())
            .and_then(|start| row_first_ids.get(start..))
        {
            self.prev_visible_block_ids.extend_from_slice(suffix);
        } else if structural_change {
            // 续建只在末尾增加行，原来首屏的挂载起点仍然有效。
            if self.restored_row_start.is_some()
                && !(rows.len() > self.prev_visible_block_ids.len()
                    && rows.iter().zip(&self.prev_visible_block_ids)
                        .all(|(row, previous)| row.first_id == *previous))
            {
                self.restored_row_start = None;
            }
            self.prev_visible_block_ids = rows.iter().map(|row| row.first_id).collect();
        }

        // A footprint only holds for the column AND font size it was measured at. The first
        // frame has no scroll bounds yet, so the column collapses to its 1px
        // floor and every block wraps a character per line; keeping those
        // measurements would leave the document permanently mis-sized.
        let width_changed = self.row_stride_width != Some(centered_width);
        let layout_changed = self.row_stride_theme.as_ref().is_none_or(|previous| !std::sync::Arc::ptr_eq(previous, layout_theme));
        if width_changed || layout_changed {
            self.restored_row_start = None;
            self.row_stride_cache_clears
                .set(self.row_stride_cache_clears.get() + 1);
            self.row_stride_cache.clear();
            self.row_scrollbar_stride_cache.clear();
            rendered_row_plan.fill_strides(d.block_min_height.max(1.0));
            rendered_row_plan.reset_scrollbar_strides(d.block_min_height.max(1.0));
            self.row_stride_width = Some(centered_width);
            self.row_stride_theme = Some(layout_theme.clone());
        }

        // 每行直接量高并计入下一行的上间距；只读相邻行顶点会漏掉挂载区最后一行。
        if !structural_change && !width_changed && !layout_changed {
            if let Some(prev) = self
                .prev_mounted_run
                .filter(|prev| self.mounted_run_is_addressable(*prev))
            {
                for (row, child) in prev.rows().filter(|(row, _)| *row < row_first_ids.len()) {
                    if let Some(bounds) = self.scroll_handle.bounds_for_item(child) {
                        let stride = f32::from(bounds.size.height)
                            + row_top_gaps.get(row + 1).copied().unwrap_or(0.0);
                        if stride > 0.0 && stride.is_finite() {
                            self.row_stride_cache.insert(row_first_ids[row], stride);
                            rendered_row_plan.set_stride(row, stride);
                        }
                    }
                }
            }
        }

        if !csv_table && self.apply_pending_scroll_restore() {
            current_scroll_y = (-f32::from(self.scroll_handle.offset().y)).max(0.0);
            // 首帧的窗口必须覆盖保存的落点，滚动上限由新标签的布局决定。
            max_scroll_y = max_scroll_y.max(current_scroll_y);
        }
        // 换投影交还的阅读位置：紧接着的行窗口要按修正后的偏移选行，否则目标块
        // 落在窗外、这一帧拿不到它的几何。
        if self.apply_pending_view_mode_scroll(cx) {
            current_scroll_y = (-f32::from(self.scroll_handle.offset().y)).max(0.0);
            max_scroll_y = max_scroll_y.max(current_scroll_y);
        }
        let has_overflow = max_scroll_y > 0.5;
        let show_custom_scrollbar = has_overflow
            && (self.scrollbar_drag.is_some()
                || self.scrollbar_hovered
                || Instant::now() <= self.scrollbar_visible_until);

        if let Some(drag) = self.scrollbar_drag {
            let position = Self::scroll_offset_for_thumb_top(
                drag.thumb_top,
                drag.track_height,
                drag.thumb_height,
                drag.max_scroll_y,
            );
            current_scroll_y = self.scrollbar_document_position(position, true);
            let mut offset = self.scroll_handle.offset();
            offset.y = -px(current_scroll_y);
            self.scroll_handle.set_offset(offset);
        }
        let scrollbar_geometry = if let Some(drag) = self.scrollbar_drag {
            crate::editor::ScrollbarGeometry {
                track_height: drag.track_height,
                thumb_height: drag.thumb_height,
                thumb_top: drag.thumb_top,
                max_scroll_y: drag.max_scroll_y,
            }
        } else {
            let mut geometry =
                Self::scrollbar_geometry(viewport_height, max_scroll_y, current_scroll_y);
            let max_position = self.scrollbar_document_position(max_scroll_y, false);
            let position = self.scrollbar_document_position(current_scroll_y, false);
            // 口径取捨：位置按行权重、长度按像素占比，两者刻意不同源。
            // 位置用权重是为了首次滚动时「实测高度替换估算」不让滑块倒退
            // （`first_pass_down_a_long_document_never_moves_the_scrollbar_backwards`）；
            // 长度若也换成权重，视口覆盖的权重跨度会随所在行剧烈变化（滚进长
            // 代码块时变大），滑块反而在向下滚动中缩小、位置倒退。拖动的抓点
            // 换算用的是同一对 (track, thumb_height)，与渲染所见一致。
            let progress = if max_position > 0.0 {
                (position / max_position).clamp(0.0, 1.0)
            } else {
                0.0
            };
            geometry.thumb_top =
                (geometry.track_height - geometry.thumb_height).max(0.0) * progress;
            geometry.max_scroll_y = max_position;
            geometry
        };
        let track_height = scrollbar_geometry.track_height;
        let thumb_height = scrollbar_geometry.thumb_height;
        let thumb_top = scrollbar_geometry.thumb_top;
        let scrollbar_max_position = scrollbar_geometry.max_scroll_y;


        // Bound the cache against block churn, only when it outgrows the live rows.
        if self.row_stride_cache.len() > row_first_ids.len().saturating_mul(2)
            || self.row_scrollbar_stride_cache.len() > row_first_ids.len().saturating_mul(2)
        {
            let live: std::collections::HashSet<EntityId> = row_first_ids.iter().copied().collect();
            self.row_stride_cache.retain(|id, _| live.contains(id));
            self.row_scrollbar_stride_cache.retain(|id, _| live.contains(id));
        }

        // 前缀表只在选窗口这一刻借：这一帧后面还会 set_stride 写回量高，
        // RefCell 的不可变借用抱到函数结束就是一颗借用 panic 地雷。
        let mut render_window = {
            let stride_prefix = rendered_row_plan.stride_prefix();
            // 交还现场把挂载上界钉在交还那一行上。用户（键盘/滚轮）一旦滚到
            // 它上方，再钉着只会让视口上方整段变成 spacer：放开钳制，按正常
            // 窗口挂载。
            if let Some(floor) = self.restored_row_start
                && stride_prefix
                    .nonnegative
                    .offset_at(floor)
                    .is_some_and(|top| current_scroll_y + 0.5 < top)
            {
                self.restored_row_start = None;
            }
            Self::rendered_window_with_row_floor(
                &stride_prefix.nonnegative,
                current_scroll_y,
                viewport_height,
                RENDER_OVERDRAW_PX,
                focus_row,
                self.restored_row_start,
            )
        };
        Self::freeze_focus_island_lead(
            &mut self.focus_island_lead_lock,
            render_window.focus_island.as_mut(),
        );
        let unmeasured = (render_window.run_start..render_window.run_end)
            .chain(render_window.focus_island.map(|island| island.row))
            .any(|row| row_first_ids.get(row).is_some_and(|id| !self.row_stride_cache.contains_key(id)));
        let measured_underfill = !structural_change && !width_changed && !layout_changed
            && self.prev_mounted_run.filter(|run| self.mounted_run_is_addressable(*run))
                .is_some_and(|run| {
                    run.row_end < rows.len() && run.row_end > run.row_start
                        && self.scroll_handle.bounds_for_item(run.child_base + run.row_end - run.row_start - 1)
                            .is_some_and(|bounds| bounds.bottom() + self.scroll_handle.offset().y < viewport_bounds.bottom())
                });
        render_window.needs_fill |= unmeasured || measured_underfill;

        // 冷启动续挂：行高仍被低估时一帧铺不满视口，立刻排下一帧继续补，
        // 而不是把整屏 spacer 留给读者、等到下一次输入才补上。
        if !csv_table && render_window.needs_fill {
            if self.cold_fill_frames < COLD_FILL_MAX_FRAMES {
                self.cold_fill_frames += 1;
                self.schedule_followup_frame(cx);
            } else {
                // 高频帧数到顶不代表放弃：切低频续挂，铺满之前一直补。
                self.schedule_cold_fill_retry(cx);
            }
        } else {
            self.cold_fill_frames = 0;
            self.cold_fill_retry_task = None;
        }

        let island = render_window.focus_island;
        let island_before_run = island.is_some_and(|island| island.row < render_window.run_start);
        // 行自身会补上 mt，因此占位区需补首个被跳过行的间距、扣除后继行的间距。
        // 只扣不补会让全文高度随挂载区边界变化，滚动条也会跟着抖动。
        let spacer_before = |row: usize, height: f32, first_skipped: usize| -> f32 {
            let leading_gap = row_top_gaps.get(first_skipped).copied().unwrap_or(0.0);
            let following_gap = row_top_gaps.get(row).copied().unwrap_or(0.0);
            (height + leading_gap - following_gap).max(0.0)
        };
        let mut block_rows: Vec<AnyElement> =
            Vec::with_capacity(render_window.run_end - render_window.run_start + 4);
        let push_spacer = |rows: &mut Vec<AnyElement>, height: f32| {
            if height > 0.5 {
                rows.push(
                    div()
                        .w_full()
                        .flex_shrink_0()
                        .h(px(height))
                        .into_any_element(),
                );
            }
        };

        // P4b：行元素只在挂载时从计划构建（旧实现在扫描期为所有组行
        // 预构建元素再丢弃，是超大文档的每帧浪费）。
        let show_annotation_bubbles = rendered_mode && self.critic_markup;
        let mut annotation_rail = AnnotationRail::new(!self.modal_is_open() && self.context_menu.is_none());
        let mut observe_annotations = |row: Div, entity: &Entity<Block>| {
            if show_annotation_bubbles {
                annotation_rail.observe_row(row, entity, cx)
            } else {
                row
            }
        };
        let mut build_row_element = |row: usize| -> AnyElement {
            match &rows[row].body {
                RenderedRowBody::Ordinary { entity, .. } => {
                    let index = rows[row].visible_start;
                    let element = div()
                        .w(px(centered_width))
                        .max_w(relative(1.0))
                        .flex_shrink_0()
                        .mt(px(row_top_gaps[row]))
                        .opacity(focus_mode_row_opacity(
                            focus_mode_active,
                            focused_visible_index,
                            index,
                            rows[row].visible_end,
                        ))
                        .child(entity.clone());
                    let element = observe_annotations(element, entity);
                    let element = if rendered_mode {
                        let row_editor = editor.clone();
                        let entity_id = entity.entity_id();
                        element.on_mouse_down(MouseButton::Right, move |event, window, cx| {
                            let _ = row_editor.update(cx, |editor, cx| {
                                editor
                                    .on_block_context_menu_mouse_down(entity_id, event, window, cx);
                            });
                        })
                    } else {
                        element
                    };
                    element.into_any_element()
                }
                RenderedRowBody::Group {
                    callout_variant,
                    members,
                } => {
                    let index = rows[row].visible_start;
                    let group_end = rows[row].visible_end;
                    if let Some(variant) = callout_variant {
                        let mut group_children: Vec<AnyElement> = Vec::new();
                        let mut member_index = 0usize;
                        let mut previous_callout_row: Option<RenderedRowSpacingInfo> = None;
                        while member_index < members.len() {
                            let member = &members[member_index];
                            if let Some(footnote_anchor) = member.spacing.footnote_anchor {
                                let mut footnote_children: Vec<AnyElement> = Vec::new();
                                let mut previous_footnote_row: Option<RenderedRowSpacingInfo> =
                                    None;
                                let footnote_start = member_index;
                                while member_index < members.len()
                                    && members[member_index].spacing.footnote_anchor
                                        == Some(footnote_anchor)
                                {
                                    let inner = &members[member_index];
                                    let row = div()
                                        .w_full()
                                        .flex_shrink_0()
                                        .mt(px(footnote_row_top_gap(
                                            previous_footnote_row,
                                            d.block_gap,
                                        )))
                                        .child(inner.entity.clone());
                                    let row = observe_annotations(row, &inner.entity);
                                    let row = if rendered_mode {
                                        let row_editor = editor.clone();
                                        let entity_id = inner.entity.entity_id();
                                        row.on_mouse_down(
                                            MouseButton::Right,
                                            move |event, window, cx| {
                                                let _ = row_editor.update(cx, |editor, cx| {
                                                    editor.on_block_context_menu_mouse_down(
                                                        entity_id, event, window, cx,
                                                    );
                                                });
                                            },
                                        )
                                    } else {
                                        row
                                    };
                                    footnote_children.push(row.into_any_element());
                                    previous_footnote_row = Some(inner.spacing);
                                    member_index += 1;
                                }

                                group_children.push(
                                    div()
                                        .w_full()
                                        .flex_shrink_0()
                                        .mt(px(callout_row_top_gap(
                                            previous_callout_row,
                                            members[footnote_start].spacing,
                                            d,
                                        )))
                                        .child(footnote_group_shell(
                                            footnote_children,
                                            &theme,
                                            d,
                                        ))
                                        .into_any_element(),
                                );
                                previous_callout_row = Some(members[member_index - 1].spacing);
                                continue;
                            }

                            let row = div()
                                .w_full()
                                .flex_shrink_0()
                                .mt(px(callout_row_top_gap(
                                    previous_callout_row,
                                    member.spacing,
                                    d,
                                )))
                                .child(member.entity.clone());
                            let row = observe_annotations(row, &member.entity);
                            let row = if rendered_mode {
                                let row_editor = editor.clone();
                                let entity_id = member.entity.entity_id();
                                row.on_mouse_down(MouseButton::Right, move |event, window, cx| {
                                    let _ = row_editor.update(cx, |editor, cx| {
                                        editor.on_block_context_menu_mouse_down(
                                            entity_id, event, window, cx,
                                        );
                                    });
                                })
                            } else {
                                row
                            };
                            group_children.push(row.into_any_element());
                            previous_callout_row = Some(member.spacing);
                            member_index += 1;
                        }

                        let (accent, background) = callout_colors(*variant, &theme);
                        div()
                            .w(px(centered_width))
                            .max_w(relative(1.0))
                            .flex_shrink_0()
                            .mt(px(row_top_gaps[row]))
                            .flex()
                            .flex_col()
                            .gap(px(0.0))
                            .px(px(d.callout_padding_x))
                            .py(px(d.callout_padding_y))
                            .rounded(px(d.callout_radius))
                            .border_l(px(d.callout_border_width))
                            .border_color(accent)
                            .bg(background)
                            .opacity(focus_mode_row_opacity(
                                focus_mode_active,
                                focused_visible_index,
                                index,
                                group_end,
                            ))
                            .children(group_children)
                            .into_any_element()
                    } else {
                        let mut group_children: Vec<AnyElement> = Vec::new();
                        let mut previous_footnote_row: Option<RenderedRowSpacingInfo> = None;
                        for member in members {
                            let row = div()
                                .w_full()
                                .flex_shrink_0()
                                .mt(px(footnote_row_top_gap(
                                    previous_footnote_row,
                                    d.block_gap,
                                )))
                                .child(member.entity.clone());
                            let row = observe_annotations(row, &member.entity);
                            let row = if rendered_mode {
                                let row_editor = editor.clone();
                                let entity_id = member.entity.entity_id();
                                row.on_mouse_down(MouseButton::Right, move |event, window, cx| {
                                    let _ = row_editor.update(cx, |editor, cx| {
                                        editor.on_block_context_menu_mouse_down(
                                            entity_id, event, window, cx,
                                        );
                                    });
                                })
                            } else {
                                row
                            };
                            group_children.push(row.into_any_element());
                            previous_footnote_row = Some(member.spacing);
                        }

                        div()
                            .w(px(centered_width))
                            .max_w(relative(1.0))
                            .flex_shrink_0()
                            .mt(px(row_top_gaps[row]))
                            .opacity(focus_mode_row_opacity(
                                focus_mode_active,
                                focused_visible_index,
                                index,
                                group_end,
                            ))
                            .child(footnote_group_shell(group_children, &theme, d))
                            .into_any_element()
                    }
                }
            }
        };
        let mut take_row = |rows: &mut Vec<AnyElement>, row: usize| {
            rows.push(build_row_element(row));
        };

        if csv_table {
            self.prev_mounted_run = None;
        } else {
            let mut island_child = None;
            if let Some(island) = island.filter(|_| island_before_run) {
                push_spacer(&mut block_rows, spacer_before(island.row, island.lead_h, 0));
                island_child = Some((island.row, block_rows.len()));
                take_row(&mut block_rows, island.row);
            }
            push_spacer(
                &mut block_rows,
                spacer_before(render_window.run_start, render_window.top_h, island.filter(|_| island_before_run).map_or(0, |island| island.row + 1)),
            );
            let run_child_base = block_rows.len();
            for row in render_window.run_start..render_window.run_end {
                take_row(&mut block_rows, row);
            }
            if let Some(island) = island.filter(|_| !island_before_run) {
                push_spacer(&mut block_rows, spacer_before(island.row, island.lead_h, render_window.run_end));
                island_child = Some((island.row, block_rows.len()));
                take_row(&mut block_rows, island.row);
            }
            let first_trailing_row = island.filter(|_| !island_before_run).map_or(render_window.run_end, |island| island.row + 1);
            push_spacer(&mut block_rows, render_window.bottom_h + row_top_gaps.get(first_trailing_row).copied().unwrap_or(0.0));
            // 下一帧先核对挂载数，才能按子元素下标把行高读回缓存。
            self.prev_mounted_run = Some(MountedRun {
                row_start: render_window.run_start,
                row_end: render_window.run_end,
                child_base: run_child_base,
                child_count: block_rows.len(),
                focus_island: island_child,
                document_identity: self.buffer.identity(),
                plan_version: (rendered_row_plan.row_meta_version, rendered_row_plan.fold_version,
                    rendered_row_plan.toc_version, rendered_row_plan.visible_len, rendered_row_plan.rendered_mode),
            });
            self.refresh_mounted_search_highlights(cx);
        }

        let scroll_content = div()
            .id("editor-scroll-inner")
            .font(editor_text_font(body_font_family))
            .flex()
            .flex_col()
            .flex_grow(1.0)
            .h_full()
            .items_center()
            // 正文区域（含最后一块下方那片空白）默认就是文字光标：块自己的命中区
            // 只覆盖块内，末尾以下没人设光标，鼠标在那儿会变成箭头。
            // 块级请求在后，链接上的手型仍由块覆盖。
            .cursor(CursorStyle::IBeam)
            .bg(theme.colors.editor_background)
            .overflow_y_scroll()
            .scrollbar_width(px(0.0))
            .track_scroll(&self.scroll_handle)
            .on_hover(cx.listener(Self::on_editor_hover))
            .capture_any_mouse_down(cx.listener(Self::on_editor_capture_mouse_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_editor_mouse_down))
            .on_mouse_move(cx.listener(Self::on_editor_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_editor_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_editor_mouse_up))
            .on_scroll_wheel(cx.listener(Self::on_editor_scroll_wheel))
            // 行号视图左 padding 减半：行号贴窗口左缘。
            .pl(px(if source_view {
                editor_padding * 0.5
            } else {
                editor_padding
            }))
            .pr(px(editor_padding))
            .pt(px(if self.code_tab_active() {
                24.0
            } else if self.typewriter_mode && self.view_mode == crate::editor::ViewMode::Rendered {
                (viewport_height * 0.5).max(52.0)
            } else {
                52.0
            }))
            .pb(px(editor_padding + scroll_trigger_padding + scroll_beyond_bottom))
            .children(block_rows);
        let scroll_content = if self.view_mode == crate::editor::ViewMode::Rendered {
            scroll_content.on_mouse_down(
                MouseButton::Right,
                cx.listener(Self::on_editor_context_menu_mouse_down),
            )
        } else {
            scroll_content
        };

        let content_area = div()
            .id("editor-scroll")
            .debug_selector(|| "editor-scroll".to_string())
            .w_full()
            .h_full()
            .flex_1()
            .min_w(px(0.0))
            .bg(theme.colors.editor_background)
            .relative()
            .child(scroll_content)
            .children(annotation_rail.render(
                px(centered_width),
                px(d.scrollbar_right + d.scrollbar_width),
                body_font_family,
                theme.colors.mark_bg,
                editor.clone(),
            ));

        let content_area = if show_custom_scrollbar {
            let scrollbar_editor = editor.clone();
            let track_origin_y = f32::from(viewport_bounds.origin.y);
            content_area.child(
                div()
                    .id("editor-scrollbar-thumb")
                    .debug_selector(|| "editor-scrollbar-thumb".to_string())
                    .absolute()
                    .occlude()
                    .top(px(thumb_top))
                    .right(px(d.scrollbar_right))
                    .w(px(d.scrollbar_width))
                    .h(px(thumb_height))
                    .rounded(px(999.0))
                    .bg(theme.colors.scrollbar_thumb)
                    .cursor_pointer()
                    .on_hover(cx.listener(Self::on_editor_hover))
                    .on_mouse_down(MouseButton::Left, move |event, _window, cx| {
                        let pointer_offset_y =
                            f32::from(event.position.y) - track_origin_y - thumb_top;
                        let _ = scrollbar_editor.update(cx, |editor, cx| {
                            cx.stop_propagation();
                            editor.start_scrollbar_drag(
                                pointer_offset_y,
                                track_height,
                                thumb_height,
                                scrollbar_max_position,
                                cx,
                            );
                        });
                    })
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |_thumb_bounds, _, window, _| {
                                window.on_mouse_event({
                                    let editor = editor.clone();
                                    move |_event: &MouseUpEvent, phase, _window, cx| {
                                        if !phase.bubble() {
                                            return;
                                        }
                                        let _ = editor.update(cx, |editor, cx| {
                                            editor.end_scrollbar_drag(cx);
                                        });
                                    }
                                });

                                window.on_mouse_event({
                                    let editor = editor.clone();
                                    move |event: &MouseMoveEvent, phase, _window, cx| {
                                        if !phase.bubble() || !event.dragging() {
                                            return;
                                        }

                                        let pointer_y_in_track =
                                            f32::from(event.position.y) - track_origin_y;
                                        let _ = editor.update(cx, |editor, cx| {
                                            editor.update_scrollbar_drag(pointer_y_in_track, cx);
                                        });
                                    }
                                });
                            },
                        )
                        .size_full(),
                    ),
            )
        } else {
            content_area
        };

        if csv_table {
            self.render_csv_table(&strings, window, cx)
        } else {
            content_area
                .children(self.render_html_browser_button(&strings, theme.colors.editor_background, cx))
                .into_any_element()
        }
    }

    fn render_editor_shell(
        &mut self,
        content_area: AnyElement,
        theme: &std::sync::Arc<Theme>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fonts = crate::config::EditorSettings::fonts(cx);
        let strings = cx.global::<I18nManager>().strings_arc();
        if self.split_parent.is_none() { self.sync_window_title(window, &strings); }
        let d = &theme.dimensions;
        // 菜单树一帧一份缓存（get_menus 在平台层深拷整棵树）；macOS 原生
        // 菜单栏下 has_menus 本就不参与行高，直接 false，不再每帧取树。
        let window_menus = self.window_menus(cx);
        let has_menus = window_menus
            .as_ref()
            .is_some_and(|menus| !menus.is_empty());
        let titlebar_height = if self.split_parent.is_some() { 0.0 } else { custom_titlebar_height(window, d) };
        let menu_bar_height = if self.split_parent.is_some() { 0.0 } else {
            in_window_menu_bar_height_for_target_os(std::env::consts::OS, has_menus, d)
        };
        // 浮层叠在正文上而不是顶替它：以前这里直接把 content_area 换成浮层，
        // 背后的文档整块消失（⌘P / ⇧⌘P 一开就是一块灰板）。
        let content_area = if self.quick_open.is_some() {
            let overlay = self.render_quick_open_overlay(window, cx);
            div()
                .relative()
                .w_full()
                .h_full()
                .flex_1()
                .min_w(px(0.0))
                .child(content_area)
                .child(overlay)
                .into_any_element()
        } else if self.command_palette.is_some() {
            let overlay = crate::editor::command_palette::render_command_palette_overlay(self, window, cx);
            div()
                .relative()
                .w_full()
                .h_full()
                .flex_1()
                .min_w(px(0.0))
                .child(content_area)
                .child(overlay)
                .into_any_element()
        } else if self.vim.cmdline.is_some() {
            let overlay =
                vim::command::render_vim_cmdline_overlay(self, window, cx);
            div()
                .relative()
                .w_full()
                .h_full()
                .flex_1()
                .min_w(px(0.0))
                .child(content_area)
                .child(overlay)
                .into_any_element()
        } else {
            content_area
        };
        // A tab whose file the text editor can't preview replaces the whole
        // content area with a centered notice, VS Code style.
        let content_area = if self.git_review_is_active() {
            content_area
        } else if self.show_welcome {
            self.render_welcome_page(&theme, &strings, window, cx)
        } else if self.image_preview.is_some()
            && self.quick_open.is_none()
            && self.command_palette.is_none()
            && self.vim.cmdline.is_none()
        {
            self.render_image_file_preview(&theme, &strings, cx)
        } else if let Some(path) = self.unsupported_preview_path.as_ref() {
            let file_name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string_lossy().into_owned());
            div()
                .id("unsupported-preview")
                .w_full()
                .h_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .text_color(theme.colors.dialog_muted)
                .child(
                    div()
                        .w(px(44.0))
                        .h(px(44.0))
                        .rounded(px(22.0))
                        .border_1()
                        .border_color(theme.colors.dialog_border)
                        .bg(theme.colors.dialog_secondary_button_bg)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(theme.typography.ui_text_size(26.0)))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.colors.dialog_muted)
                        .child("!"),
                )
                .child(
                    div()
                        .text_size(px(theme.typography.ui_text_size(16.0)))
                        .text_color(theme.colors.text_default)
                        .child(file_name),
                )
                .child(
                    div()
                        .text_size(px(theme.typography.ui_text_size(16.0 * 0.9)))
                        .child(strings.workspace_preview_unavailable_message.clone()),
                )
                .children(self.unsupported_preview_detail.as_ref().map(|detail| {
                    div()
                        .px(px(12.0))
                        .text_size(px(theme.typography.ui_text_size(16.0 * 0.8)))
                        .text_color(theme.colors.dialog_muted)
                        .text_align(TextAlign::Center)
                        .child(detail.clone())
                }))
                .into_any_element()
        } else {
            content_area
        };
        let document_tabs = if self.split_parent.is_none() { self.render_document_tabs(&theme, window, cx) } else { None };
        // Document tabs live inside the custom titlebar when it is visible;
        // without one (macOS fullscreen, server-side decorations) they fall
        // back to a standalone row above the editor column.
        let (titlebar_tabs, column_tabs) = if titlebar_height > 0.0 {
            (document_tabs, None)
        } else {
            (None, document_tabs)
        };
        let column_id = cx.entity_id();
        let content_area = div()
            .id("editor-column")
            .debug_selector(move || format!("editor-column-{column_id:?}"))
            .w_full()
            .h_full()
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .children(column_tabs.map(|tabs| {
                div()
                    .id("document-tabs-fallback")
                    .debug_selector(|| "document-tabs-fallback".into())
                    .w_full()
                    .h(px(36.0))
                    .flex_shrink_0()
                    .flex()
                    .bg(theme.colors.dialog_surface)
                    .border_b(px(theme.dimensions.dialog_border_width))
                    .border_color(theme.colors.dialog_border)
                    .child(tabs)
                    .into_any_element()
            }))
            .child(div().flex_1().min_h(px(0.0)).w_full().relative()
                .child(content_area).child(self.render_split_drop_targets(&theme, cx)))
            .into_any_element();
        let content_area = if self.source_mode_fallback_required && !self.code_tab_active() {
            div()
                .id("source-mode-fallback-container")
                .w_full()
                .h_full()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .child(
                    div()
                        .id("source-mode-fallback-notice")
                        .w_full()
                        .flex_shrink_0()
                        .px(px(16.0))
                        .py(px(9.0))
                        .border_b(px(1.0))
                        .border_color(theme.colors.callout_warning_border)
                        .bg(theme.colors.callout_warning_bg)
                        .text_size(px(theme.typography.ui_text_size(16.0 * 0.82)))
                        .text_color(theme.colors.text_default)
                        .child(strings.source_mode_fallback_message.clone()),
                )
                .child(div().w_full().flex_1().min_h(px(0.0)).child(content_area))
                .into_any_element()
        } else {
            content_area
        };

        let base = div()
            .key_context("VeloraEditor")
            .w_full()
            .h_full()
            .flex()
            .flex_col()
            .relative()
            .bg(theme.colors.editor_background)
            .font(editor_text_font(&fonts.ui_family))
            .text_size(px(theme.typography.dialog_body_size))
            .capture_action(cx.listener(Self::on_copy_capture))
            .on_action(cx.listener(Self::on_registered_menu_action::<SplitEditorLeft>))
            .on_action(cx.listener(Self::on_registered_menu_action::<SplitEditorRight>))
            .on_action(cx.listener(Self::on_registered_menu_action::<SplitEditorUp>))
            .on_action(cx.listener(Self::on_registered_menu_action::<SplitEditorDown>))
            .on_action(cx.listener(Self::on_registered_menu_action::<crate::components::ToggleReadingMode>))
            .on_action(cx.listener(Self::on_registered_menu_action::<FormatDocument>))
            .on_action(cx.listener(Self::on_registered_menu_action::<FileHistory>))
            .on_action(cx.listener(Self::on_registered_menu_action::<crate::components::GitReview>))
            .capture_action(cx.listener(Self::on_cursor_motion_capture::<MoveLeft>))
            .capture_action(cx.listener(Self::on_cursor_motion_capture::<MoveRight>))
            .capture_action(cx.listener(Self::on_cursor_motion_capture::<WordMoveLeft>))
            .capture_action(cx.listener(Self::on_cursor_motion_capture::<WordMoveRight>))
            .capture_action(cx.listener(Self::on_cursor_motion_capture::<Home>))
            .capture_action(cx.listener(Self::on_cursor_motion_capture::<End>))
            .capture_action(cx.listener(Self::on_cursor_motion_capture::<BlockUp>))
            .capture_action(cx.listener(Self::on_cursor_motion_capture::<BlockDown>))
            .capture_action(cx.listener(Self::on_cursor_motion_capture::<PageUp>))
            .capture_action(cx.listener(Self::on_cursor_motion_capture::<PageDown>))
            .capture_action(cx.listener(Self::on_cursor_motion_capture::<JumpToTop>))
            .capture_action(cx.listener(Self::on_cursor_motion_capture::<JumpToBottom>))
            .capture_action(cx.listener(Self::on_cursor_motion_capture::<SelectLeft>))
            .capture_action(cx.listener(Self::on_cursor_motion_capture::<SelectRight>))
            .capture_action(cx.listener(Self::on_cursor_motion_capture::<WordSelectLeft>))
            .capture_action(cx.listener(Self::on_cursor_motion_capture::<WordSelectRight>))
            .capture_action(cx.listener(Self::on_cursor_motion_capture::<SelectHome>))
            .capture_action(cx.listener(Self::on_cursor_motion_capture::<SelectEnd>))
            .capture_action(cx.listener(Self::on_cut_capture))
            .capture_action(cx.listener(Self::on_table_paste_capture))
            .capture_action(cx.listener(Self::on_paste_as_plain_text_capture))
            .capture_action(cx.listener(Self::on_delete_capture))
            .capture_action(cx.listener(Self::on_delete_back_capture))
            .capture_action(cx.listener(Self::on_bold_capture))
            .capture_action(cx.listener(Self::on_italic_capture))
            .capture_action(cx.listener(Self::on_underline_capture))
            .capture_action(cx.listener(Self::on_strikethrough_capture))
            .capture_action(cx.listener(Self::on_highlight_capture))
            .capture_action(cx.listener(Self::on_code_capture))
            .capture_action(cx.listener(Self::on_superscript_capture))
            .capture_action(cx.listener(Self::on_subscript_capture))
            .capture_action(cx.listener(Self::on_clear_format_capture))
            .capture_action(cx.listener(Self::on_link_selection_capture))
            .capture_action(cx.listener(Self::on_add_annotation))
            .capture_action(cx.listener(Self::on_insert_image_capture))
            .capture_action(cx.listener(Self::on_heading1_capture))
            .capture_action(cx.listener(Self::on_heading2_capture))
            .capture_action(cx.listener(Self::on_heading3_capture))
            .capture_action(cx.listener(Self::on_heading4_capture))
            .capture_action(cx.listener(Self::on_heading5_capture))
            .capture_action(cx.listener(Self::on_heading6_capture))
            .capture_action(cx.listener(Self::on_paragraph_text_capture))
            .capture_action(cx.listener(Self::on_quote_block_capture))
            .capture_action(cx.listener(Self::on_bullet_list_block_capture))
            .capture_action(cx.listener(Self::on_numbered_list_block_capture))
            .capture_action(cx.listener(Self::on_code_fence_block_capture))
            .capture_action(cx.listener(Self::on_insert_math_block_action))
            .capture_action(cx.listener(Self::on_insert_table_action))
            .capture_key_down(cx.listener(Self::on_editor_key_down_capture))
            .can_drop(|dragged, _window, _cx| dragged.is::<ExternalPaths>())
            .on_drop::<ExternalPaths>(cx.listener(Self::on_external_paths_drop))
            .on_action(cx.listener(Self::on_undo))
            .on_action(cx.listener(Self::on_redo))
            .on_action(cx.listener(Self::on_save_document))
            .on_action(cx.listener(Self::on_file_history_action))
            .on_action(cx.listener(Self::on_save_document_as))
            .on_action(cx.listener(Self::on_export_html))
            .on_action(cx.listener(Self::on_export_pdf))
            .on_action(cx.listener(Self::on_export_png))
            .on_action(cx.listener(Self::on_quit_application))
            .on_action(cx.listener(Self::on_close_window))
            .on_action(cx.listener(Self::on_close_tab_action))
            .on_action(cx.listener(Self::on_toggle_view_mode_action))
            .on_action(cx.listener(Self::on_select_document_action))
            .on_action(cx.listener(Self::on_find_in_document))
            .on_action(cx.listener(Self::on_find_next_match))
            .on_action(cx.listener(Self::on_find_previous_match))
            .on_action(cx.listener(Self::on_toggle_workspace_action))
            .on_action(cx.listener(Self::on_new_document))
            .on_action(cx.listener(Self::on_select_tab_index))
            .on_action(cx.listener(Self::on_quick_open_action))
            .on_action(cx.listener(Self::on_open_command_palette))
            .on_action(cx.listener(Self::on_cursor_history_back))
            .on_action(cx.listener(Self::on_cursor_history_forward))
            .on_action(cx.listener(Self::on_copy_as_plain_text))
            .on_action(cx.listener(Self::on_copy_as_markdown))
            .on_action(cx.listener(Self::on_zoom_in))
            .on_action(cx.listener(Self::on_zoom_out))
            .on_action(cx.listener(Self::on_zoom_reset))
            .on_action(cx.listener(Self::on_page_up))
            .on_action(cx.listener(Self::on_page_down))
            .on_action(cx.listener(Self::on_jump_to_top))
            .on_action(cx.listener(Self::on_jump_to_bottom))
            .on_action(cx.listener(Self::on_dismiss_transient_ui))
            .on_action(cx.listener(Self::on_install_cli_tool))
            .on_action(cx.listener(Self::on_uninstall_cli_tool));
        // 菜单树按 install_menus 的代数缓存：get_menus 在平台层深拷整棵树
        // （Windows 上含「打开最近」的完整路径），树只在 install_menus 时变。
        // 两个渲染器（菜单栏行 / 汉堡竖列）与行高判定共用同一份 Rc。
        let menus = window_menus.filter(|menus| !menus.is_empty());
        let menu_metrics = menus
            .as_ref()
            .map(|menus| self.window_menu_metrics(cx, menus, d));
        let menu_labels: &[SharedString] = menu_metrics
            .as_ref()
            .map(|metrics| metrics.labels.as_slice())
            .unwrap_or(&[]);
        // Windows：一级菜单入口是标题栏左侧的汉堡按钮，不再单占一行。
        let hamburger_menu = (supports_hamburger_menu() && menus.is_some())
            .then(|| self.render_hamburger_menu_button(&theme, cx));
        let titlebar = if self.split_parent.is_none() { render_custom_titlebar(
            "editor-titlebar",
            format!("Velora - {}", self.workspace_breadcrumb()).into(),
            hamburger_menu,
            titlebar_tabs,
            &theme,
            window,
            cx,
            Self::on_titlebar_close,
        ) } else { None };
        let base = if let Some(titlebar) = titlebar {
            base.child(titlebar)
        } else {
            base
        };
        let base = if supports_menu_bar_row() {
            if let Some(menu_bar) = self.render_in_window_menu_bar(
                &theme,
                cx,
                menus.as_deref().map(|menus| menus.as_slice()),
                menu_metrics.as_deref(),
                titlebar_height,
            ) {
                base.child(menu_bar)
            } else {
                base
            }
        } else {
            base
        };
        let workspace_width =
            self.current_workspace_panel_width(window, cx);
        let workspace_panel = if self.split_parent.is_none() {
            self.render_workspace_panel(&theme, &strings, window, cx)
        } else { None };
        let main_content = self.render_workspace_layout(content_area, workspace_panel, workspace_width, window, cx);
        let base = base.child(div().flex_1().min_h_0().flex().flex_col()
            .pt(px(titlebar_height + menu_bar_height)).child(main_content));
        let status_bar = if self.split_parent.is_none() { self.render_status_bar(&theme, &strings, window, cx) } else { None };
        let base = if let Some(status_bar) = status_bar {
            base.child(status_bar)
        } else {
            base
        };
        let base = if let Some(hamburger_list) = menus.as_deref().map(|menus| menus.as_slice()).and_then(|menus| {
            self.render_hamburger_menu_panel(&theme, cx, menus, titlebar_height)
        }) {
            base.child(hamburger_list)
        } else {
            base
        };
        let base = if let Some(open_index) = self.menu_bar_open {
            let dimensions = &theme.dimensions;
            let origin = if self.hamburger_menu_open && supports_hamburger_menu() {
                let list_width = menu_metrics
                    .as_ref()
                    .map(|metrics| metrics.hamburger_list_width)
                    .unwrap_or(0.0);
                hamburger_menu_item_panel_origin(
                    open_index,
                    titlebar_height,
                    list_width,
                    dimensions,
                )
            } else {
                MenuPanelOrigin {
                    panel_left: menu_panel_left(open_index, menu_labels, dimensions),
                    panel_top: titlebar_height,
                }
            };
            if let Some(menu_panel) = self.render_in_window_menu_panel(
                &theme,
                cx,
                menus.as_deref().map(|menus| menus.as_slice()),
                origin,
                f32::from(window.viewport_size().height.max(px(1.0))),
            ) {
                base.child(menu_panel)
            } else {
                base
            }
        } else {
            base
        };
        self.dismiss_context_menus_for_modal(window, cx);
        let base = if let Some(toolbar) = self.render_selection_toolbar(&theme, window, cx) {
            base.child(self.pane_overlay(toolbar.into_any_element(), window))
        } else {
            base
        };
        let base = if let Some(context_menu) =
            self.render_context_menu_overlay(&theme, window, cx)
        {
            base.child(self.pane_overlay(context_menu.into_any_element(), window))
        } else {
            base
        };
        let base =
            if let Some(menu) = self.render_workspace_context_menu_overlay(&theme, window, cx) {
                base.child(self.pane_overlay(menu.into_any_element(), window))
            } else {
                base
            };
        let base = if let Some(menu) = self.render_tab_context_menu_overlay(&theme, window, cx) {
            base.child(self.pane_overlay(menu.into_any_element(), window))
        } else {
            base
        };
        let base = if let Some(table_dialog) = self.render_table_insert_dialog_overlay(&theme, cx) {
            base.child(self.pane_overlay(table_dialog.into_any_element(), window))
        } else {
            base
        };
        let base = if self.wikilink_completion_is_open()
            && let Some(completion) = self.render_wikilink_completion_overlay(&theme, window, cx)
        {
            base.child(self.pane_overlay(completion.into_any_element(), window))
        } else {
            base
        };
        let base = if self.latex_completion_is_open()
            && let Some(completion) = self.render_latex_completion_overlay(&theme, window, cx)
        {
            base.child(self.pane_overlay(completion.into_any_element(), window))
        } else {
            base
        };
        let base = if self.formula_editor.is_some()
            && let Some(panel) = self.render_formula_editor_overlay(&theme, &strings, window, cx)
        {
            base.child(self.pane_overlay(panel.into_any_element(), window))
        } else {
            base
        };
        let base = if self.file_history_is_open()
            && let Some(overlay) = self.render_file_history_overlay(&theme, &strings, window, cx)
        {
            base.child(self.pane_overlay(overlay.into_any_element(), window))
        } else {
            base
        };
        let base = if let Some(notification) = self.render_update_notification(&theme, &strings, window, cx) {
            base.child(self.pane_overlay(notification.into_any_element(), window))
        } else { base };
        let base = if let Some(preview) = self.render_mermaid_preview_overlay(&theme, window, cx) {
            base.child(self.pane_overlay(preview.into_any_element(), window))
        } else { base };
        let base = if self.modal_is_open() {
            let overlay = self.render_modal_overlay(&theme, cx).map(IntoElement::into_any_element);
            match overlay {
                Some(overlay) => base.child(self.pane_overlay(overlay, window)),
                None => base,
            }
        } else {
            base
        };
        base.into_any_element()
    }
}
