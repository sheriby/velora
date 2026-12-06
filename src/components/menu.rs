//! 菜单的共用表现：Kit 浮层定位与旧菜单行。
//!
//! 工作区、表格与图片菜单使用 Kit PopupMenu；正文及选区工具栏尚用下方旧行渲染，
//! 在迁移完成后退役。浮层共用同一个窗口坐标与点击遮罩，避免各菜单重复计算落点。

use gpui::*;
use gpui_kit::component::menu::PopupMenu;

use crate::theme::Theme;

/// 一行里「文字」与「快捷键」之间的那段间距。算面板宽度要用同一个数，
/// 所以提成常量而不是写在这两处。
pub(crate) const MENU_ROW_GAP: f32 = 8.0;
/// 行首图标的框边。它与文字之间用的就是行内那一份 `MENU_ROW_GAP`（flex 的间距对
/// 所有相邻子节点生效），量面板宽度时也按这两个数加，不留第三个常量去漂移。
pub(crate) const MENU_ICON_SIZE: f32 = 16.0;

/// 不可用行的文字色。
///
/// `dialog_muted` 与可用行的 `dialog_secondary_button_text` 只差一档（浅色主题里
/// `#777d89` 对 `#565d68`），置灰的行在菜单里看着和可用行没差别，用户会以为
/// 「这行有 hover 坏了」而不是「这行现在不能点」。这里把它再往面板底色上压一档，
/// 让「不可用」自己有话说：置灰行不给 hover 底色，靠颜色表态。
pub(crate) fn menu_disabled_text(theme: &Theme) -> Hsla {
    theme.colors.dialog_muted.opacity(0.45)
}

/// 一行菜单项。`name` 同时用作元素 id 与测试选择器（`debug_bounds("menu-…")`），
/// 这样菜单行的几何能在测试里点名验证。视觉状态在这里定，点击由调用方接：不可用的项
/// 调用方不接 `on_click`，视觉上置灰但仍然占位——菜单宽度不能因为某一项不可用就变。
/// `icon` 给的是资产路径（`icon/editor/*.svg`），`None` 就是纯文字行；置灰时图标跟着
/// 换成 `dialog_muted`，与文字同一个口径。
pub(crate) fn menu_item(
    theme: &Theme,
    name: impl Into<SharedString>,
    label: impl Into<SharedString>,
    shortcut: Option<SharedString>,
    enabled: bool,
    danger: bool,
    submenu: bool,
    active: bool,
    icon: Option<SharedString>,
) -> Stateful<Div> {
    let name: SharedString = name.into();
    let colors = &theme.colors;
    let dimensions = &theme.dimensions;
    let typography = &theme.typography;
    let disabled_text = menu_disabled_text(theme);
    let text_color = if danger {
        colors.dialog_danger_button_bg
    } else if enabled {
        colors.dialog_secondary_button_text
    } else {
        disabled_text
    };
    let shortcut_color = if enabled {
        colors.dialog_muted
    } else {
        disabled_text
    };
    let selector = name.clone();
    let row = div()
        .h(px(dimensions.menu_item_height))
        .px(px(dimensions.menu_item_padding_x))
        .flex()
        .items_center()
        .gap(px(MENU_ROW_GAP))
        .rounded(px(dimensions.menu_item_radius))
        .bg(if active {
            colors.selection
        } else {
            gpui::transparent_black()
        })
        .text_size(px(dimensions.menu_text_size))
        .font_weight(typography.dialog_body_weight.to_font_weight())
        .text_color(text_color)
        .debug_selector(move || format!("menu-item-{selector}"))
        .children(icon.map(|icon| {
            let selector = name.clone();
            div()
                .flex_shrink_0()
                .size(px(MENU_ICON_SIZE))
                .flex()
                .items_center()
                .justify_center()
                .debug_selector(move || format!("menu-icon-{selector}"))
                .child(
                    svg()
                        .path(icon)
                        .size(px(MENU_ICON_SIZE))
                        .text_color(text_color),
                )
        }))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .child(label.into()),
        )
        .children(shortcut.map(|shortcut| {
            let selector = shortcut.clone();
            div()
                .flex_shrink_0()
                .text_color(shortcut_color)
                .debug_selector(move || format!("menu-shortcut-{selector}"))
                .child(shortcut)
        }));
    let row = if submenu {
        row.child(div().flex_shrink_0().child("›"))
    } else {
        row
    };
    if enabled {
        row.id(name)
            .hover(|this| this.bg(colors.selection))
            .active(|this| this.opacity(0.92))
            .cursor_pointer()
    } else {
        row.id(name)
    }
}

