//! Editor window rendering: centered scrollable block column,
//! unsaved-changes overlay dialog, custom scrollbar, and deferred
//! operations (focus, scroll, save, window title).

use std::time::Instant;

#[cfg(test)]
pub(crate) mod stride_probe {
    thread_local! { static ROWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
    pub(crate) fn add(rows: usize) { ROWS.set(ROWS.get() + rows); }
    pub(crate) fn rows() -> usize { ROWS.get() }
}

pub(super) use gpui::*;

pub(super) use super::{Editor, InfoDialogKind, MountedRun, ScrollPlacement, tree::VisibleTreeAnchors};
pub(super) use crate::app_menu::{dispatch_menu_action_for_editor, welcome_recent_entries};
pub(super) use crate::components::CalloutVariant;
pub(super) use crate::components::{AddLanguageConfig, AddThemeConfig, Block, BlockKind, NoRecentFiles};
pub(super) use crate::i18n::{I18nManager, I18nStrings};
pub(super) use crate::theme::{Theme, ThemeDimensions, ThemeManager};
pub(super) use crate::window_chrome::{
    TITLEBAR_MENU_ICON, custom_titlebar_height, render_custom_titlebar,
};

pub(crate) const ABOUT_GITHUB_URL: &str = "https://github.com/sheriby/velora";

/// Rows within this many pixels of the viewport stay mounted, so a fast flick
/// paints them before they scroll in instead of showing a blank edge.
const RENDER_OVERDRAW_PX: f32 = 800.0;

/// 冷启动续挂的帧数上限：行高被低估时一帧挂不满视口，最多再排这么多帧，
/// 避免估不准时每帧重排。8 帧 ≈ 130ms。
const COLD_FILL_MAX_FRAMES: u8 = 8;

pub(crate) fn open_about_github_url(cx: &mut App) {
    cx.open_url(ABOUT_GITHUB_URL);
}

pub(in crate::editor) fn editor_text_font(family: &str) -> Font {
    // FontFallbacks is internally `Arc<Vec<String>>` — building it once
    // per process and Arc-cloning per render is the right shape, since
    // editor_text_font() is called from Editor::render on every frame.
    static FALLBACKS: std::sync::OnceLock<FontFallbacks> = std::sync::OnceLock::new();
    let fallbacks = FALLBACKS
        .get_or_init(|| {
            FontFallbacks::from_fonts(tibetan_font_fallbacks_for_target_os(std::env::consts::OS))
        })
        .clone();
    let mut font = font(family.to_string());
    font.fallbacks = Some(fallbacks);
    font
}

fn tibetan_font_fallbacks_for_target_os(target_os: &str) -> Vec<String> {
    let families = match target_os {
        "windows" => &[
            "Microsoft Himalaya",
            "Noto Serif Tibetan",
            "Noto Sans Tibetan",
            "BabelStone Tibetan",
        ][..],
        "macos" => &["Kailasa", "Noto Serif Tibetan", "Noto Sans Tibetan"][..],
        _ => &[
            "Noto Serif Tibetan",
            "Noto Sans Tibetan",
            "Microsoft Himalaya",
            "Kailasa",
            "BabelStone Tibetan",
        ][..],
    };
    families
        .iter()
        .map(|family| (*family).to_string())
        .collect()
}

/// Adjacent-row metadata used to collapse spacing inside visual groups.
///
/// 同一份数据也是折叠过滤的廉价闸门：`heading_level` 决定要不要读实体看折叠状态，
/// `is_toc` / `had_toc` 决定要不要为一个 `[TOC]` 块算目录条目。可见列表同步时
/// 顺手记下（见 `DocumentTree::sync_block_list`），行计划重建就不再逐块读实体。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RenderedRowSpacingInfo {
    pub(crate) quote_group_anchor: Option<uuid::Uuid>,
    pub(crate) visible_quote_group_anchor: Option<uuid::Uuid>,
    pub(crate) callout_anchor: Option<uuid::Uuid>,
    pub(crate) callout_variant: Option<CalloutVariant>,
    pub(crate) is_callout_header: bool,
    pub(crate) footnote_anchor: Option<uuid::Uuid>,
    pub(crate) is_footnote_header: bool,
    pub(crate) heading_level: Option<u8>,
    pub(crate) is_list_item: bool,
    /// 这一块的显示文本是不是 `[TOC]`（同步那趟从块上读出来的）。
    pub(crate) is_toc: bool,
    /// 这一块手上是不是挂着目录条目（上一趟 `[TOC]` 留下的，需要清掉）。
    pub(crate) had_toc: bool,
    pub(crate) dynamic_height: bool,
    pub(crate) source_document_lines: usize,
}

impl RenderedRowSpacingInfo {
    /// 由可见列表同步那一趟刚算出来的锚点构造。字段取自**本次**计算而不是块上
    /// 的旧值——同一趟里旧值还没写回块。
    pub(crate) fn from_visible_tree_sync(
        kind: &BlockKind,
        anchors: VisibleTreeAnchors,
        is_toc: bool,
        had_toc: bool,
        dynamic_height: bool,
        source_document_lines: usize,
    ) -> Self {
        Self {
            quote_group_anchor: anchors.quote_group_anchor,
            visible_quote_group_anchor: anchors.visible_quote_group_anchor,
            callout_anchor: anchors.callout_anchor,
            callout_variant: anchors.callout_variant,
            is_callout_header: kind.is_callout(),
            footnote_anchor: anchors.footnote_anchor,
            is_footnote_header: kind.is_footnote_definition(),
            heading_level: match kind {
                BlockKind::Heading { level } => Some(*level),
                _ => None,
            },
            is_list_item: kind.is_list_item(),
            is_toc,
            had_toc,
            dynamic_height,
            source_document_lines,
        }
    }
}

