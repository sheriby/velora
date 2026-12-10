use std::{cell::Cell, rc::Rc};

use gpui::prelude::FluentBuilder as _;
use gpui::*;
use gpui_kit::{
    assets::IconName,
    base::Button,
    component::{
        ActiveTheme as _, Icon, Sizable as _, hover_card::HoverCard, scroll::ScrollableElement as _,
    },
};

use super::editor_text_font;
use crate::{
    components::{AnnotationNote, Block},
    editor::Editor,
    i18n::I18nManager,
};

pub(in crate::editor) fn annotation_paper<T: ParentElement + Styled>(
    surface: T,
    marker: Hsla,
    corner: Rems,
    cx: &App,
) -> T {
    let theme = cx.theme();
    let tint = if theme.is_dark() { 0.36 } else { 0.50 };
    let paper = theme.popover.blend(marker.opacity(tint));
    let edge = theme.border.blend(marker.opacity(0.24));
    let fold = paper.blend(theme.popover_foreground.opacity(0.18));
    surface
        .relative()
        .bg(paper)
        .border_1()
        .border_color(edge)
        .rounded(theme.radius * 0.5)
        .rounded_tr(px(0.0))
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    let mut path = PathBuilder::fill();
                    path.move_to(bounds.origin);
                    path.line_to(bounds.bottom_right());
                    path.line_to(bounds.top_right());
                    path.close();
                    if let Ok(path) = path.build() {
                        window.paint_path(path, fold);
                    }
                },
            )
            .absolute()
            .top_0()
            .right_0()
            .size(corner),
        )
}

const PREVIEW_LINES: usize = 4;
const NOTE_TEXT_SIZE: Rems = rems(0.875);

pub(super) struct AnnotationRail {
    notes: Vec<AnchoredNote>,
    allow_preview: bool,
}

struct AnchoredNote {
    row_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    offset: Pixels,
    block_id: EntityId,
    note: AnnotationNote,
}

impl AnnotationRail {
    pub(super) fn new(allow_preview: bool) -> Self {
        Self {
            notes: Vec::new(),
            allow_preview,
        }
    }

