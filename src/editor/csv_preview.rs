use std::path::Path;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Context, CursorStyle, Entity, FocusHandle, Focusable,
    HitboxBehavior, InteractiveElement, IntoElement, KeyDownEvent, Keystroke, MouseButton,
    ParentElement, Pixels, ScrollWheelEvent, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Task, WeakEntity, Window, canvas, div, point, px, relative,
};
use gpui_kit::component::{
    ActiveTheme as _, Size,
    input::{InputEvent, Textarea, TextareaState},
    scroll::{Scrollbar, ScrollbarHandle, ScrollbarMode},
    table::{Column, DataTable, TableDelegate, TableEvent, TableState},
    tooltip::Tooltip,
};

use crate::components::UndoCaptureKind;
use crate::i18n::{I18nManager, I18nStrings};

use super::{Editor, UndoSelectionSnapshot, buffer::BufferChange};

mod records;
use records::{CsvCell, CsvRows};
#[cfg(test)]
mod tests;

pub(super) fn is_csv_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("csv"))
}

pub(super) struct CsvPreview {
    key: (u64, u64),
    focus: FocusHandle,
    task: Option<Task<()>>,
    parsed: Option<CsvRows>,
    table: Option<Entity<TableState<CsvTable>>>,
    editing: Option<CsvCellEdit>,
    _table_subscription: Option<Subscription>,
}

#[derive(Clone)]
struct CsvCellInput {
    cell: CsvCell,
    input: Entity<TextareaState>,
}

struct CsvCellEdit {
    control: CsvCellInput,
    key: (u64, u64),
    _subscription: Subscription,
}

struct CsvTable {
    editor: WeakEntity<Editor>,
    records: CsvRows,
    widths: Vec<Pixels>,
    editing: Option<CsvCellInput>,
}

impl CsvTable {
    fn new(records: CsvRows, editor: WeakEntity<Editor>, window: &Window) -> Self {
        let mut table = Self {
            editor,
            records,
            widths: Vec::new(),
            editing: None,
        };
        table.measure_columns(window);
        table
    }

    fn measure_columns(&mut self, window: &Window) {
        let mut widths = vec![7.5_f32; self.records.columns];
        for row in std::iter::once(&self.records.header).chain(self.records.rows.iter().take(80)) {
            for (width, value) in widths.iter_mut().zip(row.iter()) {
                let first_line = value.split('\n').next().unwrap_or_default();
                let ems = first_line
                    .chars()
                    .take(48)
                    .map(|character| if character.is_ascii() { 0.56 } else { 1.0 })
                    .sum::<f32>();
                let marker = if first_line.len() < value.len() {
                    1.5
                } else {
                    0.0
                };
                *width = width.max((ems + marker + 2.0).min(28.0));
            }
        }
        self.widths = widths
            .into_iter()
            .map(|width| window.rem_size() * width)
            .collect();
    }

    fn cell(&self, cell: CsvCell) -> AnyElement {
        let value = self.records.value(cell).unwrap_or_default();
        let mut element = div()
            .id(("csv-field", cell.column))
            .w_full()
            .cursor(CursorStyle::IBeam)
            .debug_selector(move || {
                if cell.record == 0 {
                    format!("csv-header-{}", cell.column)
                } else {
                    format!("csv-cell-{}-{}", cell.record - 1, cell.column)
                }
            });
        if let Some(edit) = self.editing.as_ref().filter(|edit| edit.cell == cell) {
            return element
                .child(
                    Textarea::new(&edit.input)
                        .appearance(false)
                        .h(relative(1.0)),
                )
                .into_any_element();
        }
        if cell.record == 0 {
            let editor = self.editor.clone();
            element = element.on_mouse_down(MouseButton::Left, move |event, window, cx| {
                if event.click_count == 2 {
                    if let Err(error) =
                        editor.update(cx, |editor, cx| editor.edit_csv_cell(cell, window, cx))
                    {
                        eprintln!("打开 CSV 表头编辑失败：{error}");
                    }
                }
            });
        }
        let (first_line, continued) = value
            .split_once('\n')
            .map_or((value, false), |(line, _)| (line, true));
        let full_text: SharedString = value.to_owned().into();
        element
            .flex()
            .items_center()
            .gap_1()
            .child(
                div()
                    .min_w_0()
                    .flex_shrink_1()
                    .truncate()
                    .debug_selector(move || {
                        format!("csv-cell-text-{}-{}", cell.record, cell.column)
                    })
                    .child(SharedString::from(first_line.to_owned())),
            )
            .when(continued, |field| {
                field.child(
                    div()
                        .flex_shrink_0()
                        .debug_selector(move || {
                            format!("csv-newline-{}-{}", cell.record, cell.column)
                        })
                        .child("↵"),
                )
            })
            .when(!full_text.is_empty(), |field| {
                field.tooltip(move |window, cx| Tooltip::new(full_text.clone()).build(window, cx))
            })
            .into_any_element()
    }
}