/// 行高会随挂载而变化。树状数组只更新覆盖被量高行的节点，按偏移定位也走同一棵树。
/// 累计值用 f64，避免长文档的总高度吃掉亚像素变化。
pub(super) struct RowHeightIndex {
    sums: Vec<f64>,
}

impl RowHeightIndex {
    pub(super) fn new(heights: impl IntoIterator<Item = f32>) -> Self {
        let mut sums: Vec<_> = std::iter::once(0.0)
            .chain(heights.into_iter().map(f64::from))
            .collect();
        for position in 1..sums.len() {
            let parent = position + Self::covered_rows(position);
            if let Some(value) = sums.get(position).copied()
                && let Some(total) = sums.get_mut(parent)
            {
                *total += value;
            }
        }
        #[cfg(test)]
        stride_probe::add(sums.len() - 1);
        Self { sums }
    }

    fn covered_rows(position: usize) -> usize {
        position & position.wrapping_neg()
    }

    pub(super) fn row_count(&self) -> usize {
        self.sums.len() - 1
    }

    fn prefix_sum(&self, mut rows: usize) -> f64 {
        let mut total = 0.0;
        while rows > 0 {
            total += self.sums.get(rows).copied().unwrap_or_default();
            rows -= Self::covered_rows(rows);
        }
        total
    }

    pub(super) fn offset_at(&self, row: usize) -> Option<f32> {
        (row <= self.row_count()).then(|| self.prefix_sum(row) as f32)
    }

    /// 前缀偏移单调。每次试接一段合计，逐步缩小可跳过的行数。
    pub(super) fn last_matching_prefix(&self, matches: impl Fn(f32) -> bool) -> Option<usize> {
        if !matches(0.0) {
            return None;
        }
        let rows = self.row_count();
        if rows == 0 {
            return Some(0);
        }
        let mut step = 1usize << rows.ilog2();
        let mut position = 0;
        let mut total = 0.0;
        while step > 0 {
            let next = position + step;
            if let Some(value) = self.sums.get(next)
                && matches((total + value) as f32)
            {
                position = next;
                total += value;
            }
            step >>= 1;
        }
        Some(position)
    }

    fn append(&mut self, heights: impl IntoIterator<Item = f32>) {
        for height in heights {
            let position = self.sums.len();
            let start = position - Self::covered_rows(position);
            let previous = self.prefix_sum(position - 1) - self.prefix_sum(start);
            self.sums.push(previous + f64::from(height));
            #[cfg(test)]
            stride_probe::add(1);
        }
    }

    fn replace(&mut self, row: usize, previous: f32, height: f32) {
        if previous == height {
            return;
        }
        let delta = f64::from(height) - f64::from(previous);
        let mut position = row + 1;
        while let Some(total) = self.sums.get_mut(position) {
            *total += delta;
            #[cfg(test)]
            stride_probe::add(1);
            position += Self::covered_rows(position);
        }
    }
}

pub(crate) struct StridePrefix {
    pub(super) nonnegative: RowHeightIndex,
    pub(super) positive: RowHeightIndex,
}

impl StridePrefix {
    fn new(strides: &[f32]) -> Self {
        Self {
            nonnegative: RowHeightIndex::new(strides.iter().map(|stride| stride.max(0.0))),
            positive: RowHeightIndex::new(strides.iter().map(|stride| stride.max(1.0))),
        }
    }

    fn append(&mut self, strides: &[f32]) {
        self.nonnegative.append(strides.iter().map(|stride| stride.max(0.0)));
        self.positive.append(strides.iter().map(|stride| stride.max(1.0)));
    }

    fn replace(&mut self, row: usize, previous: f32, stride: f32) {
        self.nonnegative.replace(row, previous.max(0.0), stride.max(0.0));
        self.positive.replace(row, previous.max(1.0), stride.max(1.0));
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static PLANNED_VISIBLE_BLOCKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// P4b：行结构计划——折叠过滤与分组扫描的一次性产物，按
/// (行元数据版本, fold_state_version, toc 版本, 渲染模式) 缓存。未变更帧直接
/// 复用，不再对全文档做逐块实体读取；元素只在行真正挂载时构建。
/// 行元数据版本见 [`DocumentTree::row_meta_version`](crate::editor::tree)。
pub(crate) struct RenderedRowPlan {
    pub row_meta_version: u64,
    pub fold_version: u64,
    pub toc_version: u64,
    pub rendered_mode: bool,
    pub block_gap: f32,
    /// 可见块数：渐进导入（G8）每步只 append + notify，不推进
    /// 行元数据版本（append 会推进）——键里必须带块数，续建出的新块才会渲染。
    pub visible_len: usize,
    /// 生效正文字号（设置 + ⌘± 缩放派生）。量出的行高只对该字号成立，
    /// 键里必须带它：缩放只改 theme.typography，其它键都不动。
    pub text_size: f32,
    pub rows: Vec<RenderedRowPlanRow>,
    /// P7：行元数据预计算（普通行距/起始下标/行首 id），未变更帧零重算。
    pub visible_starts: Vec<usize>,
    pub gaps: Vec<f32>,
    pub first_ids: Vec<EntityId>,
    /// 每行 footprint；学习更新原地写回，未变更帧免 160k 次哈希查找。
    strides: std::rc::Rc<std::cell::RefCell<Vec<f32>>>,
    /// 滚动条坐标使用固定的行权重；首次测量行高只改变布局，不改变文档进度。
    pub scrollbar_strides: std::cell::RefCell<Vec<f32>>,
    pub(super) scrollbar_prefix: std::cell::RefCell<RowHeightIndex>,
    stride_prefix: std::cell::RefCell<StridePrefix>,
}

impl RenderedRowPlan {
    fn append(&mut self, mut suffix: Self) {
        if let (Some(previous), Some(next), Some(gap)) = (
            self.rows.last(),
            suffix.rows.first(),
            suffix.gaps.first_mut(),
        ) {
            *gap = rendered_row_top_gap(
                Some(previous.last_spacing()),
                next.first_spacing(),
                self.block_gap,
                self.rendered_mode,
            );
        }
        self.rows.append(&mut suffix.rows);
        self.visible_starts.append(&mut suffix.visible_starts);
        self.gaps.append(&mut suffix.gaps);
        self.first_ids.append(&mut suffix.first_ids);
        let mut appended_strides = suffix.strides.borrow_mut();
        self.stride_prefix.get_mut().append(&appended_strides);
        self.strides.borrow_mut().append(&mut appended_strides);
        let appended_weights = suffix.scrollbar_strides.get_mut();
        self.scrollbar_prefix.get_mut().append(appended_weights.iter().map(|weight| weight.max(1.0)));
        self.scrollbar_strides.get_mut().append(appended_weights);
        self.row_meta_version = suffix.row_meta_version;
        self.visible_len = suffix.visible_len;
    }

    pub(super) fn strides(&self) -> std::cell::Ref<'_, Vec<f32>> {
        self.strides.borrow()
    }

    pub(super) fn stride_prefix(&self) -> std::cell::Ref<'_, StridePrefix> {
        self.stride_prefix.borrow()
    }