/// 分节之间的一条细线。
pub(crate) fn menu_separator(theme: &Theme) -> Div {
    let dimensions = &theme.dimensions;
    div()
        .mx(px(dimensions.menu_separator_margin_x))
        .my(px(dimensions.menu_separator_margin_y))
        .h(px(dimensions.menu_separator_height))
        .bg(theme.colors.dialog_border)
}

pub(crate) fn popup_menu_layer(
    theme: &Theme,
    id: &'static str,
    position: Point<Pixels>,
    menu: &Entity<PopupMenu>,
    window: &Window,
) -> AnyElement {
    deferred(
        anchored().child(
            div()
                .w(window.viewport_size().width)
                .h(window.viewport_size().height)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .child(
                    anchored()
                        .position(position)
                        .snap_to_window_with_margin(px(8.0))
                        .child(
                            div()
                                .id(id)
                                .debug_selector(move || id.to_owned())
                                .child(PopupMenuTypography {
                                    menu: menu.clone().into_any_element(),
                                    // Kit 的菜单行使用 text_sm（0.875 rem）。只在菜单内部
                                    // 换算 rem，让标签与正文菜单读取同一份界面字号。
                                    rem_size: px(theme.dimensions.menu_text_size) / 0.875,
                                }),
                        ),
                ),
        ),
    )
    .with_priority(gpui_kit::base::POPUP_PRIORITY)
    .into_any_element()
}

struct PopupMenuTypography {
    menu: AnyElement,
    rem_size: Pixels,
}

impl IntoElement for PopupMenuTypography {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for PopupMenuTypography {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let layout = window.with_rem_size(Some(self.rem_size), |window| {
            self.menu.request_layout(window, cx)
        });
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_rem_size(Some(self.rem_size), |window| {
            self.menu.prepaint(window, cx);
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_rem_size(Some(self.rem_size), |window| self.menu.paint(window, cx));
    }
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;
    use std::sync::{Arc, Mutex};

    use gpui::{
        AppContext, Bounds, Context, DevicePixels, Entity, Font, FontId, FontMetrics, FontRun,
        GlyphId, HeadlessAppContext, IntoElement, LineLayout, NoopTextSystem, ParentElement, Pixels,
        PlatformTextSystem, Render, RenderGlyphParams, Result, Size, TextRenderingMode, Window,
        div, point, px, size,
    };
    use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};

    use super::{Theme, menu_disabled_text, menu_item, popup_menu_layer};

    #[derive(Default)]
    struct MenuTextSizes(Mutex<Vec<(String, Pixels)>>);

    impl PlatformTextSystem for MenuTextSizes {
        fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
            NoopTextSystem.add_fonts(fonts)
        }

        fn all_font_names(&self) -> Vec<String> {
            NoopTextSystem.all_font_names()
        }

        fn font_id(&self, descriptor: &Font) -> Result<FontId> {
            NoopTextSystem.font_id(descriptor)
        }

        fn font_metrics(&self, font_id: FontId) -> FontMetrics {
            NoopTextSystem.font_metrics(font_id)
        }

        fn typographic_bounds(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Bounds<f32>> {
            NoopTextSystem.typographic_bounds(font_id, glyph_id)
        }

        fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
            NoopTextSystem.advance(font_id, glyph_id)
        }

