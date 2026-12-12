use super::{
    ANNOTATION_RAIL_RESERVE, FitMode, MIN_DRAG, PAGE_GAP, PAGE_PAD_Y, PdfPreview, PdfPreviewEvent,
    PdfTextSelection, SCROLLBAR_W, TextSlot, current_page, display_height, normalize_visual_rects,
};
use crate::editor::render::annotation::render_annotation_bubble;
use crate::i18n::I18nManager;
use crate::theme::ThemeManager;
use gpui::{
    AnyElement, App, AppContext as _, AvailableSpace, Bounds, ContentMask, Context, ElementId,
    EntityInputHandler as _, HitboxBehavior, Hsla, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement as _, Pixels, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, canvas, deferred, div,
    hsla, img, point, px, size,
};
use gpui_kit::{
    assets::IconName,
    component::{
        Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Enter as InputEnter, Escape as InputEscape, Input},
    },
};
use gpui_pdf::{LinkTarget, NormRect};

#[derive(Clone)]
struct ScrollbarDrag;

impl Render for ScrollbarDrag {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

struct AnchoredPdfNote {
    id: u64,
    anchor_top: Pixels,
    page_right: Pixels,
    note_text: SharedString,
}

fn shortcut_hint(label: &str, mac: &str, other: &str) -> String {
    let key = if cfg!(target_os = "macos") { mac } else { other };
    format!("{label}  {key}")
}

impl Render for PdfPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = self.scroll.bounds().size;
        let (vw, vh) = (f32::from(viewport.width), f32::from(viewport.height));
        let want_rail_reserve = self.should_reserve_annotation_rail(vw, cx);
        if self.fit.is_some()
            && ((vw - self.fit_viewport.0).abs() > 1.0
                || (vh - self.fit_viewport.1).abs() > 1.0
                || want_rail_reserve != self.fit_rail_reserved)
        {
            self.apply_fit(cx);
        }

        self.ensure_window(window, cx);

        let velora_theme = cx.global::<ThemeManager>().derived_theme(cx);
        let strings = cx.global::<I18nManager>().strings_arc();
        let bg = velora_theme.colors.editor_background;
        let border = velora_theme.colors.dialog_border;
        let surface = velora_theme.colors.dialog_surface;
        let muted = velora_theme.colors.dialog_muted;
        let fg = velora_theme.colors.text_default;
        let mark_bg = velora_theme.colors.mark_bg;
        let highlight_fill = Hsla {
            a: mark_bg.a.clamp(0.34, 0.45),
            ..mark_bg
        };

        let content = if self.locked {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(bg)
                .text_color(muted)
                .child(strings.pdf_locked.clone())
                .into_any_element()
        } else if let Some(error) = &self.load_error {
            div()
                .size_full()
                .flex()
                .flex_col()
                .gap_1p5()
                .items_center()
                .justify_center()
                .bg(bg)
                .child(div().text_color(muted).child(strings.pdf_load_failed.clone()))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(muted)
                        .max_w(px(520.0))
                        .child(error.clone()),
                )
                .into_any_element()
        } else if self.dims.is_empty() {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(bg)
                .text_color(muted)
                .child(strings.pdf_loading.clone())
                .into_any_element()
        } else {
            self.render_document(
                bg,
                border,
                surface,
                muted,
                fg,
                mark_bg,
                highlight_fill,
                want_rail_reserve,
                &strings,
                window,
                cx,
            )
        };

        let search_bar = self.render_search_bar(&velora_theme, &strings, window, cx);
        div()
            .id("velora-pdf-preview")
            .relative()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.focus.is_focused(window) {
                    this.handle_key_down(event, window, cx);
                }
            }))
            .debug_selector(|| "velora-pdf-preview".into())
            .size_full()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .child(content)
            .children(
                search_bar
                    .map(|bar| deferred(div().absolute().top(px(44.0)).right(px(12.0)).child(bar))),
            )
    }
}