    pub(super) fn set_stride(&self, row: usize, stride: f32) {
        if let Some(previous) = self.strides.borrow_mut().get_mut(row)
            && *previous != stride
        {
            let old_stride = std::mem::replace(previous, stride);
            self.stride_prefix.borrow_mut().replace(row, old_stride, stride);

            // 源码分块按行数维持稳定权重；图片、表格等渲染行则必须把实测高度
            // 传给滚动条，否则首次排版后的真实高度永远不会进入拖动映射。
            if self.rows.get(row).is_some_and(RenderedRowPlanRow::has_dynamic_height)
                && let Some(weight) = self.scrollbar_strides.borrow_mut().get_mut(row)
            {
                let previous_weight = std::mem::replace(weight, stride);
                self.scrollbar_prefix.borrow_mut().replace(row, previous_weight.max(1.0), stride.max(1.0));
            }
        }
    }

    pub(super) fn fill_strides(&self, stride: f32) {
        self.strides.borrow_mut().fill(stride);
        *self.stride_prefix.borrow_mut() = StridePrefix::new(&self.strides.borrow());
    }

    pub(super) fn reset_scrollbar_strides(&self, estimate: f32) {
        let strides = self.strides.borrow();
        let mut scrollbar_strides = self.scrollbar_strides.borrow_mut();
        for (row, weight) in scrollbar_strides.iter_mut().enumerate() {
            *weight = self
                .rows
                .get(row)
                .map(|row_plan| {
                    let source_lines = row_plan.first_spacing().source_document_lines;
                    if source_lines > 0 {
                        estimate * source_lines as f32
                    } else {
                        strides.get(row).copied().unwrap_or(estimate)
                    }
                })
                .unwrap_or(estimate);
        }
        *self.scrollbar_prefix.borrow_mut() =
            RowHeightIndex::new(scrollbar_strides.iter().map(|weight| weight.max(1.0)));
    }
}

pub(crate) struct RenderedRowPlanRow {
    /// 行首块在可见块序列中的下标（透明度/窗口计算用）。
    pub visible_start: usize,
    pub visible_end: usize,
    pub first_id: EntityId,
    pub dynamic_height: bool,
    pub body: RenderedRowBody,
}

pub(crate) enum RenderedRowBody {
    Ordinary {
        entity: Entity<Block>,
        spacing: RenderedRowSpacingInfo,
    },
    /// Callout 组（callout_variant = Some）或独立脚注组（None）。成员自带
    /// 行距信息与锚点，元素构建推迟到行挂载时。
    Group {
        callout_variant: Option<CalloutVariant>,
        members: Vec<RenderedGroupMember>,
    },
}

pub(crate) struct RenderedGroupMember {
    pub entity: Entity<Block>,
    pub spacing: RenderedRowSpacingInfo,
}

impl RenderedRowPlanRow {
    fn has_dynamic_height(&self) -> bool {
        self.dynamic_height
    }

    pub(super) fn entities(&self) -> impl Iterator<Item = &Entity<Block>> {
        let (ordinary, members): (Option<&Entity<Block>>, &[RenderedGroupMember]) = match &self.body {
            RenderedRowBody::Ordinary { entity, .. } => (Some(entity), &[]),
            RenderedRowBody::Group { members, .. } => (None, members),
        };
        ordinary.into_iter().chain(members.iter().map(|member| &member.entity))
    }

    pub(crate) fn first_spacing(&self) -> RenderedRowSpacingInfo {
        match &self.body {
            RenderedRowBody::Ordinary { spacing, .. } => *spacing,
            RenderedRowBody::Group { members, .. } => members[0].spacing,
        }
    }

    fn last_spacing(&self) -> RenderedRowSpacingInfo {
        match &self.body {
            RenderedRowBody::Ordinary { spacing, .. } => *spacing,
            RenderedRowBody::Group { members, .. } => members
                .last()
                .map(|member| member.spacing)
                .unwrap_or_default(),
        }
    }
}

fn rendered_row_top_gap(
    previous: Option<RenderedRowSpacingInfo>,
    current: RenderedRowSpacingInfo,
    default_gap: f32,
    rendered_mode: bool,
) -> f32 {
    let Some(previous) = previous else {
        return 0.0;
    };

    if previous.quote_group_anchor.is_some()
        && previous.quote_group_anchor == current.quote_group_anchor
    {
        return 0.0;
    }
    if !rendered_mode {
        // 源码模式的根块是缓冲区的连续切片：块边界就是一个换行，加任何段间距
        // 都会让行距变成「行高 + gap」，看着像同一份文本被撑开。
        return 0.0;
    }

    if let Some(level) = current.heading_level {
        default_gap
            * match level {
                1 => 2.4,
                2 => 1.9,
                3 => 1.5,
                _ => 1.25,
            }
    } else if previous.heading_level.is_some() {
        default_gap * 0.75
    } else if previous.is_list_item && current.is_list_item {
        default_gap * 0.5
    } else {
        default_gap
    }
}