impl TableDelegate for CsvTable {
    fn columns_count(&self, _cx: &App) -> usize {
        self.records.columns
    }

    fn rows_count(&self, _cx: &App) -> usize {
        self.records.rows.len()
    }

    fn column(&self, column: usize, _cx: &App) -> Column {
        Column::new(
            column.to_string(),
            self.records
                .header
                .get(column)
                .unwrap_or_default()
                .to_owned(),
        )
        .width(self.widths.get(column).copied().unwrap_or(px(120.0)))
    }

    fn render_th(
        &mut self,
        column: usize,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        self.cell(CsvCell { record: 0, column })
    }

    fn render_td(
        &mut self,
        row: usize,
        column: usize,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        self.cell(CsvCell {
            record: row + 1,
            column,
        })
    }

    fn render_empty(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div()
    }

    fn render_last_empty_col(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div()
    }
}

fn shift_scroll(scroll: impl ScrollbarHandle) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            let line_height = window.line_height();
            let view = window.current_view();
            // 先接住 Shift 滚轮，否则表格内部的纵向滚动会抢走同一个事件。
            window.on_mouse_event(move |event: &ScrollWheelEvent, phase, window, cx| {
                if !phase.capture()
                    || !event.modifiers.shift
                    || !hitbox.id.should_handle_scroll(window)
                {
                    return;
                }
                let delta = event.delta.pixel_delta(line_height);
                if delta.x != px(0.0) || delta.y == px(0.0) {
                    return;
                }
                let max_offset = (scroll.content_size().width
                    - scroll.viewport_bounds().size.width)
                    .max(px(0.0));
                let offset = scroll.offset();
                let next = (offset.x + delta.y).clamp(-max_offset, px(0.0));
                if next != offset.x {
                    scroll.set_offset(point(next, offset.y));
                    cx.notify(view);
                }
                cx.stop_propagation();
            });
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

impl Editor {
    pub(super) fn is_csv_document(&self) -> bool {
        self.code_document
            && self
                .file_path
                .as_deref()
                .or(self.recovery_source_path.as_deref())
                .is_some_and(is_csv_path)
    }

    pub(super) fn csv_table_is_visible(&self) -> bool {
        self.csv_table_visible && self.is_csv_document()
    }