        fn glyph_for_char(&self, font_id: FontId, character: char) -> Option<GlyphId> {
            NoopTextSystem.glyph_for_char(font_id, character)
        }

        fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
            NoopTextSystem.glyph_raster_bounds(params)
        }

        fn rasterize_glyph(
            &self,
            params: &RenderGlyphParams,
            bounds: Bounds<DevicePixels>,
        ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
            NoopTextSystem.rasterize_glyph(params, bounds)
        }

        fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
            self.0.lock().unwrap().push((text.to_owned(), font_size));
            NoopTextSystem.layout_line(text, font_size, runs)
        }

        fn recommended_rendering_mode(&self, font_id: FontId, font_size: Pixels) -> TextRenderingMode {
            NoopTextSystem.recommended_rendering_mode(font_id, font_size)
        }
    }

    struct MenuTypographyPreview {
        popup: Entity<PopupMenu>,
        theme: Theme,
    }

    impl Render for MenuTypographyPreview {
        fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .child(menu_item(
                    &self.theme, "document", "正文菜单", None, true, false, false, false, None,
                ))
                .child(popup_menu_layer(
                    &self.theme,
                    "popup-font-probe",
                    point(px(80.0), px(80.0)),
                    &self.popup,
                    window,
                ))
        }
    }

    #[test]
    fn popup_and_document_menu_labels_use_the_same_font_size() {
        let mut theme = Theme::light_theme();
        for menu_text_size in [theme.dimensions.menu_text_size, 15.0] {
            theme.dimensions.menu_text_size = menu_text_size;
            let text_system = Arc::new(MenuTextSizes::default());
            let mut app = HeadlessAppContext::new(text_system.clone());
            app.update(crate::components::init);
            let window = app
                .open_window(size(px(600.0), px(400.0)), |window, cx| {
                    let popup = PopupMenu::build(window, cx, |menu, _, _| {
                        menu.item(PopupMenuItem::new("工作区菜单"))
                    });
                    cx.new(|_| MenuTypographyPreview { popup, theme: theme.clone() })
                })
                .unwrap();
            app.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx))
                .unwrap();

            let sizes = text_system.0.lock().unwrap();
            for label in ["正文菜单", "工作区菜单"] {
                let size = sizes.iter().find(|(text, _)| text == label).map(|(_, size)| *size);
                assert_eq!(size, Some(px(menu_text_size)), "{label}的字形布局字号不一致");
            }
        }
    }

    /// 把颜色按自身 alpha 叠到面板底色上算相对亮度。
    fn luminance_over_surface(theme: &Theme, color: gpui::Hsla) -> f32 {
        let foreground = color.to_rgb();
        let surface = theme.colors.dialog_surface.to_rgb();
        let alpha = foreground.a;
        let blend = |front: f32, back: f32| front * alpha + back * (1.0 - alpha);
        0.2126 * blend(foreground.r, surface.r)
            + 0.7152 * blend(foreground.g, surface.g)
            + 0.0722 * blend(foreground.b, surface.b)
    }

    /// 置灰行的颜色要与可用行拉开肉眼可见的差距。
    ///
    /// 只差一档（`dialog_muted` 对 `dialog_secondary_button_text`）时，用户看到的是
    /// 「这行没有 hover 反馈」，而不是「这行现在不能点」——菜单里没有别的线索。
    #[test]
    fn disabled_menu_rows_read_dimmer_than_enabled_ones() {
        for theme in [Theme::default_theme(), Theme::light_theme()] {
            let disabled = luminance_over_surface(&theme, menu_disabled_text(&theme));
            let enabled =
                luminance_over_surface(&theme, theme.colors.dialog_secondary_button_text);
            let gap = (enabled - disabled).abs();
            assert!(
                gap >= 0.12,
                "置灰色与可用色的亮度差只有 {gap:.3}，菜单里看不出哪行不能点"
            );
        }
    }
}