fn focus_mode_row_opacity(
    active: bool,
    focused_visible_index: Option<usize>,
    start: usize,
    end: usize,
) -> f32 {
    if !active || focused_visible_index.is_none_or(|index| (start..end).contains(&index)) {
        1.0
    } else {
        0.38
    }
}

fn typewriter_target_scroll_offset(
    current_offset: f32,
    viewport_center: f32,
    caret_center: f32,
    max_offset: f32,
) -> f32 {
    (current_offset + viewport_center - caret_center).clamp(-max_offset.max(0.0), 0.0)
}

fn callout_colors(variant: CalloutVariant, theme: &Theme) -> (Hsla, Hsla) {
    let c = &theme.colors;
    match variant {
        CalloutVariant::Note => (c.callout_note_border, c.callout_note_bg),
        CalloutVariant::Tip => (c.callout_tip_border, c.callout_tip_bg),
        CalloutVariant::Important => (c.callout_important_border, c.callout_important_bg),
        CalloutVariant::Warning => (c.callout_warning_border, c.callout_warning_bg),
        CalloutVariant::Caution => (c.callout_caution_border, c.callout_caution_bg),
    }
}

fn callout_row_top_gap(
    previous: Option<RenderedRowSpacingInfo>,
    current: RenderedRowSpacingInfo,
    dimensions: &ThemeDimensions,
) -> f32 {
    let Some(previous) = previous else {
        return 0.0;
    };

    if previous.visible_quote_group_anchor.is_some()
        && previous.visible_quote_group_anchor == current.visible_quote_group_anchor
    {
        return 0.0;
    }

    if previous.is_callout_header {
        dimensions.callout_header_margin_bottom
    } else {
        dimensions.callout_body_gap
    }
}

fn footnote_row_top_gap(previous: Option<RenderedRowSpacingInfo>, default_gap: f32) -> f32 {
    let Some(previous) = previous else {
        return 0.0;
    };

    if previous.is_footnote_header {
        default_gap * 0.75
    } else {
        default_gap
    }
}

fn is_wide_menu_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x1100..=0x11ff
            | 0x2e80..=0xa4cf
            | 0xac00..=0xd7a3
            | 0xf900..=0xfaff
            | 0xfe10..=0xfe6f
            | 0xff00..=0xff60
            | 0xffe0..=0xffe6
    )
}

pub(crate) fn estimated_menu_label_width(label: &str, text_size: f32) -> f32 {
    label
        .chars()
        .map(|ch| {
            if ch.is_ascii_whitespace() {
                text_size * 0.35
            } else if ch.is_ascii_punctuation() {
                text_size * 0.45
            } else if ch.is_ascii() {
                text_size * 0.62
            } else if is_wide_menu_char(ch) {
                // 全角字的实际前进宽度比字号略大（回落字体与逐字取整都会多出来一点），
                // 按整 1em 估会短半个字，中文菜单最后一行就被 `.truncate()` 切掉一角。
                text_size * 1.06
            } else {
                text_size * 0.85
            }
        })
        .sum()
}

fn menu_bar_button_width(label: &str, dimensions: &ThemeDimensions) -> f32 {
    let content_width = estimated_menu_label_width(label, dimensions.menu_text_size)
        + dimensions.menu_bar_button_padding_x * 2.0;
    dimensions.menu_bar_button_width.max(content_width.ceil())
}

fn supports_in_window_menu_for_target_os(target_os: &str) -> bool {
    target_os != "macos"
}

fn supports_in_window_menu() -> bool {
    supports_in_window_menu_for_target_os(std::env::consts::OS)
}

/// 是否单独渲染那一行菜单栏（文件/导出/语言/主题）。Windows 上不渲染：改用标题栏
/// 左侧的汉堡按钮 + 竖列菜单，省出一整行高度。
fn supports_menu_bar_row_for_target_os(target_os: &str) -> bool {
    supports_in_window_menu_for_target_os(target_os) && target_os != "windows"
}

fn supports_menu_bar_row() -> bool {
    supports_menu_bar_row_for_target_os(std::env::consts::OS)
}

/// 一级菜单是否由标题栏的汉堡按钮承载（目前只有 Windows）。
fn supports_hamburger_menu_for_target_os(target_os: &str) -> bool {
    supports_in_window_menu_for_target_os(target_os) && target_os == "windows"
}

pub(super) fn supports_hamburger_menu() -> bool {
    supports_hamburger_menu_for_target_os(std::env::consts::OS)
}

fn in_window_menu_bar_height_for_target_os(
    target_os: &str,
    has_menus: bool,
    dimensions: &ThemeDimensions,
) -> f32 {
    if has_menus && supports_menu_bar_row_for_target_os(target_os) {
        dimensions.menu_bar_height
    } else {
        0.0
    }
}

fn menu_panel_left<S: AsRef<str>>(
    open_index: usize,
    menu_labels: &[S],
    dimensions: &ThemeDimensions,
) -> f32 {
    let prior_width: f32 = menu_labels
        .iter()
        .take(open_index)
        .map(|label| menu_bar_button_width(label.as_ref(), dimensions))
        .sum();
    dimensions.menu_bar_padding_x + prior_width + dimensions.menu_bar_gap * open_index as f32
}