    pub(super) fn set_csv_table_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.csv_table_is_visible() == visible {
            return;
        }
        self.commit_csv_cell(cx);
        self.finish_ime_composition(cx);
        self.end_block_pointer_selection_sessions(cx);
        self.csv_table_visible = visible;
        self.dismiss_contextual_overlays(cx);
        self.pending_focus = self
            .active_entity_id
            .or_else(|| self.document.first_root().map(Entity::entity_id));
        cx.notify();
    }

    fn csv_key(&self) -> (u64, u64) {
        (self.buffer.identity(), self.buffer.revision())
    }

    fn edit_csv_cell(&mut self, cell: CsvCell, window: &mut Window, cx: &mut Context<Self>) {
        if self.reading_mode.get() || !self.csv_table_is_visible() {
            return;
        }
        let key = self.csv_key();
        let Some(preview) = self.csv_preview.as_mut().filter(|preview| {
            preview.key == key
                && preview.task.is_none()
                && preview.parsed.is_none()
                && preview.editing.is_none()
        }) else {
            return;
        };
        let Some(table) = preview.table.clone() else {
            return;
        };
        let Some(value) = table
            .read(cx)
            .delegate()
            .records
            .value(cell)
            .map(str::to_owned)
        else {
            return;
        };
        let selection = 0..value.len();
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(1)
                .submit_on_enter(true)
                .default_value(value)
        });
        input.update(cx, |input, cx| input.set_selected_range(selection, cx));
        let subscription = cx.subscribe_in(
            &input,
            window,
            |editor, input, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Blur)
                    && editor
                        .csv_preview
                        .as_ref()
                        .and_then(|preview| preview.editing.as_ref())
                        .is_some_and(|edit| edit.control.input == *input)
                {
                    editor.commit_csv_cell(cx);
                }
            },
        );
        let control = CsvCellInput {
            cell,
            input: input.clone(),
        };
        preview.editing = Some(CsvCellEdit {
            control: control.clone(),
            key,
            _subscription: subscription,
        });
        table.update(cx, |table, cx| {
            table.delegate_mut().editing = Some(control);
            cx.notify();
        });
        input.read(cx).focus_handle(cx).focus(window, cx);
    }

    fn take_csv_edit(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<(CsvCellEdit, Entity<TableState<CsvTable>>)> {
        let preview = self.csv_preview.as_mut()?;
        let table = preview.table.clone()?;
        let edit = preview.editing.take()?;
        table.update(cx, |table, cx| {
            table.delegate_mut().editing = None;
            cx.notify();
        });
        Some((edit, table))
    }

    pub(super) fn commit_csv_cell(&mut self, cx: &mut Context<Self>) {
        let Some((edit, table)) = self.take_csv_edit(cx) else {
            return;
        };
        let value = edit.control.input.read(cx).value();
        if self.reading_mode.get() {
            return;
        }
        let cell = edit.control.cell;
        let records = &table.read(cx).delegate().records;
        if records.value(cell) == Some(value.as_str()) {
            return;
        }
        let change = records
            .record_span(cell)
            .filter(|_| edit.key == self.csv_key())
            .map(|span| {
                records
                    .replace_cell(cell, &self.buffer.slice(span.clone()), &value)
                    .map(|(relative, replacement)| {
                        (
                            span.start + relative.start..span.start + relative.end,
                            replacement,
                        )
                    })
            });
        let (range, replacement) = match change {
            Some(Ok(change)) => change,
            failure => {
                let strings = cx.global::<I18nManager>().strings();
                let title = strings.csv_cell_edit_error.clone();
                let detail = match failure {
                    Some(Err(error)) => error.to_string(),
                    _ => strings.csv_cell_changed.clone(),
                };
                self.show_message_modal(title, detail, cx);
                return;
            }
        };
        self.prepare_undo_capture(UndoCaptureKind::NonCoalescible, cx);
        self.clear_cross_block_selection(cx);
        let applied = self.buffer.edit(range.clone(), &replacement);
        let caret = applied.new_range.end;
        let change = BufferChange {
            old_range: range,
            new_len: replacement.len(),
            revision: self.buffer.revision(),
            origin: self.buffer.shared_writer_id(),
            newline_delta: replacement.bytes().filter(|byte| *byte == b'\n').count() as i64
                - applied
                    .removed
                    .bytes()
                    .filter(|byte| *byte == b'\n')
                    .count() as i64,
        };
        self.record_buffer_edit(applied);
        if self.document.pending_source().is_some()
            || !self.reproject_buffer_changes_regionally(&[change], false, cx)
        {
            self.rebuild_document_from_buffer(cx);
        }
        self.apply_selection_snapshot_in_current_mode(
            &UndoSelectionSnapshot {
                range: caret..caret,
                reversed: false,
            },
            cx,
        );
        // 仍在表格中，源码光标只用于交还现场。
        self.pending_focus = None;
        self.mark_dirty_written_back(cx);
        self.finalize_pending_undo_capture(cx);
        cx.notify();
    }

    pub(super) fn cancel_csv_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let editing_focused = self
            .csv_preview
            .as_ref()
            .and_then(|preview| preview.editing.as_ref())
            .is_some_and(|edit| {
                edit.control
                    .input
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window)
            });
        if !editing_focused {
            return false;
        }
        let Some((_, table)) = self.take_csv_edit(cx) else {
            return false;
        };
        table.focus_handle(cx).focus(window, cx);
        true
    }

    pub(super) fn csv_edit_key_down(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(keystroke.key.as_str(), "enter" | "escape")
            || keystroke.modifiers != gpui::Modifiers::none()
        {
            return false;
        }
        let Some(preview) = self.csv_preview.as_ref() else {
            return false;
        };
        let Some(edit) = &preview.editing else {
            return false;
        };
        let input = edit.control.input.clone();
        if !input.read(cx).focus_handle(cx).is_focused(window)
            || input.update(cx, |input, cx| {
                gpui::EntityInputHandler::marked_text_range(input, window, cx).is_some()
            })
        {
            return false;
        }
        if keystroke.key == "escape" {
            return self.cancel_csv_edit(window, cx);
        }
        // 提交时消费原始 Return，避免平台输入处理器再把它作为换行插入。
        let focus = preview.table.as_ref().map(|table| table.focus_handle(cx));
        self.commit_csv_cell(cx);
        if let Some(focus) = focus {
            focus.focus(window, cx);
        }
        true
    }

    fn csv_table_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(preview) = self.csv_preview.as_ref() else {
            return;
        };
        let Some(table) = preview.table.clone() else {
            return;
        };
        if matches!(event.keystroke.key.as_str(), "f2" | "enter")
            && preview.editing.is_none()
            && table.focus_handle(cx).is_focused(window)
        {
            let state = table.read(cx);
            let selected = state
                .selected_cell()
                .map(|(row, column)| CsvCell {
                    record: row + 1,
                    column,
                })
                .or_else(|| {
                    state
                        .selected_col()
                        .map(|column| CsvCell { record: 0, column })
                });
            if let Some(cell) = selected {
                self.edit_csv_cell(cell, window, cx);
                cx.stop_propagation();
            }
        }
    }

    pub(super) fn render_csv_table(
        &mut self,
        strings: &I18nStrings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.prepare_csv_preview(cx);
        let Some(preview) = self.csv_preview.as_mut() else {
            return div().into_any_element();
        };
        if let Some(records) = preview.parsed.take() {
            if let Some(table) = &preview.table {
                table.update(cx, |table, cx| {
                    let delegate = table.delegate_mut();
                    let columns_changed = records.columns != delegate.records.columns;
                    delegate.records = records;
                    if columns_changed {
                        delegate.measure_columns(window);
                        table.refresh(cx);
                    } else {
                        cx.notify();
                    }
                });
            } else {
                let editor = cx.entity().downgrade();
                let delegate = CsvTable::new(records, editor, window);
                let table = cx.new(|cx| {
                    TableState::new(delegate, window, cx)
                        .sortable(false)
                        .col_movable(false)
                        .cell_selectable(true)
                        .row_header(false)
                        .row_selectable(false)
                });
                preview._table_subscription = Some(cx.subscribe_in(
                    &table,
                    window,
                    |editor, _, event: &TableEvent, window, cx| {
                        if let TableEvent::DoubleClickedCell(row, column) = *event {
                            editor.edit_csv_cell(
                                CsvCell {
                                    record: row + 1,
                                    column,
                                },
                                window,
                                cx,
                            );
                        }
                    },
                ));
                preview.table = Some(table);
            }
        }
        let focus = preview.focus.clone();
        let table = preview.table.as_ref().and_then(|table| {
            let state = table.read(cx);
            let delegate = state.delegate();
            (delegate.records.columns > 0).then(|| {
                let width = delegate
                    .widths
                    .iter()
                    .copied()
                    .fold(px(2.0), |total, width| total + width);
                let height = Size::Medium.table_row_height()
                    * (delegate.records.rows.len() + 1) as f32
                    + px(2.0);
                (
                    table.clone(),
                    state.horizontal_scroll_handle.clone(),
                    width,
                    height,
                )
            })
        });
        let message = if preview.table.is_some() {
            &strings.csv_preview_empty
        } else {
            &strings.csv_preview_loading
        };
        if self.split_active
            && !self.modal_is_open()
            && gpui_kit::base::active_focus_trap(window, cx).is_none()
            && (self.pending_focus.take().is_some() || table.is_some() && focus.is_focused(window))
        {
            let target = table
                .as_ref()
                .map_or_else(|| focus.clone(), |(table, ..)| table.focus_handle(cx));
            target.focus(window, cx);
        }
        let root = div()
            .id("csv-table-preview")
            .debug_selector(|| "csv-table-preview".into())
            .key_context(crate::components::CSV_TABLE_CONTEXT)
            .track_focus(&focus)
            .capture_key_down(cx.listener(Self::csv_table_key_down))
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .p_4();
        if let Some((table, scroll, width, height)) = table {
            let bar_height = Scrollbar::width();
            root.child(
                div()
                    .w_full()
                    .h_full()
                    .max_w(width)
                    .max_h(height + bar_height)
                    .flex()
                    .flex_col()
                    .debug_selector(|| "csv-grid".into())
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .child(shift_scroll(scroll.clone()))
                            .child(DataTable::new(&table).scrollbar_visible(true, false)),
                    )
                    .child(
                        div().h(bar_height).flex_shrink_0().child(
                            Scrollbar::horizontal(&scroll)
                                .mode(ScrollbarMode::Always)
                                .viewport_from_layout(),
                        ),
                    ),
            )
            .into_any_element()
        } else {
            root.flex()
                .items_center()
                .justify_center()
                .text_color(cx.theme().muted_foreground)
                .child(message.clone())
                .into_any_element()
        }
    }

    fn prepare_csv_preview(&mut self, cx: &mut Context<Self>) {
        let key = self.csv_key();
        if self
            .csv_preview
            .as_ref()
            .is_some_and(|preview| preview.key == key)
        {
            return;
        }
        let mut previous = self
            .csv_preview
            .take()
            .filter(|preview| preview.key.0 == key.0);
        let source = self.buffer.text_snapshot();
        let task = cx.spawn(async move |editor, cx| {
            let result = cx
                .background_spawn(async move { CsvRows::parse(&source) })
                .await;
            if let Err(error) = editor.update(cx, |editor, cx| {
                let Some(preview) = editor
                    .csv_preview
                    .as_mut()
                    .filter(|preview| preview.key == key)
                else {
                    return;
                };
                preview.task = None;
                match result {
                    Ok(records) => preview.parsed = Some(records),
                    Err(error) => {
                        editor.csv_preview = None;
                        if editor.csv_table_is_visible() {
                            editor.set_csv_table_visible(false, cx);
                            let title = cx
                                .global::<I18nManager>()
                                .strings()
                                .csv_preview_error
                                .clone();
                            editor.show_message_modal(title, error.to_string(), cx);
                        } else {
                            eprintln!("CSV 解析失败：{error}");
                        }
                    }
                }
                cx.notify();
            }) {
                eprintln!("更新 CSV 表格失败：{error}");
            }
        });
        if let Some(preview) = &mut previous {
            preview.key = key;
            preview.task = Some(task);
            preview.parsed = None;
            self.csv_preview = previous;
        } else {
            self.csv_preview = Some(CsvPreview {
                key,
                focus: cx.focus_handle(),
                task: Some(task),
                parsed: None,
                table: None,
                editing: None,
                _table_subscription: None,
            });
        }
    }
}