impl PdfPreview {
    #[allow(clippy::too_many_arguments)]
    fn render_document(
        &mut self,
        bg: Hsla,
        border: Hsla,
        surface: Hsla,
        muted: Hsla,
        fg: Hsla,
        mark_bg: Hsla,
        highlight_fill: Hsla,
        reserve_rail: bool,
        strings: &crate::i18n::I18nStrings,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let total = self.dims.len();
        let page_width = self.page_width();
        let current = current_page(&self.dims, page_width, f32::from(-self.scroll.offset().y));
        let annotations = self.annotations(cx);
        let preview_id = cx.entity_id();

        let mut anchored_notes: Vec<AnchoredPdfNote> = Vec::new();
        let mut slots: Vec<AnyElement> = Vec::with_capacity(self.dims.len());
        for (page_index, dim) in self.dims.iter().enumerate() {
            let disp_h = display_height(*dim, page_width);
            let page_pt_h = dim.1;
            let mut slot = div()
                .relative()
                .flex_shrink_0()
                .w(px(page_width))
                .h(px(disp_h))
                .rounded(px(2.0))
                .border_1()
                .border_color(border)
                .overflow_hidden();

            slot = match self.pages.get(page_index).and_then(|s| s.image.as_ref()) {
                Some(image) => slot.child(img(image.clone()).w(px(page_width)).h(px(disp_h))),
                None => slot
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(surface)
                    .child(div().text_color(muted).child(format!("{}", page_index + 1))),
            };

            // 已保存的文字批注高亮 + 收集右侧便签锚点。
            for annotation in annotations.iter().filter(|item| item.page == page_index) {
                let Some((quote, occurrence)) = annotation.text_target() else {
                    continue;
                };
                let rects: Vec<NormRect> = match self.page_text.get(&page_index) {
                    Some(TextSlot::Ready(page_text)) => {
                        normalize_visual_rects(page_text.locate(quote, occurrence), page_pt_h)
                    }
                    _ => Vec::new(),
                };
                if !annotation.note.trim().is_empty()
                    && let Some(first) = rects.first()
                    && let Some(screen) = self.page_rect_to_screen(page_index, *first)
                    && let Some(cb) = self.scroll.bounds_for_item(page_index)
                {
                    anchored_notes.push(AnchoredPdfNote {
                        id: annotation.id,
                        anchor_top: screen.top(),
                        page_right: cb.right(),
                        note_text: annotation.note.clone().into(),
                    });
                }
                for (rect_index, rect) in rects.into_iter().enumerate() {
                    let id = annotation.id;
                    let hl = div()
                        .id(SharedString::from(format!(
                            "pdf-hl-{page_index}-{id}-{rect_index}"
                        )))
                        .debug_selector(|| "pdf-annotation-highlight".into())
                        .absolute()
                        .left(px(rect.x * page_width))
                        .top(px(rect.y * disp_h))
                        .w(px(rect.w * page_width))
                        .h(px(rect.h * disp_h))
                        .rounded(px(1.5))
                        .bg(highlight_fill)
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                this.request_annotation_context_menu(
                                    event.position,
                                    id,
                                    window,
                                    cx,
                                );
                            }),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.clear_selection(cx);
                            this.request_edit_annotation(id, window, cx);
                        }));
                    slot = slot.child(hl);
                }
            }

            // 拖选中的实时选区 / 已完成的文本选区。
            let selection_rects: Vec<NormRect> = if let Some((pg, a, b)) = self.sel_drag
                && pg == page_index
            {
                if let Some(TextSlot::Ready(page_text)) = self.page_text.get(&page_index)
                    && let Some(sel) = page_text.select(a, b)
                {
                    normalize_visual_rects(sel.rects, page_pt_h)
                } else {
                    Vec::new()
                }
            } else if let Some(sel) = &self.text_selection
                && sel.page == page_index
            {
                sel.rects.clone()
            } else {
                Vec::new()
            };
            for rect in selection_rects {
                slot = slot.child(
                    div()
                        .absolute()
                        .left(px(rect.x * page_width))
                        .top(px(rect.y * disp_h))
                        .w(px(rect.w * page_width))
                        .h(px(rect.h * disp_h))
                        .rounded(px(1.5))
                        .bg(hsla(0.58, 0.9, 0.55, 0.28)),
                );
            }

            // 查找命中高亮。
            for (match_index, matched) in self.matches.iter().enumerate() {
                if matched.page != page_index {
                    continue;
                }
                let is_current = self.current_match == Some(match_index);
                let fill = hsla(0.09, 0.95, 0.5, if is_current { 0.55 } else { 0.3 });
                for rect in &matched.rects {
                    let mut box_el = div()
                        .absolute()
                        .left(px(rect.x * page_width))
                        .top(px(rect.y * disp_h))
                        .w(px(rect.w * page_width))
                        .h(px(rect.h * disp_h))
                        .rounded(px(1.0))
                        .bg(fill);
                    if is_current {
                        box_el = box_el
                            .border_1()
                            .border_color(hsla(0.09, 0.95, 0.4, 0.95));
                    }
                    slot = slot.child(box_el);
                }
            }

            // 可点击链接。
            if let Some(links) = self.links.get(page_index) {
                for (link_index, link) in links.iter().enumerate() {
                    let target = link.target.clone();
                    slot = slot.child(
                        div()
                            .id(SharedString::from(format!(
                                "pdf-link-{page_index}-{link_index}"
                            )))
                            .absolute()
                            .left(px(link.x * page_width))
                            .top(px(link.y * disp_h))
                            .w(px(link.w * page_width))
                            .h(px(link.h * disp_h))
                            .rounded(px(2.0))
                            .cursor_pointer()
                            .hover(|h| h.bg(hsla(0.58, 0.9, 0.55, 0.12)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _window, cx| match &target {
                                LinkTarget::Page(page) => this.go_to_page(*page, cx),
                                LinkTarget::Uri(uri) => cx.open_url(uri),
                            })),
                    );
                }
            }

            slots.push(slot.into_any_element());
        }

        let header = self.render_header(
            current,
            total,
            border,
            surface,
            muted,
            fg,
            mark_bg,
            strings,
            cx,
        );
        let toc_panel = self.render_toc_panel(bg, border, surface, muted, fg, cx);
        let scrollbar = self.render_scrollbar(muted, cx);
        let scroll_top_btn = self.render_scroll_top_button(bg, border, fg, strings, cx);
        let annotation_rail = self.render_annotation_rail(anchored_notes, mark_bg, preview_id, cx);

        let mut scroll_column = div()
            .id("pdf-scroll")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .flex()
            .flex_col()
            .items_center()
            .gap(px(PAGE_GAP))
            .py(px(PAGE_PAD_Y))
            .on_scroll_wheel(cx.listener(|this, _event, _window, cx| {
                if this.text_selection.is_some() {
                    cx.emit(PdfPreviewEvent::OverlayChanged);
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    if this.text_selection.is_some() {
                        cx.stop_propagation();
                        this.request_selection_context_menu(event.position, window, cx);
                    }
                }),
            )
            .children(slots);
        if reserve_rail {
            scroll_column = scroll_column.pr(px(ANNOTATION_RAIL_RESERVE));
        }

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(bg)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus, cx);
                    let had_selection = this.text_selection.take().is_some();
                    if let Some((page, norm)) = this.point_to_page(event.position, true) {
                        this.ensure_page_text(page, cx);
                        this.sel_drag = Some((page, norm, norm));
                    }
                    if had_selection {
                        cx.emit(PdfPreviewEvent::OverlayChanged);
                    }
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
                let Some((page, start, _)) = this.sel_drag else {
                    return;
                };
                if let Some((hit_page, norm)) = this.point_to_page(event.position, false)
                    && hit_page == page
                {
                    this.sel_drag = Some((page, start, norm));
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _event, _window, cx| {
                    let Some((page, from, to)) = this.sel_drag.take() else {
                        return;
                    };
                    if (from.x - to.x).abs() < MIN_DRAG && (from.y - to.y).abs() < MIN_DRAG {
                        cx.notify();
                        return;
                    }
                    let page_pt_h = this.dims.get(page).map_or(792.0, |dim| dim.1);
                    let resolved = match this.page_text.get(&page) {
                        Some(TextSlot::Ready(page_text)) => {
                            page_text.select(from, to).map(|sel| {
                                let selected_text = page_text
                                    .selected_text(from, to)
                                    .unwrap_or_else(|| sel.quote.clone());
                                PdfTextSelection {
                                    page,
                                    quote: sel.quote,
                                    occurrence: sel.occurrence,
                                    selected_text,
                                    rects: normalize_visual_rects(sel.rects, page_pt_h),
                                }
                            })
                        }
                        _ => None,
                    };
                    this.text_selection = resolved;
                    cx.emit(PdfPreviewEvent::OverlayChanged);
                    cx.notify();
                }),
            )
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .children(toc_panel)
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(scroll_column)
                            .children(annotation_rail)
                            .children(scrollbar)
                            .children(scroll_top_btn),
                    ),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_header(
        &self,
        current: usize,
        total: usize,
        border: Hsla,
        surface: Hsla,
        muted: Hsla,
        fg: Hsla,
        mark_bg: Hsla,
        strings: &crate::i18n::I18nStrings,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let counter_label = match &self.page_input {
            Some(buf) if !buf.is_empty() => format!("{buf} / {total}"),
            Some(_) => format!("_ / {total}"),
            None => format!("{} / {total}", current + 1),
        };
        let editing_page = self.page_input.is_some();
        let has_selection = self.has_selection();

        let icon_btn = |id: &'static str, icon: IconName, active: bool, tooltip: String| {
            let mut button = Button::new(id)
                .ghost()
                .xsmall()
                .compact()
                .w(px(24.0))
                .h(px(24.0))
                .px(px(0.0))
                .rounded(px(4.0))
                .tooltip(tooltip)
                .child(Icon::new(icon).xsmall().text_color(fg));
            if active {
                button = button.bg(surface);
            }
            button
        };

        let toc_toggle = self.has_outline().then(|| {
            icon_btn(
                "pdf-toc-toggle",
                IconName::ListTree,
                self.toc_open,
                strings.workspace_tab_outline.clone(),
            )
            .on_click(cx.listener(|this, _, _window, cx| this.toggle_toc(cx)))
        });

        let counter = div()
            .id("pdf-page-counter")
            .min_w(px(74.0))
            .h(px(24.0))
            .flex()
            .items_center()
            .justify_center()
            .px(px(8.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(if editing_page { fg } else { border })
            .text_color(muted)
            .cursor_pointer()
            .hover(|s| s.bg(surface))
            .child(counter_label)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, window, cx| {
                this.page_input.get_or_insert_with(String::new);
                window.focus(&this.focus, cx);
                cx.notify();
            }));

        let highlight_tooltip = if has_selection {
            shortcut_hint(&strings.pdf_highlight, "⌘⇧H", "Ctrl+Shift+H")
        } else {
            strings.pdf_select_text_to_highlight.clone()
        };
        let highlight_button = Button::new("pdf-add-highlight")
            .debug_selector(|| "pdf-add-highlight".into())
            .ghost()
            .xsmall()
            .compact()
            .w(px(24.0))
            .h(px(24.0))
            .px(px(0.0))
            .rounded(px(4.0))
            .disabled(!has_selection)
            .tooltip(highlight_tooltip)
            .child(
                div()
                    .relative()
                    .text_size(px(12.5))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(if has_selection { fg } else { muted })
                    .child(
                        div()
                            .absolute()
                            .left(px(-1.5))
                            .right(px(-1.5))
                            .top(px(8.0))
                            .h(px(6.0))
                            .rounded(px(2.0))
                            .bg(if has_selection {
                                mark_bg
                            } else {
                                Hsla { a: 0.25, ..mark_bg }
                            }),
                    )
                    .child("A"),
            )
            .on_click(cx.listener(|this, _, _window, cx| {
                this.request_add_highlight(cx);
            }));

        let annotate_tooltip = if has_selection {
            shortcut_hint(&strings.annotation_command, "⌘⌥M", "Ctrl+Alt+M")
        } else {
            strings.pdf_select_text_to_annotate.clone()
        };
        let annotate_button = Button::new("pdf-add-annotation")
            .debug_selector(|| "pdf-add-annotation".into())
            .ghost()
            .xsmall()
            .compact()
            .w(px(24.0))
            .h(px(24.0))
            .px(px(0.0))
            .rounded(px(4.0))
            .disabled(!has_selection)
            .tooltip(annotate_tooltip)
            .child(
                Icon::new(IconName::MessageSquare)
                    .xsmall()
                    .text_color(if has_selection { fg } else { muted }),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.request_add_annotation(window, cx);
            }));

        let sep = || div().w(px(1.0)).h(px(14.0)).mx(px(4.0)).bg(border);

        div()
            .flex_shrink_0()
            .px(px(14.0))
            .py(px(5.0))
            .border_b_1()
            .border_color(border)
            .flex()
            .flex_row()
            .items_center()
            .gap_1p5()
            .text_size(px(12.0))
            .text_color(fg)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(toc_toggle)
            .child(div().flex_1())
            .child(
                icon_btn(
                    "pdf-prev",
                    IconName::ChevronLeft,
                    false,
                    shortcut_hint(&strings.pdf_prev_page, "PageUp", "PageUp"),
                )
                .on_click(cx.listener(|this, _, _window, cx| this.prev_page(cx))),
            )
            .child(counter)
            .child(
                icon_btn(
                    "pdf-next",
                    IconName::ChevronRight,
                    false,
                    shortcut_hint(&strings.pdf_next_page, "PageDown", "PageDown"),
                )
                .on_click(cx.listener(|this, _, _window, cx| this.next_page(cx))),
            )
            .child(sep())
            .child(
                icon_btn(
                    "pdf-zoom-out",
                    IconName::Minus,
                    false,
                    shortcut_hint(&strings.pdf_zoom_out, "⌘−", "Ctrl−"),
                )
                .on_click(cx.listener(|this, _, _window, cx| this.zoom_out(cx))),
            )
            .child(
                Button::new("pdf-zoom-reset")
                    .ghost()
                    .xsmall()
                    .compact()
                    .h(px(24.0))
                    .px(px(6.0))
                    .rounded(px(4.0))
                    .tooltip(shortcut_hint(&strings.pdf_zoom_reset, "⌘0", "Ctrl+0"))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(fg)
                            .child(format!("{}%", (self.zoom * 100.0).round() as i32)),
                    )
                    .on_click(cx.listener(|this, _, _window, cx| this.reset_zoom(cx))),
            )
            .child(
                icon_btn(
                    "pdf-zoom-in",
                    IconName::Plus,
                    false,
                    shortcut_hint(&strings.pdf_zoom_in, "⌘+", "Ctrl+="),
                )
                .on_click(cx.listener(|this, _, _window, cx| this.zoom_in(cx))),
            )
            .child(sep())
            .child(
                icon_btn(
                    "pdf-fit-width",
                    IconName::ArrowLeftRight,
                    self.fit == Some(FitMode::Width),
                    strings.pdf_fit_width.clone(),
                )
                .on_click(cx.listener(|this, _, _window, cx| this.fit_width(cx))),
            )
            .child(
                icon_btn(
                    "pdf-fit-page",
                    IconName::Maximize,
                    self.fit == Some(FitMode::Page),
                    strings.pdf_fit_page.clone(),
                )
                .on_click(cx.listener(|this, _, _window, cx| this.fit_page(cx))),
            )
            .child(sep())
            .child(highlight_button)
            .child(annotate_button)
            .child(
                icon_btn(
                    "pdf-find",
                    IconName::Search,
                    self.search_open,
                    strings.preferences_shortcut_find_in_document.clone(),
                )
                .accessibility_label(strings.preferences_shortcut_find_in_document.clone())
                .tooltip_with_action(
                    strings.preferences_shortcut_find_in_document.clone(),
                    &crate::components::FindInDocument,
                    None,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.search_open {
                        this.close_search(window, cx);
                    } else {
                        this.open_search(window, cx);
                    }
                })),
            )
            .into_any_element()
    }

    fn render_search_bar(
        &self,
        theme: &crate::theme::Theme,
        strings: &crate::i18n::I18nStrings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.search_open {
            return None;
        }
        let bg = theme.colors.editor_background;
        let border = theme.colors.dialog_border;
        let muted = theme.colors.dialog_muted;
        let fg = theme.colors.text_default;
        let count = if self.search_query.trim().is_empty() {
            "0 / 0".to_string()
        } else if self.text_loading() {
            "…".to_string()
        } else if self.matches.is_empty() {
            strings.workspace_no_document_find_results.clone()
        } else {
            format!(
                "{} / {}",
                self.current_match.map_or(0, |index| index + 1),
                self.matches.len()
            )
        };
        let placeholder = &strings.workspace_document_find_placeholder;
        if self
            .search_input
            .read(cx)
            .presentation()
            .placeholder()
            .as_ref()
            != placeholder
        {
            self.search_input.update(cx, |input, cx| {
                input.set_placeholder(placeholder.clone(), window, cx);
            });
        }
        let field = div()
            .w_40()
            .child(
                Input::new(&self.search_input)
                    .id("pdf-find-query")
                    .accessibility_id("pdf-find-query")
                    .aria_label(placeholder.clone())
                    .small(),
            )
            .on_action(cx.listener(|this, action: &InputEnter, window, cx| {
                if this.search_input.update(cx, |input, cx| {
                    input.marked_text_range(window, cx).is_some()
                }) {
                    return;
                }
                if action.shift {
                    this.prev_match(cx);
                } else {
                    this.next_match(cx);
                }
            }))
            .on_action(
                cx.listener(|this, _: &InputEscape, window, cx| this.close_search(window, cx)),
            );
        let solid_bg = Hsla { a: 1.0, ..bg };
        Some(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_1p5()
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(border)
                .bg(solid_bg)
                .shadow_md()
                .text_size(px(12.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(field)
                .child(div().text_color(muted).child(count))
                .child(
                    Button::new("pdf-find-prev")
                        .ghost()
                        .accessibility_label(
                            strings.preferences_shortcut_find_previous_match.clone(),
                        )
                        .disabled(self.matches.is_empty())
                        .xsmall()
                        .compact()
                        .w(px(22.0))
                        .h(px(22.0))
                        .px(px(0.0))
                        .tooltip(strings.preferences_shortcut_find_previous_match.clone())
                        .child(Icon::new(IconName::ChevronLeft).xsmall().text_color(fg))
                        .on_click(cx.listener(|this, _, _w, cx| this.prev_match(cx))),
                )
                .child(
                    Button::new("pdf-find-next")
                        .ghost()
                        .accessibility_label(strings.preferences_shortcut_find_next_match.clone())
                        .disabled(self.matches.is_empty())
                        .xsmall()
                        .compact()
                        .w(px(22.0))
                        .h(px(22.0))
                        .px(px(0.0))
                        .tooltip(strings.preferences_shortcut_find_next_match.clone())
                        .child(Icon::new(IconName::ChevronRight).xsmall().text_color(fg))
                        .on_click(cx.listener(|this, _, _w, cx| this.next_match(cx))),
                )
                .child(
                    Button::new("pdf-find-close")
                        .ghost()
                        .accessibility_label(strings.file_history_close.clone())
                        .xsmall()
                        .compact()
                        .w(px(22.0))
                        .h(px(22.0))
                        .px(px(0.0))
                        .tooltip(strings.file_history_close.clone())
                        .child(Icon::new(IconName::Close).xsmall().text_color(fg))
                        .on_click(cx.listener(|this, _, window, cx| this.close_search(window, cx))),
                )
                .into_any_element(),
        )
    }

    fn render_toc_panel(
        &self,
        bg: Hsla,
        border: Hsla,
        surface: Hsla,
        muted: Hsla,
        fg: Hsla,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.toc_open || !self.has_outline() {
            return None;
        }
        let mut column = div()
            .id("pdf-toc")
            .flex_shrink_0()
            .w(px(260.0))
            .h_full()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(border)
            .bg(bg)
            .py(px(6.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for (index, item) in self.outline.iter().enumerate() {
            let page = item.page;
            let unresolved = page.is_none();
            let mut row = div()
                .id(SharedString::from(format!("pdf-toc-{index}")))
                .pl(px(10.0 + item.level as f32 * 14.0))
                .pr(px(10.0))
                .py(px(3.0))
                .text_size(px(12.0))
                .text_color(if unresolved { muted } else { fg })
                .child(item.title.clone());
            if let Some(target_page) = page {
                row = row
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .hover(|h| h.bg(surface))
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        this.go_to_page(target_page, cx);
                    }));
            }
            column = column.child(row);
        }
        Some(column.into_any_element())
    }

    fn render_annotation_rail(
        &self,
        mut notes: Vec<AnchoredPdfNote>,
        marker: Hsla,
        preview_id: gpui::EntityId,
        cx: &App,
    ) -> Option<AnyElement> {
        if notes.is_empty() {
            return None;
        }
        let editor = self.editor.clone();
        let allow_preview = self
            .editor
            .upgrade()
            .is_none_or(|editor| {
                let state = editor.read(cx);
                !state.modal_is_open() && state.context_menu.is_none()
            });
        notes.sort_by_key(|note| note.anchor_top);

        Some(
            div()
                .absolute()
                .inset_0()
                .child(
                    canvas(
                        move |viewport, window, cx| {
                            prepaint_pdf_annotation_rail(
                                notes,
                                viewport,
                                allow_preview,
                                marker,
                                preview_id,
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
                )
                .into_any_element(),
        )
    }

    fn render_scrollbar(&self, muted: Hsla, cx: &mut Context<Self>) -> Option<AnyElement> {
        let metrics = self.scrollbar_metrics()?;
        let thumb_bg = Hsla { a: 0.45, ..muted };
        let thumb_hover = Hsla { a: 0.75, ..muted };
        Some(
            div()
                .absolute()
                .top_0()
                .right_0()
                .w(px(SCROLLBAR_W))
                .h(px(metrics.track_h))
                .child(
                    div()
                        .id("pdf-scrollbar-thumb")
                        .absolute()
                        .top(px(metrics.thumb_top))
                        .right(px(2.0))
                        .w(px(SCROLLBAR_W - 4.0))
                        .h(px(metrics.thumb_h))
                        .rounded(px((SCROLLBAR_W - 4.0) / 2.0))
                        .bg(thumb_bg)
                        .hover(|h| h.bg(thumb_hover))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &MouseDownEvent, window, cx| {
                                if let Some(metrics) = this.scrollbar_metrics() {
                                    window.focus(&this.focus, cx);
                                    this.scrollbar_drag = Some(
                                        f32::from(event.position.y)
                                            - metrics.track_top
                                            - metrics.thumb_top,
                                    );
                                }
                                cx.stop_propagation();
                            }),
                        )
                        .on_drag(ScrollbarDrag, |_, _, _, cx| {
                            cx.stop_propagation();
                            cx.new(|_| ScrollbarDrag)
                        })
                        .on_drag_move(cx.listener(
                            |this, event: &gpui::DragMoveEvent<ScrollbarDrag>, _window, cx| {
                                let Some(grab) = this.scrollbar_drag else {
                                    return;
                                };
                                let Some(metrics) = this.scrollbar_metrics() else {
                                    return;
                                };
                                if metrics.thumb_max_travel <= 0.0 {
                                    return;
                                }
                                let pointer = f32::from(event.event.position.y);
                                let thumb_top = (pointer - metrics.track_top - grab)
                                    .clamp(0.0, metrics.thumb_max_travel);
                                let scroll_y =
                                    thumb_top / metrics.thumb_max_travel * metrics.max_scroll;
                                this.scroll.set_offset(point(px(0.0), px(-scroll_y)));
                                if this.text_selection.is_some() {
                                    cx.emit(PdfPreviewEvent::OverlayChanged);
                                }
                                cx.notify();
                            },
                        )),
                )
                .into_any_element(),
        )
    }

    fn render_scroll_top_button(
        &self,
        bg: Hsla,
        border: Hsla,
        fg: Hsla,
        strings: &crate::i18n::I18nStrings,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let viewport_h = f32::from(self.scroll.bounds().size.height);
        let scroll_y = f32::from(-self.scroll.offset().y).max(0.0);
        if viewport_h <= 1.0 || scroll_y <= viewport_h * 0.5 {
            return None;
        }
        let solid_bg = Hsla { a: 1.0, ..bg };
        Some(
            Button::new("pdf-scroll-top")
                .ghost()
                .compact()
                .absolute()
                .bottom(px(16.0))
                .right(px(SCROLLBAR_W + 10.0))
                .size(px(32.0))
                .px(px(0.0))
                .rounded(px(16.0))
                .bg(solid_bg)
                .border_1()
                .border_color(border)
                .shadow_md()
                .tooltip(shortcut_hint(&strings.pdf_scroll_to_top, "Home", "Home"))
                .child(Icon::new(IconName::ArrowUp).small().text_color(fg))
                .on_click(cx.listener(|this, _, _window, cx| this.go_to_page(0, cx)))
                .into_any_element(),
        )
    }

    fn handle_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        if self.page_input.is_some() {
            match key {
                "escape" => {
                    self.page_input = None;
                    cx.notify();
                }
                "enter" => {
                    let parsed = self
                        .page_input
                        .as_deref()
                        .and_then(|s| s.trim().parse::<usize>().ok());
                    self.page_input = None;
                    if let Some(page) = parsed
                        && !self.dims.is_empty()
                    {
                        self.go_to_page(page.saturating_sub(1).min(self.dims.len() - 1), cx);
                    }
                    cx.notify();
                }
                "backspace" => {
                    if let Some(buf) = self.page_input.as_mut() {
                        buf.pop();
                    }
                    cx.notify();
                }
                ch if ch.len() == 1 && ch.chars().all(|c| c.is_ascii_digit()) => {
                    if let Some(buf) = self.page_input.as_mut()
                        && buf.len() < 7
                    {
                        buf.push_str(ch);
                    }
                    cx.notify();
                }
                _ => {}
            }
            return;
        }

        let secondary = event.keystroke.modifiers.secondary();
        if secondary && event.keystroke.modifiers.alt && key == "g" {
            self.page_input.get_or_insert_with(String::new);
            cx.notify();
            return;
        }
        if secondary && event.keystroke.modifiers.alt && key == "m" && self.text_selection.is_some()
        {
            self.request_add_annotation(window, cx);
            cx.stop_propagation();
            return;
        }
        if secondary && event.keystroke.modifiers.shift && key == "h" && self.text_selection.is_some()
        {
            self.request_add_highlight(cx);
            cx.stop_propagation();
            return;
        }
        if self.search_open {
            match key {
                "escape" => {
                    self.close_search(window, cx);
                    cx.stop_propagation();
                    return;
                }
                "enter" => {
                    if event.keystroke.modifiers.shift {
                        self.prev_match(cx);
                    } else {
                        self.next_match(cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }
        if secondary && key == "c" && self.copy_selection(cx) {
            cx.stop_propagation();
            return;
        }
        match key {
            "escape" if self.text_selection.is_some() => {
                self.clear_selection(cx);
                cx.stop_propagation();
            }
            "pagedown" => self.next_page(cx),
            "pageup" => self.prev_page(cx),
            "home" => self.go_to_page(0, cx),
            "end" => {
                let last = self.dims.len().saturating_sub(1);
                self.go_to_page(last, cx);
            }
            "=" | "+" if secondary => self.zoom_in(cx),
            "-" if secondary => self.zoom_out(cx),
            "0" if secondary => self.reset_zoom(cx),
            _ => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn prepaint_pdf_annotation_rail(
    notes: Vec<AnchoredPdfNote>,
    viewport: Bounds<Pixels>,
    allow_preview: bool,
    marker: Hsla,
    preview_id: gpui::EntityId,
    editor: &gpui::WeakEntity<crate::editor::Editor>,
    window: &mut Window,
    cx: &mut App,
) -> Vec<AnyElement> {
    let rem = window.rem_size();
    let gap = rem * 0.5;
    let right_edge = viewport.right() - px(SCROLLBAR_W + 4.0);
    let visible_notes: Vec<AnchoredPdfNote> = notes
        .into_iter()
        .filter(|note| {
            note.anchor_top + px(160.0) > viewport.top() && note.anchor_top < viewport.bottom()
        })
        .collect();
    let Some(max_page_right) = visible_notes.iter().map(|n| n.page_right).max() else {
        return Vec::new();
    };
    let available_width = right_edge - max_page_right;
    let show_text = available_width >= rem * 10.5;
    let (left, width) = if show_text {
        (
            max_page_right + gap,
            (available_width - gap).min(rem * 15.0),
        )
    } else {
        let compact = rem * 1.5;
        ((right_edge - compact).max(viewport.left()), compact)
    };
    if width <= px(0.0) {
        return Vec::new();
    }

    let mut next_top: Option<Pixels> = None;
    let mut bubbles = Vec::new();
    window.with_content_mask(Some(ContentMask { bounds: viewport }), |window| {
        for note in visible_notes {
            let anchor_top = note.anchor_top;
            let top = next_top.map_or(anchor_top, |next| anchor_top.max(next));
            if top >= viewport.bottom() {
                break;
            }
            let note_id = note.id;
            let click_editor = editor.clone();
            let menu_editor = editor.clone();
            let mut bubble = render_annotation_bubble(
                ElementId::from(("pdf-annotation-bubble", note_id as usize)),
                "pdf-annotation-bubble",
                note.note_text,
                width,
                show_text,
                allow_preview,
                marker,
                move |_, window, cx| {
                    if let Err(error) = click_editor.update(cx, |editor, cx| {
                        editor.open_pdf_annotation_editor(preview_id, note_id, window, cx);
                    }) {
                        eprintln!("打开 PDF 批注编辑框失败：{error}");
                    }
                },
                move |event, _, cx| {
                    cx.stop_propagation();
                    if let Err(error) = menu_editor.update(cx, |editor, cx| {
                        editor.open_pdf_annotation_context_menu(
                            event.position,
                            preview_id,
                            note_id,
                            cx,
                        );
                    }) {
                        eprintln!("打开 PDF 批注菜单失败：{error}");
                    }
                },
                window,
                cx,
            );
            let measured = bubble.layout_as_root(
                size(AvailableSpace::Definite(width), AvailableSpace::MaxContent),
                window,
                cx,
            );
            next_top = Some(top + measured.height + gap);
            if top + measured.height > viewport.top() {
                let origin = point(left, top);
                window.insert_hitbox(
                    Bounds::new(origin, measured),
                    HitboxBehavior::BlockMouseExceptScroll,
                );
                bubble.prepaint_at(origin, window, cx);
                bubbles.push(bubble);
            }
        }
    });
    bubbles
}