fn menu_panel_width_for_labels<S: AsRef<str>>(labels: &[S], dimensions: &ThemeDimensions) -> f32 {
    let widest_label = labels
        .iter()
        .map(|label| estimated_menu_label_width(label.as_ref(), dimensions.menu_text_size))
        .fold(0.0, f32::max);
    let content_width = widest_label + dimensions.menu_item_padding_x * 2.0;
    dimensions.menu_panel_width.max(content_width.ceil())
}

fn owned_menu_item_labels(items: &[OwnedMenuItem]) -> Vec<String> {
    items
        .iter()
        .filter_map(|item| match item {
            OwnedMenuItem::Action { name, .. } => Some(name.to_string()),
            OwnedMenuItem::Submenu(menu) => Some(menu.name.to_string()),
            OwnedMenuItem::SystemMenu(menu) => Some(menu.name.to_string()),
            OwnedMenuItem::Separator => None,
        })
        .collect()
}

fn menu_item_visual_height(item: &OwnedMenuItem, dimensions: &ThemeDimensions) -> f32 {
    match item {
        OwnedMenuItem::Separator => {
            dimensions.menu_separator_height + dimensions.menu_separator_margin_y * 2.0
        }
        OwnedMenuItem::Action { .. } | OwnedMenuItem::Submenu(_) | OwnedMenuItem::SystemMenu(_) => {
            dimensions.menu_item_height
        }
    }
}

const SCROLLABLE_IMPORT_MENU_VISIBLE_ITEMS: usize = 12;

fn menu_items_visual_height_with_gaps(
    items: &[OwnedMenuItem],
    dimensions: &ThemeDimensions,
) -> f32 {
    if items.is_empty() {
        return 0.0;
    }

    let items_height: f32 = items
        .iter()
        .map(|item| menu_item_visual_height(item, dimensions))
        .sum();
    items_height + dimensions.menu_panel_gap * items.len().saturating_sub(1) as f32
}

fn import_menu_split_index(items: &[OwnedMenuItem]) -> Option<usize> {
    let [
        prefix @ ..,
        OwnedMenuItem::Separator,
        OwnedMenuItem::Action { action, .. },
    ] = items
    else {
        return None;
    };

    if action.as_ref().as_any().is::<AddThemeConfig>()
        || action.as_ref().as_any().is::<AddLanguageConfig>()
    {
        Some(prefix.len())
    } else {
        None
    }
}

fn scrollable_import_menu_scroll_height(
    scroll_items: &[OwnedMenuItem],
    footer_items: &[OwnedMenuItem],
    viewport_height: f32,
    top_offset: f32,
    dimensions: &ThemeDimensions,
) -> f32 {
    let visible_count = scroll_items.len().min(SCROLLABLE_IMPORT_MENU_VISIBLE_ITEMS);
    if visible_count == 0 {
        return 0.0;
    }

    let default_height =
        menu_items_visual_height_with_gaps(&scroll_items[..visible_count], dimensions);
    let footer_height = menu_items_visual_height_with_gaps(footer_items, dimensions);
    let footer_gap = if footer_items.is_empty() {
        0.0
    } else {
        dimensions.menu_panel_gap
    };
    let available_height = viewport_height
        - top_offset
        - dimensions.menu_panel_top
        - dimensions.menu_panel_padding * 2.0
        - footer_height
        - footer_gap
        - 8.0;
    let min_height = dimensions.menu_item_height.min(default_height).max(1.0);

    default_height.min(available_height.max(min_height))
}

fn submenu_panel_top(
    items: &[OwnedMenuItem],
    item_index: usize,
    dimensions: &ThemeDimensions,
) -> f32 {
    let prior_items_height: f32 = items
        .iter()
        .take(item_index)
        .map(|item| menu_item_visual_height(item, dimensions))
        .sum();
    let prior_gaps = dimensions.menu_panel_gap * item_index as f32;
    dimensions.menu_panel_top + dimensions.menu_panel_padding + prior_items_height + prior_gaps
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct MenuSubmenuBridgeGeometry {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
}

fn submenu_bridge_geometry<T: AsRef<str>>(
    main_panel_left: f32,
    items: &[OwnedMenuItem],
    item_index: usize,
    submenu_labels: &[T],
    dimensions: &ThemeDimensions,
) -> Option<MenuSubmenuBridgeGeometry> {
    let item = items.get(item_index)?;
    let main_panel_width = menu_panel_width_for_labels(&owned_menu_item_labels(items), dimensions);
    let submenu_width = menu_panel_width_for_labels(submenu_labels, dimensions);
    let vertical_tolerance = dimensions.menu_panel_padding + dimensions.menu_panel_gap;
    let item_top = submenu_panel_top(items, item_index, dimensions);
    let top = (item_top - vertical_tolerance).max(dimensions.menu_panel_top);
    Some(MenuSubmenuBridgeGeometry {
        left: main_panel_left + main_panel_width,
        top,
        width: dimensions.menu_panel_gap + submenu_width,
        height: menu_item_visual_height(item, dimensions) + vertical_tolerance * 2.0,
    })
}

/// 菜单面板的锚点（窗口坐标）：一级面板画在哪。横向菜单栏模式下它由按钮位置算出，
/// 汉堡模式下由列表宽度与被划过的行算出。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MenuPanelOrigin {
    panel_left: f32,
    panel_top: f32,
}

/// 汉堡列表面板的顶端 y：紧紧跟在按钮下沿后面（默认主题：按钮底 30 + 2 = 32px）。
///
/// 不能用 `menu_panel_top`（默认 30px）——那是给「菜单栏那一行」算偏移用的，
/// 从标题栏下沿再加 30px 就是白白空一大截（用户报的那个间距）。
/// 也不能用「标题栏下沿」：标题栏比按钮高时，空出来的部分全变成图标与列表之间的缝。
/// 这里只跟按钮高度和一个 gap 有关，主题把标题栏调多高都不会拉开。
fn hamburger_menu_panel_top(titlebar_height: f32, dimensions: &ThemeDimensions) -> f32 {
    (titlebar_height + dimensions.menu_bar_button_height) / 2.0 + dimensions.menu_bar_gap
}