    pub(super) fn observe_row(&mut self, row: Div, entity: &Entity<Block>, cx: &App) -> Div {
        let block = entity.read(cx);
        let table = block.table_runtime.as_ref();
        let reference_top = match table {
            Some(table) => table
                .header
                .first()
                .and_then(|cell| cell.read(cx).last_bounds),
            None => block.last_bounds,
        }
        .map(|bounds| bounds.top());
        let mut row_bounds = None;
        let mut collect = |entity: &Entity<Block>| {
            let block = entity.read(cx);
            for note in block.record.title.annotation_notes() {
                let anchor = block.clean_to_current_cursor_offset(note.anchor);
                let anchor_top = block
                    .display_text()
                    .get(anchor..)
                    .and_then(|text| text.chars().next())
                    .and_then(|character| {
                        block.visible_range_bounds(anchor..anchor + character.len_utf8())
                    })
                    .map(|bounds| bounds.top());
                let offset = reference_top
                    .zip(anchor_top)
                    .map_or(px(0.0), |(reference, anchor)| {
                        (anchor - reference).max(px(0.0))
                    });
                self.notes.push(AnchoredNote {
                    row_bounds: row_bounds
                        .get_or_insert_with(|| Rc::new(Cell::new(None)))
                        .clone(),
                    offset,
                    block_id: entity.entity_id(),
                    note,
                });
            }
        };
        if let Some(table) = table {
            for cell in &table.header {
                collect(cell);
            }
            for index in table.mounted_body.borrow().indices() {
                if let Some(cells) = table.rows.get(index) {
                    for cell in cells {
                        collect(cell);
                    }
                }
            }
        } else {
            collect(entity);
        }
        let Some(row_bounds) = row_bounds else {
            return row;
        };
        // 正文预绘制时记录本帧的行位置，滚动时气泡随锚点同步移动。
        row.relative().child(
            canvas(
                move |bounds, _, _| row_bounds.set(Some(bounds)),
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
    }

    pub(super) fn render(
        self,
        column_width: Pixels,
        scrollbar_inset: Pixels,
        body_font_family: &str,
        marker: Hsla,
        editor: WeakEntity<Editor>,
    ) -> Option<Div> {
        if self.notes.is_empty() {
            return None;
        }

        Some(
            div()
                .absolute()
                .inset_0()
                .font(editor_text_font(body_font_family))
                .child(
                    canvas(
                        move |viewport, window, cx| {
                            self.prepaint(
                                viewport,
                                column_width,
                                scrollbar_inset,
                                marker,
                                &editor,
                                window,
                                cx,
                            )
                        },
                        |viewport, bubbles, window, cx| {
                            window.with_content_mask(
                                Some(ContentMask { bounds: viewport }),
                                |window| {
                                    for mut bubble in bubbles {
                                        bubble.paint(window, cx);
                                    }
                                },
                            );
                        },
                    )
                    .size_full(),
                ),
        )
    }

    fn prepaint(
        self,
        viewport: Bounds<Pixels>,
        column_width: Pixels,
        scrollbar_inset: Pixels,
        marker: Hsla,
        editor: &WeakEntity<Editor>,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        let rem = window.rem_size();
        let gap = rem * 0.5;
        let column_right = viewport.center().x + column_width / 2.0;
        let right_edge = viewport.right() - scrollbar_inset;
        let available_width = right_edge - column_right;
        if available_width <= px(0.0) {
            return Vec::new();
        }
        let show_text = available_width >= rem * 10.5;
        let (left, width) = if show_text {
            (column_right + gap, (available_width - gap).min(rem * 15.0))
        } else {
            let width = available_width.min(rem * 1.5);
            (right_edge - width, width)
        };

        // 只堆叠同一视口内的批注，较高的气泡只推开后续气泡。
        let mut anchors = self
            .notes
            .into_iter()
            .filter_map(|entry| {
                let row = entry.row_bounds.get()?;
                let top = (row.top() + entry.offset).min(row.bottom());
                (row.bottom() > viewport.top() && top < viewport.bottom()).then_some((top, entry))
            })
            .collect::<Vec<_>>();
        anchors.sort_by_key(|(top, _)| *top);
        let mut next_top = None;
        let mut bubbles = Vec::new();
        window.with_content_mask(Some(ContentMask { bounds: viewport }), |window| {
            for (anchor_top, entry) in anchors {
                let top = next_top.map_or(anchor_top, |next| anchor_top.max(next));
                if top >= viewport.bottom() {
                    break;
                }
                let mut bubble = entry.render(
                    width,
                    show_text,
                    self.allow_preview,
                    marker,
                    editor.clone(),
                    window,
                    cx,
                );
                let size = bubble.layout_as_root(
                    gpui::size(AvailableSpace::Definite(width), AvailableSpace::MaxContent),
                    window,
                    cx,
                );
                next_top = Some(top + size.height + gap);
                if top + size.height > viewport.top() {
                    let origin = point(left, top);
                    // 挡住正文鼠标命中，同时让便签的悬停容器与按钮一起收到指针事件。
                    window.insert_hitbox(
                        Bounds::new(origin, size),
                        HitboxBehavior::BlockMouseExceptScroll,
                    );
                    bubble.prepaint_at(origin, window, cx);
                    bubbles.push(bubble);
                }
            }
        });
        bubbles
    }
}

impl AnchoredNote {
    fn render(
        self,
        width: Pixels,
        show_text: bool,
        allow_preview: bool,
        marker: Hsla,
        editor: WeakEntity<Editor>,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let Self { block_id, note, .. } = self;
        let range = note.range;
        let full_text = SharedString::from(note.text);
        let id = ElementId::from((
            ElementId::from(("annotation-bubble", block_id)),
            range.start.to_string(),
        ));
        let menu_editor = editor.clone();
        let menu_range = range.clone();
        render_annotation_bubble(
            id,
            "annotation-bubble",
            full_text,
            width,
            show_text,
            allow_preview,
            marker,
            move |_, window, cx| {
                if let Err(error) = editor.update(cx, |editor, cx| {
                    editor.open_annotation_note(block_id, range.clone(), window, cx);
                }) {
                    eprintln!("打开批注失败：{error}");
                }
            },
            move |event, _, cx| {
                cx.stop_propagation();
                if let Err(error) = menu_editor.update(cx, |editor, cx| {
                    editor.open_annotation_context_menu(
                        event.position,
                        block_id,
                        menu_range.clone(),
                        cx,
                    );
                }) {
                    eprintln!("打开批注菜单失败：{error}");
                }
            },
            window,
            cx,
        )
    }
}

#[allow(clippy::too_many_arguments)]
pub(in crate::editor) fn render_annotation_bubble(
    id: ElementId,
    selector: &'static str,
    full_text: SharedString,
    width: Pixels,
    show_text: bool,
    allow_preview: bool,
    marker: Hsla,
    on_left_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_right_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let label = &cx.global::<I18nManager>().strings().annotation_input;
    let inset = window.rem_size() * 0.5;
    let icon_width = window.rem_size() * 0.75;
    let text_width = (width - inset * 3.0 - icon_width - px(2.0)).max(px(1.0));
    let excerpt = show_text.then(|| note_excerpt(&full_text, text_width, window, cx));
    let has_hidden_text = excerpt.as_ref() != Some(&full_text) && !full_text.is_empty();

    let button = Button::new(id.clone())
        .debug_selector(move || selector.into())
        .accessibility_label(format!("{label} {full_text}"))
        .cursor_default()
        .w(width)
        .map(|button| {
            annotation_paper(
                button,
                marker,
                rems(if show_text { 0.65 } else { 0.25 }),
                cx,
            )
        })
        .hover(|style| style.border_color(theme.ring))
        .focus(|style| style.border_color(theme.ring))
        .when_some(excerpt, |button, excerpt| {
            button.min_h_8().px(inset).py_1p5().child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_start()
                    .gap(inset)
                    .child(
                        div().flex_shrink_0().pt_0p5().child(
                            Icon::new(IconName::MessageSquare)
                                .with_size(icon_width)
                                .text_color(theme.primary),
                        ),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .w(text_width)
                            .flex_shrink_0()
                            .whitespace_normal()
                            .line_clamp(PREVIEW_LINES)
                            .text_size(NOTE_TEXT_SIZE)
                            .line_height(relative(1.4))
                            .text_color(theme.foreground)
                            .child(excerpt),
                    ),
            )
        })
        .when(!show_text, |button| {
            button.h_6().overflow_hidden().child(
                Icon::new(IconName::MessageSquare)
                    .xsmall()
                    .text_color(theme.primary),
            )
        })
        .on_mouse_down(MouseButton::Right, on_right_click)
        .on_click(on_left_click);

    if allow_preview && has_hidden_text {
        note_hover_preview(ElementId::from((id, "preview")), button, full_text).into_any_element()
    } else {
        button.into_any_element()
    }
}

fn note_excerpt(text: &SharedString, width: Pixels, window: &Window, cx: &App) -> SharedString {
    let style = window.text_style();
    let font_size = NOTE_TEXT_SIZE.to_pixels(window.rem_size());
    cx.text_system()
        .line_wrapper(style.font(), font_size)
        .truncate_wrapped_line(
            text.clone(),
            width,
            PREVIEW_LINES,
            "…",
            &[style.to_run(text.len())],
            TruncateFrom::End,
        )
        .0
}

fn note_hover_preview(id: ElementId, trigger: Button, text: SharedString) -> HoverCard {
    let scroll_id = (id.clone(), "scroll");
    HoverCard::new(id)
        .anchor(Anchor::RightCenter)
        .open_delay(std::time::Duration::from_millis(450))
        .trigger(trigger)
        .p_0()
        .content(move |_, window, cx| {
            let viewport = window.viewport_size();
            let rem = window.rem_size();
            div()
                .id("annotation-preview")
                .debug_selector(|| "annotation-preview".into())
                .w(rems(23.0))
                .max_w((viewport.width - rem * 2.0).max(px(1.0)))
                .max_h((viewport.height * 0.56).min(rem * 21.0))
                .text_size(NOTE_TEXT_SIZE)
                .text_color(cx.theme().foreground)
                .line_height(relative(1.5))
                .child(div().p_3().whitespace_normal().child(text.clone()))
                .overflow_y_scrollbar()
                .id(scroll_id.clone())
        })
}