/// 子菜单的条目标签与面板宽（悬停哪个子菜单取哪一条）。
pub(crate) struct WindowSubmenuMetrics {
    pub(crate) labels: Vec<SharedString>,
    pub(crate) panel_width: f32,
}

/// 窗内菜单每帧都要的派生量：一级标签、按钮宽、汉堡列表标签与列宽、
/// 各子菜单标签与宽度。只依赖（菜单树代数, 主题尺寸, 语言），打开菜单/
/// 悬停换帧时不该重算。
pub(crate) struct WindowMenuMetrics {
    pub(crate) labels: Vec<SharedString>,
    pub(crate) button_widths: Vec<f32>,
    pub(crate) hamburger_labels: Vec<SharedString>,
    pub(crate) hamburger_list_width: f32,
    /// 一级菜单各自的面板宽度（按菜单树顺序）。
    pub(crate) item_panel_widths: Vec<f32>,
    /// 一级菜单各条目里，子菜单对应位置上的标签与宽度；非子菜单为 None。
    pub(crate) submenus: Vec<Vec<Option<WindowSubmenuMetrics>>>,
}

pub(crate) fn build_window_menu_metrics(
    menus: &[OwnedMenu],
    strings: &I18nStrings,
    dimensions: &ThemeDimensions,
) -> WindowMenuMetrics {
    let labels: Vec<SharedString> = menus.iter().map(|menu| menu.name.clone()).collect();
    let button_widths = labels
        .iter()
        .map(|label| menu_bar_button_width(label, dimensions))
        .collect();
    let hamburger_labels = hamburger_menu_labels(menus, strings);
    let hamburger_list_width = menu_panel_width_for_labels(&hamburger_labels, dimensions);
    let item_panel_widths = menus
        .iter()
        .map(|menu| {
            let labels = owned_menu_item_labels(&menu.items);
            menu_panel_width_for_labels(&labels, dimensions)
        })
        .collect();
    let submenus = menus
        .iter()
        .map(|menu| {
            menu.items
                .iter()
                .map(|item| match item {
                    OwnedMenuItem::Submenu(submenu) => {
                        let labels = owned_menu_item_labels(&submenu.items);
                        let panel_width = menu_panel_width_for_labels(&labels, dimensions);
                        Some(WindowSubmenuMetrics {
                            labels: labels.into_iter().map(SharedString::from).collect(),
                            panel_width,
                        })
                    }
                    _ => None,
                })
                .collect()
        })
        .collect();
    WindowMenuMetrics {
        labels,
        button_widths,
        hamburger_labels,
        hamburger_list_width,
        item_panel_widths,
        submenus,
    }
}

type WindowMenuMetricsCache =
    std::cell::RefCell<Option<(u64, u64, String, std::rc::Rc<WindowMenuMetrics>)>>;

pub(super) fn refresh_window_menu_metrics_cache(
    cache: &WindowMenuMetricsCache,
    menu_generation: u64,
    theme_generation: u64,
    language: &str,
    build: impl FnOnce() -> WindowMenuMetrics,
) -> std::rc::Rc<WindowMenuMetrics> {
    if let Some((cached_menu, cached_theme, cached_language, metrics)) = cache.borrow().as_ref()
        && *cached_menu == menu_generation
        && *cached_theme == theme_generation
        && cached_language == language
    {
        return metrics.clone();
    }
    let metrics = std::rc::Rc::new(build());
    *cache.borrow_mut() = Some((
        menu_generation,
        theme_generation,
        language.to_string(),
        metrics.clone(),
    ));
    metrics
}

pub(super) fn hamburger_menu_labels(menus: &[OwnedMenu], strings: &I18nStrings) -> Vec<SharedString> {
    menus.iter().map(|menu| menu.name.clone())
        .chain(crate::commands::hamburger_root_commands().map(|command| command.label(strings).into()))
        .collect()
}

/// 汉堡列表里第 `index` 行的顶端 y。行高与间距跟条目面板里的行保持一致
/// （`menu_item_height` + `menu_panel_gap`），这样展开的条目面板能跟被划过的行对齐。
fn hamburger_menu_row_top(
    index: usize,
    titlebar_height: f32,
    dimensions: &ThemeDimensions,
) -> f32 {
    hamburger_menu_panel_top(titlebar_height, dimensions)
        + dimensions.menu_panel_padding
        + index as f32 * (dimensions.menu_item_height + dimensions.menu_panel_gap)
}

/// 汉堡模式下，第 `index` 个菜单的条目面板该画在哪：贴在列表右侧、与它那一行对齐。
pub(super) fn hamburger_menu_item_panel_origin(
    index: usize,
    titlebar_height: f32,
    list_width: f32,
    dimensions: &ThemeDimensions,
) -> MenuPanelOrigin {
    MenuPanelOrigin {
        panel_left: dimensions.menu_bar_padding_x + list_width + dimensions.menu_panel_gap,
        // 面板自身的 padding 与 menu_panel_top 要和行的位置对消，让第一行正好落在
        // 被划过的列表行上（面板绘制 y = panel_top + menu_panel_top，内容再 + padding）。
        panel_top: hamburger_menu_row_top(index, titlebar_height, dimensions)
            - dimensions.menu_panel_padding
            - dimensions.menu_panel_top,
    }
}

fn footnote_group_shell(
    children: Vec<AnyElement>,
    theme: &Theme,
    dimensions: &ThemeDimensions,
) -> AnyElement {
    div()
        .w_full()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap(px(0.0))
        .px(px(dimensions.footnote_padding_x))
        .py(px(dimensions.footnote_padding_y))
        .rounded(px(dimensions.footnote_radius))
        .border(px(1.0))
        .border_color(theme.colors.footnote_border)
        .bg(theme.colors.footnote_bg)
        .children(children)
        .into_any_element()
}

impl Editor {
    /// 渲染用主题：派生主题 + 界面字号。派生主题（含字号/缩放指纹）不变时
    /// 复用上次的结果，避免每帧深拷整份 Theme。
    pub(super) fn cached_paint_theme(
        &self,
        layout_theme: &std::sync::Arc<crate::theme::Theme>,
        cx: &App,
    ) -> std::sync::Arc<crate::theme::Theme> {
        if let Some((derived, with_ui)) = self.paint_theme_cache.borrow().as_ref()
            && std::sync::Arc::ptr_eq(derived, layout_theme)
        {
            return with_ui.clone();
        }
        let mut theme = layout_theme.as_ref().clone();
        crate::config::EditorSettings::apply_ui_typography(cx, &mut theme);
        let theme = std::sync::Arc::new(theme);
        self.paint_theme_clones
            .set(self.paint_theme_clones.get() + 1);
        *self.paint_theme_cache.borrow_mut() = Some((layout_theme.clone(), theme.clone()));
        theme
    }

    /// 计数器：行计划重建路上每读一个块实体加一。闸门看的就是它——见
    /// `row_plan_rebuild_reads_only_the_headings_not_every_block`。
    pub(crate) fn count_row_plan_block_read(&self) {
        self.row_plan_block_reads
            .set(self.row_plan_block_reads.get() + 1);
    }

    fn can_extend_rendered_plan(&self, plan: &RenderedRowPlan) -> bool {
        if !self
            .document
            .appended_to_row_snapshot(plan.row_meta_version, plan.visible_len)
        {
            return false;
        }
        let visible = self.document.visible_blocks();
        let Some(last) = plan.rows.last() else {
            return false;
        };
        // 旧末尾还藏在折叠节内、刚好是标题，或新行会改变目录及分组时，需要重判边界。
        if last.visible_end != plan.visible_len
            || last.last_spacing().heading_level.is_some()
            || last.entities().last().map(Entity::entity_id)
                != plan
                    .visible_len
                    .checked_sub(1)
                    .and_then(|index| visible.get(index))
                    .map(|block| block.entity.entity_id())
        {
            return false;
        }
        (plan.visible_len..visible.len()).all(|index| {
            let spacing = self.document.row_spacing_at(index);
            spacing.heading_level.is_none()
                && !spacing.is_toc
                && !spacing.had_toc
                && spacing.callout_anchor.is_none()
                && spacing.footnote_anchor.is_none()
        })
    }

    /// P4b：对折叠过滤剩下的那段可见序列做一次分组扫描，产出可复用的行计划。
    /// `kept` 是过滤后的可见下标（升序）。行元数据全部取自同步可见列表那一趟
    /// 记下的快照，所以这里不读任何块实体；`rows` 只在真正需要挂元素时才克隆实体。
    fn build_rendered_row_plan(
        &mut self,
        kept: &[u32],
        row_meta_version: u64,
        fold_version: u64,
        toc_version: u64,
        rendered_mode: bool,
        block_gap: f32,
        visible_len: usize,
        text_size: f32,
        cx: &mut Context<Self>,
    ) -> RenderedRowPlan {
        #[cfg(test)]
        PLANNED_VISIBLE_BLOCKS.set(PLANNED_VISIBLE_BLOCKS.get() + kept.len());
        let estimate = cx
            .global::<crate::theme::ThemeManager>()
            .current_arc()
            .dimensions
            .block_min_height
            .max(1.0);
        let spacing_of = |index: usize| -> RenderedRowSpacingInfo {
            self.document.row_spacing_at(index)
        };
        let entity_of = |index: usize| self.document.visible_blocks()[index].entity.clone();
        let mut rows: Vec<RenderedRowPlanRow> = Vec::with_capacity(kept.len());
        let mut position = 0usize;
        while position < kept.len() {
            let first_index = kept[position] as usize;
            let first_spacing = spacing_of(first_index);
            let first_id = self.document.visible_blocks()[first_index]
                .entity
                .entity_id();
            if let (Some(callout_anchor), Some(callout_variant)) = (
                first_spacing.callout_anchor,
                first_spacing.callout_variant,
            ) {
                let mut members = Vec::new();
                let mut group_end = position;
                let mut visible_end = first_index + 1;
                while group_end < kept.len()
                    && spacing_of(kept[group_end] as usize).callout_anchor
                        == Some(callout_anchor)
                {
                    let index = kept[group_end] as usize;
                    visible_end = index + 1;
                    members.push(RenderedGroupMember {
                        entity: entity_of(index),
                        spacing: spacing_of(index),
                    });
                    group_end += 1;
                }
                rows.push(RenderedRowPlanRow {
                    visible_start: first_index,
                    visible_end,
                    first_id,
                    dynamic_height: members.iter().any(|member| member.spacing.dynamic_height),
                    body: RenderedRowBody::Group {
                        callout_variant: Some(callout_variant),
                        members,
                    },
                });
                position = group_end;
                continue;
            }

            if let Some(footnote_anchor) = first_spacing.footnote_anchor {
                let mut members = Vec::new();
                let mut group_end = position;
                let mut visible_end = first_index + 1;
                while group_end < kept.len()
                    && spacing_of(kept[group_end] as usize).footnote_anchor
                        == Some(footnote_anchor)
                {
                    let index = kept[group_end] as usize;
                    visible_end = index + 1;
                    members.push(RenderedGroupMember {
                        entity: entity_of(index),
                        spacing: spacing_of(index),
                    });
                    group_end += 1;
                }
                rows.push(RenderedRowPlanRow {
                    visible_start: first_index,
                    visible_end,
                    first_id,
                    dynamic_height: members.iter().any(|member| member.spacing.dynamic_height),
                    body: RenderedRowBody::Group {
                        callout_variant: None,
                        members,
                    },
                });
                position = group_end;
                continue;
            }

            rows.push(RenderedRowPlanRow {
                visible_start: first_index,
                visible_end: first_index + 1,
                first_id,
                dynamic_height: first_spacing.dynamic_height,
                body: RenderedRowBody::Ordinary {
                    entity: entity_of(first_index),
                    spacing: first_spacing,
                },
            });
            position += 1;
        }

        // P7：行元数据与 stride 初值在构建期一次算好，未变更帧零重算。
        let row_count = rows.len();
        let mut visible_starts = Vec::with_capacity(row_count);
        let mut gaps = Vec::with_capacity(row_count);
        let mut first_ids = Vec::with_capacity(row_count);
        let mut previous_row_spacing = None;
        for row in &rows {
            visible_starts.push(row.visible_start);
            first_ids.push(row.first_id);
            let first_spacing = row.first_spacing();
            gaps.push(rendered_row_top_gap(
                previous_row_spacing,
                first_spacing,
                block_gap,
                rendered_mode,
            ));
            previous_row_spacing = Some(row.last_spacing());
        }
        let strides = rows
            .iter()
            .map(|row| self.row_stride_cache.get(&row.first_id).copied())
            .collect::<Vec<Option<f32>>>();
        let strides = std::rc::Rc::new(std::cell::RefCell::new(
            strides
                .into_iter()
                .map(|stride| stride.unwrap_or(estimate))
                .collect::<Vec<f32>>(),
        ));

        let scrollbar_strides: Vec<f32> = rows
            .iter()
            .zip(strides.borrow().iter())
            .map(|(row, stride)| {
                let source_lines = row.first_spacing().source_document_lines;
                if source_lines > 0 {
                    // 源码按 512 行分块，短末块不能与整块占相同进度；行数由快照维护，
                    // 首次量高只改变像素位置，增删行才改变这份固定权重。
                    let weight = estimate * source_lines as f32;
                    self.row_scrollbar_stride_cache.insert(row.first_id, weight);
                    weight
                } else {
                    *self
                        .row_scrollbar_stride_cache
                        .entry(row.first_id)
                        .or_insert(*stride)
                }
            })
            .collect();
        let stride_prefix = StridePrefix::new(&strides.borrow());
        let scrollbar_prefix = RowHeightIndex::new(scrollbar_strides.iter().map(|weight| weight.max(1.0)));
        RenderedRowPlan {
            row_meta_version,
            fold_version,
            toc_version,
            rendered_mode,
            block_gap,
            visible_len,
            text_size,
            rows,
            visible_starts,
            gaps,
            first_ids,
            strides,
            scrollbar_strides: std::cell::RefCell::new(scrollbar_strides),
            scrollbar_prefix: std::cell::RefCell::new(scrollbar_prefix),
            stride_prefix: std::cell::RefCell::new(stride_prefix),
        }
    }
}

pub(super) mod annotation;
mod overlays;
mod menu_render;
mod paint;
mod sync;

#[cfg(test)]
mod prefix_tests {
    use super::{RowHeightIndex, StridePrefix};
    use crate::editor::Editor;

    fn offsets(index: &RowHeightIndex) -> Vec<f32> {
        (0..=index.row_count()).map(|row| index.offset_at(row).unwrap()).collect()
    }

    #[test]
    fn stride_prefix_appends_and_updates_across_index_boundaries() {
        let mut prefix = StridePrefix::new(&[1.5, 2.5]);
        prefix.append(&[3.0, 4.0, 5.0]);
        assert_eq!(offsets(&prefix.positive), [0.0, 1.5, 4.0, 7.0, 11.0, 16.0]);
        prefix.replace(1, 2.5, 5.5);
        prefix.replace(3, 4.0, 2.0);
        assert_eq!(offsets(&prefix.positive), [0.0, 1.5, 7.0, 10.0, 12.0, 17.0]);
        assert_eq!(prefix.positive.last_matching_prefix(|offset| offset < 12.0), Some(3));
        assert_eq!(prefix.positive.last_matching_prefix(|offset| offset <= 12.0), Some(4));
    }

    #[test]
    fn stride_prefix_preserves_zero_height_windows_and_positive_scroll_weights() {
        let mut strides = [2.0, 0.0, -3.0, 5.0];
        let mut prefix = StridePrefix::new(&strides);
        assert_eq!(offsets(&prefix.nonnegative), [0.0, 2.0, 2.0, 2.0, 7.0]);
        assert_eq!(offsets(&prefix.positive), [0.0, 2.0, 3.0, 4.0, 9.0]);
        prefix.replace(2, std::mem::replace(&mut strides[2], 7.0), 7.0);
        let window = Editor::rendered_window_with_row_floor(&prefix.nonnegative, 3.0, 0.0, 0.0, None, None);
        assert_eq!((window.run_start, window.run_end), (2, 3));
        assert_eq!(Editor::map_scroll_offset(3.0, &strides, &[10.0, 20.0, 30.0, 40.0]), 30.0);
    }

    #[test]
    fn stride_prefix_rebuilds_after_all_heights_are_invalidated() {
        let prefix = StridePrefix::new(&[6.0, 6.0, 6.0]);
        let window = Editor::rendered_window_with_row_floor(&prefix.nonnegative, 12.0, 6.0, 0.0, Some(0), None);
        assert_eq!((window.run_start, window.run_end), (1, 3));
        assert_eq!(window.focus_island.unwrap().row, 0);
        assert_eq!(window.top_h + window.bottom_h + 12.0 + 6.0, 18.0);
    }
}

#[cfg(test)]
mod tests;
