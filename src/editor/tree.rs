//! Runtime ownership for the editor block tree.
//!
//! [`DocumentTree`] is the only mutable owner of block ordering and parent-child
//! relationships inside the editor. It also maintains a cached
//! [`VisibleTreeSnapshot`] so hot-path lookups do not re-run a full DFS on every
//! focus, scroll, or mutation event.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::*;

use super::Editor;
use super::document::{ChunkCursor, line_is_list_marker};
use crate::components::markdown::is_toc_marker;
use crate::components::serialize_table_markdown_lines;
use crate::components::{Block, BlockKind, CalloutVariant, parse_standalone_image};

fn is_toc_paragraph(block: &Block) -> bool {
    // 显示文本会隐去转义与行内样式，只对看起来像目录的段落核对原写法。
    block.kind() == BlockKind::Paragraph
        && !block.is_source_raw_mode()
        && is_toc_marker(block.render_cache.visible_text())
        && is_toc_marker(&block.record.title_markdown())
}

// 计数器（测试）：结构重排时为 children 字段付出实体写的次数。叶子块
// 没有子块，入口应当连 take 都不做。
#[cfg(test)]
thread_local! {
    pub(crate) static NORMALIZE_CHILD_WRITES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn note_normalize_child_write() {
    NORMALIZE_CHILD_WRITES.with(|counter| counter.set(counter.get() + 1));
}

// 计数器（测试）：快照 DFS 里字段值真的变化、因此付出实体写的次数。
// 未变化的块不该被逐字段重写（10 万根块 = 每次结构编辑几十万次写）。
#[cfg(test)]
thread_local! {
    pub(crate) static SNAPSHOT_FIELD_WRITES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn note_snapshot_field_write() {
    SNAPSHOT_FIELD_WRITES.with(|counter| counter.set(counter.get() + 1));
}

// 计数器（测试）：快照同步这一趟访问了多少根/子块。局部重算应只碰后缀。
#[cfg(test)]
thread_local! {
    pub(crate) static SNAPSHOT_SYNC_VISITS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn note_snapshot_sync_visit() {
    SNAPSHOT_SYNC_VISITS.with(|counter| counter.set(counter.get() + 1));
}

macro_rules! assign_if_changed {
    ($block:expr, $field:ident, $value:expr) => {{
        let value = $value;
        if $block.$field != value {
            $block.$field = value;
            #[cfg(test)]
            note_snapshot_field_write();
        }
    }};
}

/// Part of a document whose lines have not been turned into blocks yet.
///
/// A huge document is imported in chunks (roadmap G8): the editor holds the
/// untouched line array plus a cursor, materializes more roots as it goes, and
/// serializes the not-yet-built remainder verbatim so saves and exports stay
/// complete at any moment.
#[derive(Clone)]
pub(super) struct PendingTail {
    /// Every line of the document, not just the tail: a later chunk must see the
    /// same forward context a single full pass would (paragraph continuation and
    /// setext detection scan ahead).
    pub(super) lines: Arc<Vec<String>>,
    pub(super) lookahead: Arc<super::document::MarkdownLookahead>,
    /// Index of the first line that has not been consumed by a chunk.
    pub(super) next_line: usize,
    /// Whether the last built root is a list item, so a blank run opening the
    /// next chunk counts preserved empty paragraphs the same way a full pass
    /// would.
    pub(super) previous_root_is_list_item: bool,
}

/// P6a：代码/纯文本文档的流式续建尾部——不再把全文切成 9.8 万个
/// String，保留原始字节，materialize 时按行扫描切块。`source` 以分隔
/// 换行符开头（与最后一块的连接符），`next_line` 是已消费的行片段数。
#[derive(Clone)]
pub(super) struct PendingSourceTail {
    pub source: String,
    pub next_byte: usize,
    pub next_line: usize,
    /// 续建块要挂的源码高亮语言：代码文件由 kind 自带，markdown 源码回退
    /// 需要显式带回 `"markdown"`，否则续建的分块不参与源码高亮。
    pub language: Option<String>,
}

/// Ordinal/blank-run carry-over for [`DocumentTree::append_roots`].
#[derive(Clone, Default)]
struct SyncSeeds {
    numbered_list_ordinal: usize,
    previous_was_list_item: bool,
    reading_mode: Option<std::rc::Rc<std::cell::Cell<bool>>>,
}

/// A block together with its position in the current visible DFS order.
#[derive(Clone)]
pub(crate) struct VisibleBlock {
    pub entity: Entity<Block>,
}

/// 可见列表同步那一趟算出的分组锚点：写回块上的同一份，也存进快照，
/// 让行计划重建时不必再逐块读实体。
pub(crate) struct VisibleTreeAnchors {
    pub quote_group_anchor: Option<uuid::Uuid>,
    pub visible_quote_group_anchor: Option<uuid::Uuid>,
    pub callout_anchor: Option<uuid::Uuid>,
    pub callout_variant: Option<CalloutVariant>,
    pub footnote_anchor: Option<uuid::Uuid>,
}

/// A block's position inside the runtime tree.
#[derive(Clone)]
pub(super) struct BlockLocation {
    pub parent: Option<Entity<Block>>,
    pub index: usize,
}

#[cfg(test)]
thread_local! { pub(super) static FOCUS_BLOCK_VISITS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) }; }

/// Cached visible-order metadata for the current runtime tree.
#[derive(Default, Clone)]
pub(super) struct VisibleTreeSnapshot {
    visible: Vec<VisibleBlock>,
    /// 与 `visible` 一一对齐的行元数据（`RenderedRowPlan` 的分组与折叠过滤读它）。
    row_spacing: Vec<crate::editor::render::RenderedRowSpacingInfo>,
    /// 显示文本是 `[TOC]` 的行有几条：正文里有没有目录读者，行计划的缓存键
    /// 与大纲的「换标签要不要叫醒折叠过滤」都靠它判断。
    toc_rows: usize,
    // 只索引公式块，种类就地变化时只需重编号后续公式。
    math_blocks: Vec<(usize, Entity<Block>)>,
    visible_index_by_entity: HashMap<EntityId, usize>,
    location_by_entity: HashMap<EntityId, BlockLocation>,
    last_visible_descendant_by_entity: HashMap<EntityId, EntityId>,
}

impl VisibleTreeSnapshot {
    fn clear(&mut self) {
        self.visible.clear();
        self.row_spacing.clear();
        self.toc_rows = 0;
        self.math_blocks.clear();
        self.visible_index_by_entity.clear();
        self.location_by_entity.clear();
        self.last_visible_descendant_by_entity.clear();
    }
}

/// Canonical owner of the runtime block tree.
///
/// The Markdown importer builds root blocks and nested list children, then
/// hands the structure to `DocumentTree`. From that point on, every structural
/// edit must go through this type so the runtime tree stays aligned with the
/// subset of Markdown that the importer and serializer can reconstruct.
pub(super) struct DocumentTree {
    roots: Vec<Entity<Block>>,
    /// 块的源码区间（字节）。**唯一的事实源在这里**，不在块上：一次编辑之后，
    /// 编辑点之后的每一根块都要整体平移，而块是 GPUI 实体——逐个 `read`+`update`
    /// 10 万根块实测 57ms（10 MiB 一次按键）。这一张表平移是一趟紧凑循环，
    /// 同样的编辑 0.5ms 以内。写回那几档自己重新落笔的块，随后用
    /// [`Self::set_source_span`] 覆盖自己那一条。
    source_spans: HashMap<EntityId, std::ops::Range<usize>>,
    snapshot: VisibleTreeSnapshot,
    focus_lookup: std::cell::RefCell<Option<(gpui::WeakFocusHandle, u64, Option<EntityId>)>>,
    pending: Option<PendingTail>,
    /// P6a：代码/纯文本文档的原始字节尾部（与 `pending` 互斥使用）。
    pending_source: Option<PendingSourceTail>,
    /// 整篇渲染遍数。兜底重投影那一遍另有 `Editor::source_serializations` 计数，
    /// 这里盯的是**别的路径**上悄悄发生的整篇序列化（引用定义、脚注、源码模式行列
    /// 号）——正常编辑序列里必须是 0：每多一次，未编辑块的原始字节就多被洗一次，
    /// 成本也跟着文档长度长。
    pub(crate) whole_document_renders: std::cell::Cell<u64>,
    /// 整棵投影重排了几次、花了多久：`rebuild_metadata_and_snapshot` 会把**每一根**
    /// 块重新过一遍（折叠状态、行号、可见列表）。按键路径上它每键出现一次就是
    /// O(文档)：10 MiB 一次按键那 175 毫秒的第一嫌疑就是这里，先把它变成数得到的东西。
    pub(crate) snapshot_rebuilds: std::cell::Cell<u64>,
    pub(crate) snapshot_nanos: std::cell::Cell<u64>,
    /// 计数器：整篇可见块列表被克隆了几块（`flatten_visible_blocks`）。克隆一块要付
    /// 一次 Entity 引用计数与 LeakDetector 登记；10 MiB 档 159,683 块克隆一次实测
    /// 17ms、占满一次按键。按键路径不需要它：结构动没动由变更帮手直接作证
    /// （见 `on_block_changed`），所以打字时这个数必须是 0。
    pub(crate) visible_blocks_cloned: std::cell::Cell<u64>,
    /// 行元数据（`VisibleTreeSnapshot::row_spacing` 那一份）的版本：可见列表
    /// 同步整棵重排、增量追加、或某一块的行标记（`is_toc`/`had_toc`）翻面时 +1。
    /// 行计划的缓存键用它而不是「文档修订」——打字只改块内文字时行元数据不动，
    /// 16 万行的计划不该为此重排（10 MiB 实测一次重排 ~42ms、每键两次）。
    pub(crate) row_meta_version: u64,
    last_row_append: Option<(u64, usize)>,
}

fn has_dynamic_row_height(block: &Block) -> bool {
    block.kind() == BlockKind::Table
        || (block.kind() == BlockKind::Paragraph
            && parse_standalone_image(block.render_cache.visible_text()).is_some())
}

impl DocumentTree {
    /// 这一块的源码区间；没有登记过（子块、新建块）返回 `None`。
    pub(crate) fn source_span_of(&self, entity_id: EntityId) -> Option<std::ops::Range<usize>> {
        self.source_spans.get(&entity_id).cloned()
    }

    /// 登记/覆盖这一块的源码区间（写回路径落笔之后调用）。
    pub(crate) fn set_source_span(&mut self, entity_id: EntityId, span: std::ops::Range<usize>) {
        self.source_spans.insert(entity_id, span);
    }

    /// 拿掉这一块的区间（重投影后分不到区间、块被删除时调用）。
    pub(crate) fn clear_source_span(&mut self, entity_id: EntityId) {
        self.source_spans.remove(&entity_id);
    }

    /// 一次缓冲区编辑之后平移：`from` 之后的区间整体挪 `delta`（`from` 用编辑前的
    /// 坐标，等于被替换字节段的终点）。被编辑的那一块自己是写回方，随后会覆盖。
    pub(crate) fn shift_source_spans_after(&mut self, from: usize, delta: i64, total: usize) {
        for span in self.source_spans.values_mut() {
            if span.start < from {
                continue;
            }
            let start = (span.start as i64 + delta).clamp(0, total as i64) as usize;
            let end = (span.end as i64 + delta).clamp(0, total as i64) as usize;
            *span = start..end.max(start);
        }
    }

    pub(super) fn new(roots: Vec<Entity<Block>>) -> Self {
        Self {
            roots,
            source_spans: HashMap::new(),
            snapshot: VisibleTreeSnapshot::default(),
            focus_lookup: Default::default(),
            pending: None,
            pending_source: None,
            whole_document_renders: std::cell::Cell::new(0),
            snapshot_rebuilds: std::cell::Cell::new(0),
            snapshot_nanos: std::cell::Cell::new(0),
            visible_blocks_cloned: std::cell::Cell::new(0),
            row_meta_version: 0,
            last_row_append: None,
        }
    }

    pub(super) fn appended_to_row_snapshot(&self, version: u64, count: usize) -> bool {
        self.last_row_append == Some((version, count))
            && self.row_meta_version == version.wrapping_add(1)
    }

    pub(crate) fn row_meta_version(&self) -> u64 {
        self.row_meta_version
    }

    /// 正文里有没有 `[TOC]` 块在等目录条目（折叠掉的也算：折起来只是不显示）。
    pub(super) fn has_toc_reader(&self) -> bool {
        self.snapshot.toc_rows > 0
    }

    pub(super) fn pending_tail(&self) -> Option<&PendingTail> {
        self.pending.as_ref()
    }

    pub(super) fn set_pending_tail(&mut self, pending: Option<PendingTail>) {
        self.pending = pending;
    }

    pub(super) fn pending_source(&self) -> Option<&PendingSourceTail> {
        self.pending_source.as_ref()
    }

    pub(super) fn take_pending_source(&mut self) -> Option<PendingSourceTail> {
        self.pending_source.take()
    }

    pub(super) fn set_pending_source(&mut self, pending: Option<PendingSourceTail>) {
        self.pending_source = pending;
    }

    pub(super) fn first_root(&self) -> Option<&Entity<Block>> {
        self.roots.first()
    }

    pub(super) fn root_blocks(&self) -> &[Entity<Block>] {
        &self.roots
    }

    pub(super) fn root_count(&self) -> usize {
        self.roots.len()
    }

    pub(super) fn visible_blocks(&self) -> &[VisibleBlock] {
        &self.snapshot.visible
    }

    /// 第 `index` 个可见块的行元数据，就是 [`Self::visible_blocks`] 那一趟同步记下的
    /// 那一份（两块 vec 同进同出，所以直接下标）。行计划重建靠它取代逐块 `entity.read`。
    pub(crate) fn row_spacing_at(&self, index: usize) -> crate::editor::render::RenderedRowSpacingInfo {
        self.snapshot.row_spacing[index]
    }

    /// 块自己的文本变了：`[TOC]` 是一个**文本形状**，而整棵同步只在结构变化时
    /// 重跑，所以命中这里的块要当场把它那一条元数据刷新（折叠过滤随后读到的
    /// 就是新形状，而不是导入那一刻的旧文本）。
    pub(super) fn refresh_row_spacing_for(
        &mut self,
        entity_id: EntityId,
        cx: &mut Context<Editor>,
    ) {
        let Some(index) = self.visible_index_for_entity_id(entity_id) else {
            return;
        };
        let Some(visible) = self.snapshot.visible.get(index) else {
            return;
        };
        let block = visible.entity.read(cx);
        let is_paragraph = block.kind() == BlockKind::Paragraph;
        let dynamic_height = has_dynamic_row_height(block);
        let is_toc = is_toc_paragraph(block);
        let had_toc = is_paragraph && !block.toc_entries.is_empty();
        let source_document_lines = block.source_document_line_count();
        // kind 可推导的字段也要跟上：段首打 `# `/`- `/`> ` 是**同一个实体**就地
        // 换 kind（可见列表不变，不走重建那趟），行计划缓存键里这些字段若停在
        // 旧值，行距就一直是段落档直到下一次结构变化。
        let kind = block.kind().clone();
        let heading_level = match &kind {
            BlockKind::Heading { level } => Some(*level),
            _ => None,
        };
        let is_list_item = kind.is_list_item();
        let callout_variant = match &kind {
            BlockKind::Callout(variant) => Some(*variant),
            _ => None,
        };
        let is_callout_header = kind.is_callout();
        let is_footnote_header = kind.is_footnote_definition();
        let spacing = &mut self.snapshot.row_spacing[index];
        let mut changed = false;
        if spacing.dynamic_height != dynamic_height {
            spacing.dynamic_height = dynamic_height;
            changed = true;
        }
        if spacing.source_document_lines != source_document_lines {
            spacing.source_document_lines = source_document_lines;
            changed = true;
        }
        if spacing.heading_level != heading_level
            || spacing.is_list_item != is_list_item
            || spacing.callout_variant != callout_variant
            || spacing.is_callout_header != is_callout_header
            || spacing.is_footnote_header != is_footnote_header
        {
            spacing.heading_level = heading_level;
            spacing.is_list_item = is_list_item;
            spacing.callout_variant = callout_variant;
            spacing.is_callout_header = is_callout_header;
            spacing.is_footnote_header = is_footnote_header;
            changed = true;
        }
        if spacing.is_toc != is_toc || spacing.had_toc != had_toc {
            if spacing.is_toc != is_toc {
                if is_toc {
                    self.snapshot.toc_rows += 1;
                } else {
                    self.snapshot.toc_rows = self.snapshot.toc_rows.saturating_sub(1);
                }
            }
            spacing.is_toc = is_toc;
            spacing.had_toc = had_toc;
            changed = true;
        }
        if changed {
            self.row_meta_version = self.row_meta_version.wrapping_add(1);
        }
        let is_math = kind == BlockKind::MathBlock;
        let math_index = self
            .snapshot
            .math_blocks
            .partition_point(|(visible_index, _)| *visible_index < index);
        let was_math = self
            .snapshot
            .math_blocks
            .get(math_index)
            .is_some_and(|(visible_index, _)| *visible_index == index);
        if is_math != was_math {
            if is_math {
                self.snapshot
                    .math_blocks
                    .insert(math_index, (index, visible.entity.clone()));
            } else {
                let (_, block) = self.snapshot.math_blocks.remove(math_index);
                block.update(cx, |block, cx| {
                    block.math_ordinal = None;
                    cx.notify();
                });
            }
            for (ordinal, (_, block)) in self
                .snapshot
                .math_blocks
                .iter()
                .enumerate()
                .skip(math_index)
            {
                block.update(cx, |block, cx| {
                    block.math_ordinal = Some(ordinal + 1);
                    cx.notify();
                });
            }
        }
    }

    /// 整篇可见块列表的克隆。要付每个 Entity 句柄的引用计数与 LeakDetector 登记，
    /// 只能用在真正需要「前一根/后一根实体」的结构事件上；「序列变没变」这类问题
    /// 由各变更帮手自己作证（见 `on_block_changed` 的结构闭集），不再整篇比对。
    pub(super) fn flatten_visible_blocks(&self) -> Vec<VisibleBlock> {
        self.visible_blocks_cloned
            .set(self.visible_blocks_cloned.get() + self.snapshot.visible.len() as u64);
        self.snapshot.visible.clone()
    }

    pub(super) fn focused_block_entity_id(&self, window: &Window, cx: &App) -> Option<EntityId> {
        let focus = window.focused(cx)?;
        if let Some((cached, version, entity)) = self.focus_lookup.borrow().as_ref()
            && cached == &focus && *version == self.row_meta_version
        {
            return *entity;
        }
        let found = self.snapshot
            .visible
            .iter()
            .find(|visible| {
                #[cfg(test)]
                FOCUS_BLOCK_VISITS.set(FOCUS_BLOCK_VISITS.get() + 1);
                visible.entity.read(cx).focus_handle.is_focused(window)
            })
            .map(|visible| visible.entity.entity_id());
        *self.focus_lookup.borrow_mut() = Some((focus.downgrade(), self.row_meta_version, found));
        found
    }

    pub(super) fn visible_index_for_entity_id(&self, entity_id: EntityId) -> Option<usize> {
        self.snapshot
            .visible_index_by_entity
            .get(&entity_id)
            .copied()
    }

    pub(super) fn block_entity_by_id(&self, entity_id: EntityId) -> Option<Entity<Block>> {
        self.visible_index_for_entity_id(entity_id)
            .and_then(|index| self.snapshot.visible.get(index))
            .map(|visible| visible.entity.clone())
    }

    /// Resolves a block entity through the full-tree location map; unlike
    /// `block_entity_by_id` this also works for blocks outside the visible
    /// window.
    pub(super) fn block_entity_at_location(
        &self,
        entity_id: EntityId,
        cx: &App,
    ) -> Option<Entity<Block>> {
        let location = self.find_block_location(entity_id)?;
        match &location.parent {
            Some(parent) => parent.read(cx).children.get(location.index).cloned(),
            None => self.roots.get(location.index).cloned(),
        }
    }

    pub(super) fn find_block_location(&self, entity_id: EntityId) -> Option<BlockLocation> {
        self.snapshot.location_by_entity.get(&entity_id).cloned()
    }

    /// Returns the sibling immediately before `entity_id` within the same
    /// parent, if any.
    pub(super) fn previous_sibling(&self, entity_id: EntityId, cx: &App) -> Option<Entity<Block>> {
        let location = self.find_block_location(entity_id)?;
        let prev_index = location.index.checked_sub(1)?;
        match &location.parent {
            Some(parent) => parent.read(cx).children.get(prev_index).cloned(),
            None => self.roots.get(prev_index).cloned(),
        }
    }

    pub(super) fn last_visible_descendant(&self, entity_id: EntityId) -> Option<Entity<Block>> {
        // 叶子块没有表项：它就是自己的最后可见后代。未知 id 在这里同样
        // 回落到自身，再由 `block_entity_by_id` 判成 None。
        let descendant_id = self
            .snapshot
            .last_visible_descendant_by_entity
            .get(&entity_id)
            .copied()
            .unwrap_or(entity_id);
        self.block_entity_by_id(descendant_id)
    }

    #[cfg(test)]
    pub(crate) fn tracked_last_visible_descendants(&self) -> usize {
        self.snapshot.last_visible_descendant_by_entity.len()
    }

    /// 快照元数据的可比形状：父亲（按可见序下标）、深度、引用深度、
    /// 序号与种类。用于「结构编辑后的快照 == 重新解析序列化文本」差分。
    #[cfg(test)]
    pub(crate) fn snapshot_metadata_shape(
        &self,
        cx: &App,
    ) -> Vec<(Option<usize>, usize, usize, Option<usize>, String)> {
        let order: HashMap<EntityId, usize> = self
            .snapshot
            .visible
            .iter()
            .enumerate()
            .map(|(index, visible)| (visible.entity.entity_id(), index))
            .collect();
        self.snapshot
            .visible
            .iter()
            .map(|visible| {
                let block = visible.entity.read_untracked(cx);
                let parent_index = self
                    .snapshot
                    .location_by_entity
                    .get(&visible.entity.entity_id())
                    .and_then(|location| location.parent.as_ref())
                    .and_then(|parent| order.get(&parent.entity_id()).copied());
                (
                    parent_index,
                    block.render_depth,
                    block.quote_depth,
                    block.list_ordinal,
                    format!("{:?}", block.kind()),
                )
            })
            .collect()
    }

    pub(super) fn replace_roots(&mut self, roots: Vec<Entity<Block>>, cx: &mut Context<Editor>) {
        // 旧实体整棵作废（slotmap 的 id 带代次，槽位复用也不会撞上），它们的区间
        // 一起丢掉；新根块的区间由调用方在换进来之前挂好，这里按 id 保留。
        let live: std::collections::HashSet<EntityId> =
            roots.iter().map(|block| block.entity_id()).collect();
        self.source_spans.retain(|id, _| live.contains(id));
        self.roots = roots;
        // The replacement defines the whole document, so any not-yet-built tail
        // belongs to the previous content.
        self.pending = None;
        self.pending_source = None;
        self.rebuild_metadata_and_snapshot(cx);
    }

    /// 只把 `range` 里那几根根块换成新解析出来的一段，区间之外的实体一个都不动。
    ///
    /// 整篇换实体（`replace_roots`）会让每个块丢掉折叠状态、光标现场和渲染缓存，
    /// 而区域重投影改的只有改动那一段。
    pub(super) fn replace_root_range(
        &mut self,
        range: std::ops::Range<usize>,
        roots: Vec<Entity<Block>>,
        cx: &mut Context<Editor>,
    ) {
        if range.start > self.roots.len() || range.end < range.start || range.end > self.roots.len()
        {
            return;
        }
        for block in &self.roots[range.clone()] {
            self.source_spans.remove(&block.entity_id());
        }
        let first_root = range.start;
        let visible_from = match self.roots.get(first_root) {
            Some(root) => self
                .snapshot
                .visible_index_by_entity
                .get(&root.entity_id())
                .copied(),
            None => Some(self.snapshot.visible.len()),
        };
        self.roots.splice(range, roots);
        match visible_from {
            Some(visible_from) => {
                self.rebuild_metadata_and_snapshot_from_root(first_root, visible_from, cx)
            }
            None => self.rebuild_metadata_and_snapshot(cx),
        }
    }

    /// Appends freshly built roots and extends the cached snapshot instead of
    /// re-running the full DFS, so streaming a huge document stays linear.
    pub(super) fn append_roots(&mut self, roots: Vec<Entity<Block>>, cx: &mut Context<Editor>) {
        if roots.is_empty() {
            return;
        }

        let (numbered_list_ordinal, previous_was_list_item) = match self.roots.last() {
            Some(last) => {
                let last = last.read(cx);
                (
                    last.list_ordinal.unwrap_or(0),
                    last.kind().is_list_item(),
                )
            }
            None => (0, false),
        };
        self.last_row_append = Some((self.row_meta_version, self.snapshot.visible.len()));
        let base_index = self.roots.len();
        let reading_mode = self.roots.first().and_then(|block| block.read(cx).reading_mode.clone());
        Self::sync_block_list(
            &roots,
            None,
            None,
            0,
            0,
            None,
            None,
            0,
            None,
            None,
            None,
            cx,
            &mut self.snapshot,
            SyncSeeds {
                numbered_list_ordinal,
                previous_was_list_item,
                reading_mode,
            },
        );
        self.roots.extend(roots.clone());
        // 增量注册时 `sync_block_list` 只看到本批新块，`location.index`
        // 从 0 起算；顶层根块的真实下标要从既有 roots 数量起算，否则
        // 后续按 id 定位删除/插入会命中错误块。
        for (offset, block) in roots.iter().enumerate() {
            if let Some(location) = self.snapshot.location_by_entity.get_mut(&block.entity_id()) {
                if location.parent.is_none() {
                    location.index = base_index + offset;
                }
            }
        }
        self.row_meta_version = self.row_meta_version.wrapping_add(1);
    }

    /// Materializes every remaining pending line.
    ///
    /// Structural edits and document-wide scans (search, outline) call this
    /// first: they must operate on the whole document, and the join of built
    /// roots plus pending lines is only guaranteed to serialize like a full pass
    /// while nothing has moved underneath it.
    pub(super) fn flush_pending_tail(&mut self, cx: &mut Context<Editor>) {
        while let Some(tail) = self.pending.clone() {
            // 结构变更被迫续建的块暂不挂源码区间：写回阶段按区间重投影时会补齐，
            // 而这些块正是要被改动的，挂上也会被立刻作废。
            let (roots, _root_spans, consumed) = Editor::build_root_block_chunk(
                cx,
                &tail.lines[tail.next_line..],
                ChunkCursor {
                    root_budget: usize::MAX,
                    is_document_start: false,
                    previous_root_is_list_item: tail.previous_root_is_list_item,
                },
                &tail.lookahead,
                tail.next_line,
            );
            let previous_root_is_list_item = roots
                .last()
                .map(|block| block.read(cx).kind().is_list_item())
                .unwrap_or(tail.previous_root_is_list_item);
            let next_line = tail.next_line + consumed;
            self.append_roots(roots, cx);
            self.pending = if next_line < tail.lines.len() {
                Some(PendingTail {
                    lines: tail.lines.clone(),
                    lookahead: tail.lookahead.clone(),
                    next_line,
                    previous_root_is_list_item,
                })
            } else {
                None
            };
        }
    }

    /// 整篇序列化但不记块区间——只有测试断言用它。生产侧一律走
    /// [`markdown_text_with_block_spans`](Self::markdown_text_with_block_spans)。
    #[cfg(test)]
    pub(super) fn markdown_text(&self, cx: &App) -> String {
        self.whole_document_renders
            .set(self.whole_document_renders.get() + 1);
        let mut lines = Vec::new();
        Self::collect_root_markdown_lines(&self.roots, cx, &mut lines, self.pending.as_ref(), None);
        lines.join("\n")
    }

    /// 序列化全文的同时记录每个非空根块的行区间。源码映射（大纲/搜索/跨块
    /// 选区的块↔文本对应）必须与序列化文本逐字节一致：此前映射自行按
    /// 「块间必有空行」记账，非规范输入（相邻根块、编辑后的状态）会累积
    /// 漂移甚至切进多字节字符中间。让映射的锚点来自
    /// 序列化遍历本身，构造上零漂移。
    pub(super) fn markdown_text_with_block_spans(
        &self,
        cx: &App,
    ) -> (String, Vec<(gpui::EntityId, std::ops::Range<usize>)>) {
        let mut lines = Vec::new();
        let mut spans = Vec::new();
        Self::collect_root_markdown_lines(
            &self.roots,
            cx,
            &mut lines,
            self.pending.as_ref(),
            Some(&mut spans),
        );
        // 行号 → 字节区间：行 i 的起始字节 = 之前所有行长度 + 1（换行）之和。
        let mut line_byte_starts = Vec::with_capacity(lines.len() + 1);
        let mut running = 0usize;
        for line in &lines {
            line_byte_starts.push(running);
            running += line.len() + 1;
        }
        line_byte_starts.push(running);
        let total_len = running.saturating_sub(1);
        let byte_spans = spans
            .into_iter()
            .map(|(id, line_span)| {
                let start = line_byte_starts[line_span.start];
                let mut end = line_byte_starts[line_span.end.min(lines.len())];
                end = end.min(total_len);
                (id, start..end)
            })
            .collect();
        (lines.join("\n"), byte_spans)
    }

    /// 单个根块当前的源码（多行以 `\n` 连接，不含行尾换行）。
    ///
    /// 区间写回只替换这一段字节，所以别的块不会被重新序列化。列表项与引用块
    /// 递归带上整棵子树，宽度和导入时记下的那段行区间一致。
    /// 把整棵树（每根块连着子树）的写法数据清成默认写法。
    ///
    /// 只有显式的「格式化文档」调这一步：清完再序列化，交出去的就是模型那份规范写法；
    /// 落笔之后调用方要从缓冲区重建投影，让写法数据按新文本重新量一遍。
    pub(crate) fn canonicalize_writing_style(&mut self, cx: &mut Context<Editor>) {
        for root in self.roots.clone() {
            root.update(cx, |block, cx| block.canonicalize_writing_style(cx));
        }
    }

    pub(crate) fn block_markdown_source(&self, block: &Entity<Block>, cx: &App) -> String {
        // 经典形状的公式块：模型文本只有正文，一段原文里还夹着两行 `$$`——写回与
        // 整篇序列化必须用同一份字节（`raw_fallback` 由 `sync_raw_fallback` 按
        // `compose_display_math_region` 维护），否则围栏会被这一段写回抹掉。
        if block.read(cx).record.math_body_only
            && matches!(block.read(cx).record.kind, BlockKind::MathBlock)
        {
            return block.read(cx).record.raw_fallback.clone().unwrap_or_else(|| {
                crate::components::latex::compose_display_math_region(
                    &block.read(cx).display_text(),
                )
            });
        }
        // 源码/代码文档的块没有 markdown 形状：它的「源码」就是它自己那份文本。
        // 走序列化会给它补一对 ``` 围栏，而文件里根本没有围栏那两行——按区间写回
        // 就等于把围栏写进用户的纯文本文件。
        if block.read(cx).is_source_raw_mode() {
            return block.read(cx).display_text().to_string();
        }
        let mut lines = Vec::new();
        Self::collect_single_block_markdown_lines(block.read(cx), 0, cx, &mut lines);
        lines.join("\n")
    }

    /// 根块布局快照：`(块身份, 它的源码区间)`，顺序即文档顺序。
    ///
    /// 结构事件用它对比变更前后，算出「哪几根块被换成了哪几根」，只重写那一段
    /// 字节。这里只碰整数与句柄，比整篇序列化便宜得多。
    pub(crate) fn root_layout(&self) -> Vec<(gpui::EntityId, Option<std::ops::Range<usize>>)> {
        self.roots
            .iter()
            .map(|block| (block.entity_id(), self.source_span_of(block.entity_id())))
            .collect()
    }

    /// 某块所在根块的句柄（块树里父链的顶端；它自己就是根块时返回自己）。
    pub(super) fn root_index(&self, entity_id: EntityId) -> Option<usize> {
        if let Some(location) = self.find_block_location(entity_id)
            && location.parent.is_none()
            && self.roots.get(location.index).is_some_and(|root| root.entity_id() == entity_id)
        {
            return Some(location.index);
        }
        self.roots.iter().position(|root| {
            #[cfg(test)]
            ROOT_LOOKUP_VISITS.set(ROOT_LOOKUP_VISITS.get() + 1);
            root.entity_id() == entity_id
        })
    }

    pub(crate) fn root_ancestor_of(&self, entity_id: EntityId) -> Option<Entity<Block>> {
        let location = self.find_block_location(entity_id)?;
        let Some(parent) = location.parent else {
            return self.root_index(entity_id).and_then(|index| self.roots.get(index)).cloned();
        };
        let mut current = parent;
        while let Some(parent) = self
            .find_block_location(current.entity_id())
            .and_then(|location| location.parent)
        {
            current = parent;
        }
        Some(current)
    }

    /// 序列化 `range` 这段连续根块，返回片段文本与每根块在片段里的字节区间。
    ///
    /// 片段右边的字节由调用方原样保留，所以 `collect_root_markdown_lines` 替
    /// 「下一块」补的那一个分隔空行要在这里削掉，否则拼接处多出一个空行。
    /// 整段都是空段落时返回 `None`：那种形状下首尾分支的空行规则与全文不同，
    /// 交给整篇重投影兜底。
    pub(crate) fn markdown_region_for_roots(
        &self,
        range: std::ops::Range<usize>,
        cx: &App,
    ) -> Option<(String, Vec<(gpui::EntityId, std::ops::Range<usize>)>)> {
        let range_is_empty = range.start >= range.end;
        let blocks = self.roots.get(range)?;
        if blocks.is_empty() && range_is_empty {
            // 这一段被删空了（例如删掉最后一个空段落）：新文本就是空串，
            // 该收掉多少分隔由调用方按接缝两边的字节决定。非空的块序列序列化不出
            // 内容时仍然算不出来（返回 None），交给整篇重投影兜底。
            return Some((String::new(), Vec::new()));
        }
        let mut lines = Vec::new();
        let mut line_spans = Vec::new();
        Self::collect_root_markdown_lines(
            blocks,
            cx,
            &mut lines,
            None,
            Some(&mut line_spans),
        );
        if line_spans.is_empty() {
            return None;
        }
        // 只削一个：剩下的空行是这段里空段落自己的字节。
        if lines.last().is_some_and(|line| line.is_empty()) {
            lines.pop();
        }

        let text = lines.join("\n");
        let mut line_byte_starts = Vec::with_capacity(lines.len() + 1);
        let mut running = 0usize;
        for line in &lines {
            line_byte_starts.push(running);
            running += line.len() + 1;
        }
        line_byte_starts.push(running);
        let total = text.len();
        let byte_spans = line_spans
            .into_iter()
            .map(|(id, line_span)| {
                let start = line_byte_starts[line_span.start.min(line_byte_starts.len() - 1)];
                let raw_end = line_byte_starts[line_span.end.min(lines.len())].min(total);
                // 与 `attach_root_spans` 同一条约定：块不含自己行尾的换行，
                // 但片段最后一个块的右端就是片段末尾，那里没有换行可减。
                let end = if raw_end > start && raw_end < total {
                    raw_end - 1
                } else {
                    raw_end
                };
                (id, start..end.max(start))
            })
            .collect();
        Some((text, byte_spans))
    }

    pub(super) fn raw_source_text(&self, cx: &App) -> String {
        self.whole_document_renders
            .set(self.whole_document_renders.get() + 1);
        // P5：单遍追加。旧实现先把每块文本克隆成 String 再 join——超大
        // 文档一次序列化要付两倍字节量的搬运。
        let mut capacity = 0usize;
        for visible in &self.snapshot.visible {
            capacity += visible.entity.read(cx).display_text().len() + 1;
        }
        if let Some(tail) = &self.pending {
            for line in &tail.lines[tail.next_line..] {
                capacity += line.len() + 1;
            }
        }
        if let Some(tail) = &self.pending_source {
            capacity += tail.source.len() - tail.next_byte;
        }
        let mut out = String::with_capacity(capacity);
        for visible in &self.snapshot.visible {
            out.push_str(visible.entity.read(cx).display_text());
            out.push('\n');
        }
        if let Some(tail) = &self.pending {
            for line in &tail.lines[tail.next_line..] {
                out.push_str(line);
                out.push('\n');
            }
        }
        if let Some(tail) = &self.pending_source {
            // source 以边界换行开头，逐字拼接即还原原文。
            out.push_str(&tail.source[tail.next_byte..]);
        } else if !out.is_empty() {
            out.pop();
        }
        out
    }

    pub(super) fn insert_blocks_at(
        &mut self,
        parent: Option<Entity<Block>>,
        index: usize,
        blocks: Vec<Entity<Block>>,
        cx: &mut Context<Editor>,
    ) {
        self.flush_pending_tail(cx);
        self.flush_pending_source(cx);
        let dirty = self.insertion_dirty_region(parent.as_ref(), index);
        let result = self.insert_blocks_at_raw(parent, index, blocks, cx);
        match dirty {
            Some((first_root, visible_from)) => {
                self.rebuild_metadata_and_snapshot_from_root(first_root, visible_from, cx)
            }
            None => self.rebuild_metadata_and_snapshot(cx),
        }
        result
    }

    /// 插入点影响的快照后缀起点：`(第一根受影响的根块, 该根块的可见行下标)`。
    /// 插入只改锚点根块（含其后代）与后缀，前缀快照可以原样保留。
    fn insertion_dirty_region(
        &self,
        parent: Option<&Entity<Block>>,
        index: usize,
    ) -> Option<(usize, usize)> {
        match parent {
            None => {
                let first_root = index.min(self.roots.len());
                let visible_from = match self.roots.get(first_root) {
                    Some(root) => *self
                        .snapshot
                        .visible_index_by_entity
                        .get(&root.entity_id())?,
                    None => self.snapshot.visible.len(),
                };
                Some((first_root, visible_from))
            }
            Some(parent) => {
                let root = self
                    .root_ancestor_of(parent.entity_id())
                    .unwrap_or_else(|| parent.clone());
                let first_root = self
                    .roots
                    .iter()
                    .position(|candidate| candidate.entity_id() == root.entity_id())?;
                let visible_from = *self
                    .snapshot
                    .visible_index_by_entity
                    .get(&root.entity_id())?;
                Some((first_root, visible_from))
            }
        }
    }

    /// 结构 mutation 的通用入口：只有 `anchor` 所在的根块
    /// 及其后缀需要重排；前缀快照原样保留。
    pub(super) fn with_structure_mutation_from<R>(
        &mut self,
        anchor: EntityId,
        cx: &mut Context<Editor>,
        mutate: impl FnOnce(&mut Self, &mut Context<Editor>) -> R,
    ) -> R {
        self.flush_pending_tail(cx);
        self.flush_pending_source(cx);
        let dirty = self.dirty_region_for_entity(anchor);
        let result = mutate(self, cx);
        match dirty {
            Some((first_root, visible_from)) => {
                self.rebuild_metadata_and_snapshot_from_root(first_root, visible_from, cx)
            }
            None => self.rebuild_metadata_and_snapshot(cx),
        }
        result
    }

    /// 以 `entity_id` 所在根块为锚点做局部重排；算不出锚点时退回整棵。
    pub(super) fn rebuild_metadata_and_snapshot_from_entity(
        &mut self,
        entity_id: EntityId,
        cx: &mut Context<Editor>,
    ) {
        match self.dirty_region_for_entity(entity_id) {
            Some((first_root, visible_from)) => {
                self.rebuild_metadata_and_snapshot_from_root(first_root, visible_from, cx)
            }
            None => self.rebuild_metadata_and_snapshot(cx),
        }
    }

    fn dirty_region_for_entity(&self, entity_id: EntityId) -> Option<(usize, usize)> {
        let root = self.root_ancestor_of(entity_id)?;
        let first_root = self
            .roots
            .iter()
            .position(|candidate| candidate.entity_id() == root.entity_id())?;
        let visible_from = *self
            .snapshot
            .visible_index_by_entity
            .get(&root.entity_id())?;
        Some((first_root, visible_from))
    }

    /// 只重排从 `first_root` 起的快照后缀：截断可见行与索引，按保存的接缝
    /// 种子重跑这一段的同步。前缀根块的元数据与可见行原样保留。
    pub(super) fn rebuild_metadata_and_snapshot_from_root(
        &mut self,
        first_root: usize,
        visible_from: usize,
        cx: &mut Context<Editor>,
    ) {
        let started = std::time::Instant::now();
        let first_root = first_root.min(self.roots.len());
        let visible_from = visible_from.min(self.snapshot.visible.len());
        let mut suffix_roots = self.roots.split_off(first_root);
        Self::normalize_block_list(&mut suffix_roots, cx);
        self.roots.append(&mut suffix_roots);

        let removed: Vec<EntityId> = self
            .snapshot
            .visible
            .drain(visible_from..)
            .map(|visible| visible.entity.entity_id())
            .collect();
        self.snapshot.row_spacing.truncate(visible_from);
        for entity_id in &removed {
            self.snapshot.visible_index_by_entity.remove(entity_id);
            self.snapshot.location_by_entity.remove(entity_id);
            self.snapshot.last_visible_descendant_by_entity.remove(entity_id);
        }
        self.snapshot
            .math_blocks
            .retain(|(index, _)| *index < visible_from);
        self.snapshot.toc_rows = self
            .snapshot
            .row_spacing
            .iter()
            .filter(|row| row.is_toc)
            .count();

        let (numbered_list_ordinal, previous_was_list_item) = if first_root == 0 {
            (0, false)
        } else {
            let previous = &self.roots[first_root - 1];
            let previous_kind = previous.read(cx).kind();
            // 根级编号计数器只由根级编号列表推进（子块递归各用各的），
            // 从最近一根根级编号块回推。
            let numbered = self.roots[..first_root]
                .iter()
                .rev()
                .find(|root| root.read(cx).kind().is_numbered_list_item())
                .and_then(|root| root.read(cx).list_ordinal)
                .unwrap_or(0);
            (numbered, previous_kind.is_list_item())
        };
        Self::sync_block_list(
            &self.roots[first_root..],
            None,
            None,
            0,
            0,
            None,
            None,
            0,
            None,
            None,
            None,
            cx,
            &mut self.snapshot,
            SyncSeeds {
                numbered_list_ordinal,
                previous_was_list_item,
                reading_mode: None,
            },
        );
        for (offset, root) in self.roots[first_root..].iter().enumerate() {
            if let Some(location) = self.snapshot.location_by_entity.get_mut(&root.entity_id()) {
                if location.parent.is_none() {
                    location.index = first_root + offset;
                }
            }
        }
        self.snapshot_rebuilds
            .set(self.snapshot_rebuilds.get() + 1);
        self.row_meta_version = self.row_meta_version.wrapping_add(1);
        self.snapshot_nanos.set(
            self.snapshot_nanos.get() + started.elapsed().as_nanos().min(u64::MAX as u128) as u64,
        );
    }

    /// 与 [`Self::insert_blocks_at`] 相同，但**不先物化未建完的尾部**。
    ///
    /// 只给「插入点所在根块之后还有材料化根块」的结构命令用：这时写回
    /// 与快照都只涉及这一段，尾部字节原样留在缓冲区里，等后台续建。
    pub(super) fn insert_blocks_at_keeping_tail(
        &mut self,
        parent: Option<Entity<Block>>,
        index: usize,
        blocks: Vec<Entity<Block>>,
        cx: &mut Context<Editor>,
    ) {
        let dirty = self.insertion_dirty_region(parent.as_ref(), index);
        let result = self.insert_blocks_at_raw(parent, index, blocks, cx);
        match dirty {
            Some((first_root, visible_from)) => {
                self.rebuild_metadata_and_snapshot_from_root(first_root, visible_from, cx)
            }
            None => self.rebuild_metadata_and_snapshot(cx),
        }
        result
    }

    /// Runs a tree mutation and then eagerly rebuilds metadata and the visible
    /// snapshot exactly once for that mutation batch.
    /// P6a：同步物化原始字节尾部（代码/纯文本文档流式续建用）。
    pub(super) fn flush_pending_source(&mut self, cx: &mut Context<Editor>) {
        let Some(tail) = self.pending_source.take() else {
            return;
        };
        let kind = self
            .first_root()
            .map(|block| block.read(cx).kind())
            .unwrap_or(crate::components::BlockKind::Paragraph);
        let chunk_lines = super::file_drop::SOURCE_DOCUMENT_CHUNK_LINES;
        let mut offset = tail.next_byte;
        let mut line_start = tail.next_line + 1;
        let mut roots = Vec::new();
        loop {
            match super::file_drop::scan_chunk_end(tail.source.as_bytes(), offset, chunk_lines) {
                Some(end) => {
                    let is_last = end == tail.source.len();
                    let text = if is_last {
                        &tail.source[offset..]
                    } else {
                        &tail.source[offset..end - 1]
                    };
                    let block = Editor::new_block(cx, crate::components::BlockRecord::with_plain_text(kind.clone(), text));
                    let chunk_line_start = line_start;
                    block.update(cx, |block, _cx| {
                        block.set_source_document_mode();
                        block.set_source_line_start(chunk_line_start);
                    });
                    roots.push(block);
                    line_start += text.split('\n').count();
                    offset = end;
                    if is_last {
                        break;
                    }
                }
                None => {
                    let text = &tail.source[offset..];
                    if !text.is_empty() {
                        let block = Editor::new_block(
                            cx,
                            crate::components::BlockRecord::with_plain_text(kind, text),
                        );
                        let chunk_line_start = line_start;
                        block.update(cx, |block, _cx| {
                            block.set_source_document_mode();
                            block.set_source_line_start(chunk_line_start);
                        });
                        roots.push(block);
                    }
                    break;
                }
            }
        }
        self.append_roots(roots, cx);
    }

    #[cfg(test)]
    pub(super) fn with_structure_mutation<R>(
        &mut self,
        cx: &mut Context<Editor>,
        mutate: impl FnOnce(&mut Self, &mut Context<Editor>) -> R,
    ) -> R {
        self.flush_pending_tail(cx);
        self.flush_pending_source(cx);
        let result = mutate(self, cx);
        self.rebuild_metadata_and_snapshot(cx);
        result
    }

    /// Rebuilds tree metadata and cached visible-order data from the current
    /// roots.
    ///
    /// The pass first normalizes impossible runtime-only shapes by hoisting
    /// children out of leaf blocks. It then performs one DFS to update parent
    /// UUIDs, child UUID lists, render depth, numbered-list ordinals, and the
    /// visible snapshot.
    pub(super) fn rebuild_metadata_and_snapshot(&mut self, cx: &mut Context<Editor>) {
        let started = std::time::Instant::now();
        Self::normalize_block_list(&mut self.roots, cx);
        self.snapshot.clear();
        Self::sync_block_list(
            &self.roots,
            None,
            None,
            0,
            0,
            None,
            None,
            0,
            None,
            None,
            None,
            cx,
            &mut self.snapshot,
            SyncSeeds::default(),
        );
        self.snapshot_rebuilds
            .set(self.snapshot_rebuilds.get() + 1);
        self.row_meta_version = self.row_meta_version.wrapping_add(1);
        self.snapshot_nanos.set(
            self.snapshot_nanos.get() + started.elapsed().as_nanos().min(u64::MAX as u128) as u64,
        );
    }

    pub(super) fn take_children(
        block: &Entity<Block>,
        cx: &mut Context<Editor>,
    ) -> Vec<Entity<Block>> {
        let mut children = Vec::new();
        block.update(cx, |block, _cx| {
            children = std::mem::take(&mut block.children);
        });
        children
    }

    pub(super) fn insert_blocks_at_raw(
        &mut self,
        parent: Option<Entity<Block>>,
        index: usize,
        blocks: Vec<Entity<Block>>,
        cx: &mut Context<Editor>,
    ) {
        if blocks.is_empty() {
            return;
        }

        if let Some(parent) = parent {
            parent.update(cx, move |parent, _cx| {
                for (offset, block) in blocks.iter().cloned().enumerate() {
                    parent.children.insert(index + offset, block);
                }
            });
        } else {
            for (offset, block) in blocks.into_iter().enumerate() {
                self.roots.insert(index + offset, block);
            }
        }
    }

    pub(super) fn remove_block_by_id_raw(
        &mut self,
        entity_id: EntityId,
        cx: &mut Context<Editor>,
    ) -> Option<(Entity<Block>, BlockLocation)> {
        self.flush_pending_tail(cx);
        let location = self.find_block_location(entity_id)?;
        self.source_spans.remove(&entity_id);
        let removed = if let Some(parent) = location.parent.clone() {
            let mut removed = None;
            parent.update(cx, |parent, _cx| {
                removed = Some(parent.children.remove(location.index));
            });
            removed?
        } else {
            self.roots.remove(location.index)
        };

        Some((removed, location))
    }

    /// Normalizes a sibling list so only container-capable block kinds retain
    /// children.
    ///
    /// Children attached to leaf blocks are hoisted into the same parent list
    /// immediately after the leaf that previously owned them.
    fn normalize_block_list(blocks: &mut Vec<Entity<Block>>, cx: &mut Context<Editor>) {
        let mut index = 0;
        while index < blocks.len() {
            let block = blocks[index].clone();
            // 叶子块（绝大多数）没有子块：连 `std::mem::take` 都不做，
            // 每根块少一次实体写；容器只有本就有子块或子块被挪进来时
            // 才写回 children。
            let had_children = !block.read(cx).children.is_empty();
            let mut children = if had_children {
                #[cfg(test)]
                note_normalize_child_write();
                Self::take_children(&block, cx)
            } else {
                Vec::new()
            };
            Self::normalize_block_list(&mut children, cx);

            if block.read(cx).kind().supports_children() {
                if had_children || !children.is_empty() {
                    #[cfg(test)]
                    note_normalize_child_write();
                    block.update(cx, move |block, _cx| {
                        block.children = children;
                    });
                }
            } else if !children.is_empty() {
                blocks.splice(index + 1..index + 1, children);
            }

            index += 1;
        }
    }

    fn sync_block_list(
        blocks: &[Entity<Block>],
        parent_entity: Option<Entity<Block>>,
        parent_id: Option<uuid::Uuid>,
        list_depth: usize,
        inherited_quote_depth: usize,
        inherited_quote_group_anchor: Option<uuid::Uuid>,
        inherited_visible_quote_group_anchor: Option<uuid::Uuid>,
        inherited_callout_depth: usize,
        inherited_callout_anchor: Option<uuid::Uuid>,
        inherited_callout_variant: Option<CalloutVariant>,
        inherited_footnote_anchor: Option<uuid::Uuid>,
        cx: &mut Context<Editor>,
        snapshot: &mut VisibleTreeSnapshot,
        seeds: SyncSeeds,
    ) {
        let mut numbered_list_ordinal = seeds.numbered_list_ordinal;
        let mut previous_was_list_item = seeds.previous_was_list_item;
        // 续建块在整篇上下文重建前就能被点击，必须随父块立即继承只读状态。
        let reading_mode = seeds.reading_mode.or_else(|| {
            parent_entity.as_ref().and_then(|parent| parent.read(cx).reading_mode.clone())
        });
        for (index, block) in blocks.iter().enumerate() {
            #[cfg(test)]
            note_snapshot_sync_visit();
            let entity_id = block.entity_id();
            let (
                block_id,
                kind,
                children,
                is_empty_paragraph,
                had_toc,
                is_toc,
                dynamic_height,
                list_start,
                source_document_lines,
            ) = {
                let block_ref = block.read(cx);
                let kind = block_ref.kind();
                let children = block_ref.children.clone();
                // `[TOC]` 是一个段落的文本形状：这一段顺手读出来，折叠过滤那一趟
                // 就不必再为每个段落读一次实体（闸门：
                // `row_plan_rebuild_reads_only_the_headings_not_every_block`）。
                let title_visible = (kind == BlockKind::Paragraph)
                    .then(|| block_ref.render_cache.visible_text());
                (
                    block_ref.record.id,
                    kind,
                    children,
                    title_visible
                        .as_deref()
                        .is_some_and(|text| text.is_empty())
                        && block_ref.children.is_empty(),
                    title_visible.is_some() && !block_ref.toc_entries.is_empty(),
                    is_toc_paragraph(block_ref),
                    has_dynamic_row_height(block_ref),
                    block_ref.record.list_start,
                    block_ref.source_document_line_count(),
                )
            };
            let parent_is_list_item = parent_entity
                .as_ref()
                .is_some_and(|parent| parent.read(cx).kind().is_list_item());

            let content = children
                .iter()
                .map(|child| child.read(cx).record.id)
                .collect::<Vec<_>>();
            let list_ordinal = if kind.is_numbered_list_item() {
                // 作者写下号码的那一项照它落（`5. 一` 就是 5，不再被从头数成 1）；
                // 新建/拆出来的那一项没有写过的号，接着上一项往上数。空行断开的那一族
                // 头一项自己写着起始号，于是按那个号起跳（写着 `1.` 才从 1）。
                numbered_list_ordinal = match list_start {
                    Some(start) => start.max(1),
                    None => numbered_list_ordinal + 1,
                };
                Some(numbered_list_ordinal)
            } else {
                numbered_list_ordinal = 0;
                None
            };
            let is_quote_container = kind.is_quote_container();
            let own_callout_variant = kind.callout_variant();
            let quote_depth = inherited_quote_depth + usize::from(is_quote_container);
            let quote_group_anchor = if is_quote_container {
                inherited_quote_group_anchor.or(Some(block_id))
            } else {
                inherited_quote_group_anchor
            };
            let callout_depth =
                inherited_callout_depth + usize::from(own_callout_variant.is_some());
            let callout_anchor = if own_callout_variant.is_some() {
                Some(block_id)
            } else {
                inherited_callout_anchor
            };
            let callout_variant = own_callout_variant.or(inherited_callout_variant);
            let visible_quote_depth = quote_depth.saturating_sub(callout_depth);
            let visible_quote_group_anchor = match kind {
                BlockKind::Quote => inherited_visible_quote_group_anchor.or(Some(block_id)),
                BlockKind::Callout(_) => None,
                _ if visible_quote_depth == 0 => None,
                _ => inherited_visible_quote_group_anchor,
            };
            let child_visible_quote_group_anchor = if own_callout_variant.is_some() {
                None
            } else {
                visible_quote_group_anchor
            };
            let footnote_anchor = if kind.is_footnote_definition() {
                Some(block_id)
            } else {
                inherited_footnote_anchor
            };
            let child_list_depth = list_depth + usize::from(kind.is_list_item());
            let list_group_separator_candidate = is_empty_paragraph && previous_was_list_item;

            // 可见列表与行元数据成对记下：这一趟算出的锚点此刻还在局部变量里
            // （块上写的是上一趟的），行计划重建读这一份就够了，不必逐块读实体。
            let visible_index = snapshot.visible.len();
            let math_ordinal = if kind == BlockKind::MathBlock {
                snapshot.math_blocks.push((visible_index, block.clone()));
                Some(snapshot.math_blocks.len())
            } else {
                None
            };
            snapshot.visible.push(VisibleBlock {
                entity: block.clone(),
            });
            let row_spacing =
                super::render::RenderedRowSpacingInfo::from_visible_tree_sync(
                    &kind,
                    VisibleTreeAnchors {
                        quote_group_anchor,
                        visible_quote_group_anchor,
                        callout_anchor,
                        callout_variant,
                        footnote_anchor,
                    },
                    is_toc,
                    had_toc,
                    dynamic_height,
                    source_document_lines,
                );
            snapshot.row_spacing.push(row_spacing);
            if is_toc {
                snapshot.toc_rows += 1;
            }
            snapshot
                .visible_index_by_entity
                .insert(entity_id, visible_index);
            snapshot.location_by_entity.insert(
                entity_id,
                BlockLocation {
                    parent: parent_entity.clone(),
                    index,
                },
            );

            let reading_mode = reading_mode.clone();
            block.update(cx, move |block, cx| {
                if let Some(reading_mode) = reading_mode {
                    assign_if_changed!(block, reading_mode, Some(reading_mode));
                }
                assign_if_changed!(block.record, parent, parent_id);
                if block.record.content != content {
                    block.record.content = content.clone();
                    #[cfg(test)]
                    note_snapshot_field_write();
                }
                if block.render_depth_synced && block.render_depth != list_depth {
                    // 重新挂过：原文前缀的绝对宽度不再对应这一层，退回规范缩进。
                    block.record.source_line_prefixes.clear();
                }
                if !block.render_depth_synced {
                    block.render_depth_synced = true;
                    #[cfg(test)]
                    note_snapshot_field_write();
                }
                assign_if_changed!(block, render_depth, list_depth);
                assign_if_changed!(block, quote_depth, quote_depth);
                assign_if_changed!(block, quote_group_anchor, quote_group_anchor);
                assign_if_changed!(block, visible_quote_depth, visible_quote_depth);
                assign_if_changed!(block, visible_quote_group_anchor, visible_quote_group_anchor);
                assign_if_changed!(block, callout_depth, callout_depth);
                assign_if_changed!(block, callout_anchor, callout_anchor);
                assign_if_changed!(block, callout_variant, callout_variant);
                assign_if_changed!(block, footnote_anchor, footnote_anchor);
                assign_if_changed!(block, parent_is_list_item, parent_is_list_item);
                assign_if_changed!(block, list_ordinal, list_ordinal);
                if block.math_ordinal != math_ordinal {
                    block.math_ordinal = math_ordinal;
                    #[cfg(test)]
                    note_snapshot_field_write();
                    cx.notify();
                }
                assign_if_changed!(block, list_group_separator_candidate, list_group_separator_candidate);
            });

            let last_descendant_id = if children.is_empty() {
                entity_id
            } else {
                Self::sync_block_list(
                    &children,
                    Some(block.clone()),
                    Some(block_id),
                    child_list_depth,
                    quote_depth,
                    quote_group_anchor,
                    child_visible_quote_group_anchor,
                    callout_depth,
                    callout_anchor,
                    callout_variant,
                    footnote_anchor,
                    cx,
                    snapshot,
                    SyncSeeds::default(),
                );
                snapshot
                    .last_visible_descendant_by_entity
                    .get(&children.last().expect("children checked").entity_id())
                    .copied()
                    .unwrap_or_else(|| children.last().expect("children checked").entity_id())
            };

            // 叶子块的「最后可见后代」就是自己，不必进表：查询端按缺省值
            // 回落到自身。整篇都是段落时省掉每根块一次哈希插入。
            if !children.is_empty() {
                snapshot
                    .last_visible_descendant_by_entity
                    .insert(entity_id, last_descendant_id);
            }
            previous_was_list_item = kind.is_list_item();
        }
    }

    fn is_empty_root_paragraph(block: &Block) -> bool {
        block.kind() == BlockKind::Paragraph
            && block.record.title.visible_text().is_empty()
            && block.children.is_empty()
    }

    fn collect_root_markdown_lines(
        blocks: &[Entity<Block>],
        cx: &App,
        lines: &mut Vec<String>,
        tail: Option<&PendingTail>,
        mut spans: Option<&mut Vec<(gpui::EntityId, std::ops::Range<usize>)>>,
    ) {
        let mut pending_empty_roots = 0usize;
        let mut wrote_non_empty_root = false;
        let mut previous_was_list_item = false;

        for block in blocks {
            let block_ref = block.read(cx);
            if Self::is_empty_root_paragraph(block_ref) {
                pending_empty_roots += 1;
                continue;
            }

            let current_is_list_item = block_ref.kind().is_list_item();
            if wrote_non_empty_root {
                let separator_count = Self::root_separator_count(previous_was_list_item, current_is_list_item, pending_empty_roots);
                lines.extend(std::iter::repeat_n(String::new(), separator_count));
            } else if pending_empty_roots > 0 {
                lines.extend(std::iter::repeat_n(String::new(), pending_empty_roots));
            }

            let span_start = lines.len();
            Self::collect_single_block_markdown_lines(block_ref, 0, cx, lines);
            if let Some(spans) = spans.as_deref_mut() {
                spans.push((block.entity_id(), span_start..lines.len()));
            }
            wrote_non_empty_root = true;
            pending_empty_roots = 0;
            previous_was_list_item = current_is_list_item;
        }

        if let Some(tail) = tail {
            // The not-yet-built remainder takes the place of the next non-empty
            // root, so it gets the same separator a parsed root would: a blank
            // run kept 1:1 after a list item continues that list group with no
            // extra blank line, every other junction gets one.
            let next_is_list_item = tail
                .lines
                .get(tail.next_line)
                .is_some_and(|line| line_is_list_marker(line));
            let separator_count = if !wrote_non_empty_root {
                pending_empty_roots
            } else {
                Self::root_separator_count(previous_was_list_item, next_is_list_item, pending_empty_roots)
            };
            lines.extend(std::iter::repeat_n(String::new(), separator_count));
            lines.extend(tail.lines[tail.next_line..].iter().cloned());
            return;
        }

        if wrote_non_empty_root {
            if pending_empty_roots > 0 {
                lines.extend(std::iter::repeat_n(String::new(), pending_empty_roots + 1));
            }
        } else if pending_empty_roots > 1 {
            lines.extend(std::iter::repeat_n(String::new(), pending_empty_roots));
        }
    }

    pub(crate) fn root_separator_count(previous_is_list_item: bool, current_is_list_item: bool, empty_roots: usize) -> usize {
        empty_roots + usize::from(!(previous_is_list_item && current_is_list_item))
    }

    /// 这一块在文件里每一行让开几字节：开栏行、每条内容行、闭合行。读侧用的就是这份账
    /// （`recorded_fence_prefixes`），写侧落笔也得按它——两边一不一致，未编辑的行就会被
    /// 重拼出来的记号改写。没有围栏行（缩进代码块）、行数对不上，都算这份账用不了。
    ///
    /// 引用里的也不适用：那份账把上级吃掉的 `> ` 一并记在里面，而引用那一段是父块给每一行
    /// 补的记号，按这份数字再落一遍空格就成了 `>   ` 那种双重让位（口径与读侧同一处收口）。
    fn recorded_code_block_widths(
        block_ref: &Block,
        content: &str,
    ) -> Option<(usize, Vec<usize>, usize)> {
        if block_ref.quote_depth > 0 {
            return None;
        }
        let (open, close) = block_ref.record.source_fence_lines?;
        let prefixes = &block_ref.record.source_line_prefixes;
        if prefixes.len() != content.split('\n').count() {
            return None;
        }
        Some((
            open as usize,
            prefixes.iter().map(|width| *width as usize).collect(),
            close as usize,
        ))
    }

    fn collect_single_block_markdown_lines(
        block_ref: &Block,
        list_depth: usize,
        cx: &App,
        lines: &mut Vec<String>,
    ) {
        match block_ref.kind() {
            BlockKind::Table => {
                if let Some(table) = block_ref.record.table.as_ref() {
                    lines.extend(serialize_table_markdown_lines(table));
                }
            }
            BlockKind::CodeBlock { language } => {
                let lang_str = language.as_ref().map(|s| s.as_ref()).unwrap_or("");
                let content = block_ref.record.title.visible_text();
                let fence = super::persistence::safe_code_fence_with_info(
                    &content,
                    language.as_ref().map(|language| language.as_ref()),
                );
                // 每一行让开几字节先问解析期记下的那份账（不变式 23）：按 `list_depth`
                // 拼「每级两个空格」会把列表项里那四格缩进洗成两格，用户没碰的行也跟着改。
                if let Some((open, widths, close)) =
                    Self::recorded_code_block_widths(block_ref, &content)
                {
                    lines.push(format!("{}{fence}{lang_str}", " ".repeat(open)));
                    for (code_line, width) in content.split('\n').zip(widths) {
                        lines.push(format!("{}{code_line}", " ".repeat(width)));
                    }
                    lines.push(format!("{}{fence}", " ".repeat(close)));
                    return;
                }
                // 账上 `source_fence_lines` 是 `None` 说明文件里根本没有围栏行（缩进代码
                // 块）：那就只补每行的缩进，别补那一对 phantom 围栏行——补了等于在按键
                // 路径上把用户那一族换了形状。引用里的那一族同样不接（那份账把上级吃掉
                // 的 `> ` 也记在里面，父块还要再补一遍记号）。
                // 账上 `code_is_indented` 说的是文件里根本没有围栏行（缩进代码块）：那就
                // 只补每一行让开的位数，别发明那一对 phantom 围栏行。引用里的那一族不接
                // （父块还要补记号，这份账把上级吃掉的字节也记在里面了）。
                if block_ref.quote_depth == 0 && block_ref.record.code_is_indented {
                    let model_lines: Vec<&str> = content.split('\n').collect();
                    let widths: Vec<usize> = if block_ref.record.source_line_prefixes.len()
                        == model_lines.len()
                    {
                        block_ref
                            .record
                            .source_line_prefixes
                            .iter()
                            .map(|width| *width as usize)
                            .collect()
                    } else {
                        // 账缺了也按缩进那一族落笔：四格是这一族在文件里的最低门槛。
                        vec![4; model_lines.len()]
                    };
                    for (code_line, width) in model_lines.into_iter().zip(widths) {
                        lines.push(format!("{}{code_line}", " ".repeat(width)));
                    }
                    return;
                }
                let indentation = "  ".repeat(list_depth);
                lines.push(format!("{indentation}{fence}{lang_str}"));
                for code_line in content.split('\n') {
                    lines.push(format!("{indentation}{code_line}"));
                }
                lines.push(format!("{indentation}{fence}"));
            }
            BlockKind::Quote => {
                // 单行引用的尾随空格只有原文知道：根级空引用按记录的整行写回，
                // 补成规范 `> ` 会把未编辑的行改写。
                if list_depth == 0
                    && block_ref.children.is_empty()
                    && block_ref.record.title.visible_text().is_empty()
                    && let Some(literal) = block_ref.record.quote_literal.as_ref()
                {
                    lines.push(literal.to_string());
                    return;
                }
                let title_markdown =
                    CalloutVariant::escape_plain_quote_header(&block_ref.record.title_markdown());
                let indentation = "  ".repeat(list_depth);
                let mut body: Vec<String> = Vec::new();
                if !title_markdown.is_empty() || block_ref.children.is_empty() {
                    body.extend(title_markdown.split('\n').map(|line| line.to_string()));
                }

                if !block_ref.children.is_empty() {
                    let mut child_lines = Vec::new();
                    Self::collect_markdown_lines(
                        &block_ref.children,
                        list_depth,
                        cx,
                        &mut child_lines,
                        false,
                    );
                    // 子块序列化返回的是「块内容」字符串，列表项/代码块的多行会在
                    // 一个元素里带换行；引用记号要按物理行加，先摊平。
                    body.extend(
                        child_lines
                            .into_iter()
                            .flat_map(|line| line.split('\n').map(str::to_string).collect::<Vec<_>>()),
                    );
                }

                // 引用每一行的记号写法是文件里的事实：`> `、不带空格的 `>`、懒续行干脆
                // 没有记号。解析期已经记下每一行让开几字节，落笔就按它补——按模型统一拼
                // `> ` 会把没碰过的那几行改写（`>乙引用` 变成 `> 乙引用`，空行多出尾随
                // 空格），那是「格式化文档」才许做的事。
                if list_depth == 0 {
                    let widths = block_ref
                        .record
                        .quote_marker_widths
                        .as_deref()
                        .unwrap_or_default();
                    // 第一行必须有记号：`>` 是这一族存在的根据，记成 0 说明这份账不是
                    // 从引用行上来的（比如刚用 `> ` 快捷键造出来的空引用，账还是段落那份）。
                    if !widths.first().is_some_and(|width| *width >= 1) {
                        lines.extend(body.into_iter().map(|line| format!("{indentation}> {line}")));
                        return;
                    }
                    if widths.len() == body.len() {
                        for (line, width) in body.iter().zip(widths) {
                            let width = *width as usize;
                            let marker = if width == 0 {
                                String::new()
                            } else {
                                format!(">{}", " ".repeat(width - 1))
                            };
                            lines.push(format!("{marker}{line}"));
                        }
                        return;
                    }
                }
                lines.extend(body.into_iter().map(|line| format!("{indentation}> {line}")));
            }
            BlockKind::Callout(variant) => {
                let indentation = "  ".repeat(list_depth);
                lines.push(format!(
                    "{indentation}> {}",
                    variant.header_markdown_with(
                        block_ref.record.callout_marker.as_ref().map(SharedString::as_str),
                        &block_ref.record.title_markdown()
                    )
                ));
                if !block_ref.children.is_empty() {
                    let mut child_lines = Vec::new();
                    Self::collect_markdown_lines(
                        &block_ref.children,
                        list_depth,
                        cx,
                        &mut child_lines,
                        false,
                    );
                    lines.extend(child_lines.into_iter().flat_map(|line| {
                        line.split('\n')
                            .map(|line| format!("{indentation}> {line}"))
                            .collect::<Vec<_>>()
                    }));
                }
            }
            BlockKind::FootnoteDefinition => {
                let indentation = "  ".repeat(list_depth);
                let id = block_ref.record.title.visible_text();
                if block_ref.children.is_empty() {
                    lines.push(format!("{indentation}[^{}]:", id));
                    return;
                }

                let first_child = block_ref.children.first().cloned().expect("checked");
                let first_is_paragraph = first_child.read(cx).kind() == BlockKind::Paragraph;
                if first_is_paragraph {
                    let first_title = first_child.read(cx).record.title_markdown();
                    let mut first_lines = first_title.split('\n');
                    let first_line = first_lines.next().unwrap_or_default();
                    lines.push(format!("{indentation}[^{}]: {}", id, first_line));
                    for line in first_lines {
                        if line.is_empty() {
                            lines.push(String::new());
                        } else {
                            lines.push(format!("{indentation}    {line}"));
                        }
                    }

                    if block_ref.children.len() > 1 {
                        // 段间空行数按解析期记在下一段上的账写回：一个空行
                        // 不多补，两个也不吞；紧邻的列表项之间本来就不空行。
                        let mut previous_kind = Some(block_ref.children[0].read(cx).kind());
                        for child in &block_ref.children[1..] {
                            let child_ref = child.read(cx);
                            let tight_list_items = previous_kind
                                .as_ref()
                                .is_some_and(|previous| {
                                    previous.is_list_item() && child_ref.kind().is_list_item()
                                });
                            let blanks = if tight_list_items {
                                child_ref.record.source_separator_bytes
                            } else {
                                child_ref.record.source_separator_bytes.max(1)
                            };
                            for _ in 0..blanks {
                                lines.push(String::new());
                            }
                            Self::collect_single_block_markdown_lines(
                                child_ref,
                                2,
                                cx,
                                lines,
                            );
                            previous_kind = Some(child_ref.kind());
                        }
                    }
                } else {
                    lines.push(format!("{indentation}[^{}]:", id));
                    Self::collect_markdown_lines(&block_ref.children, 2, cx, lines, true);
                }
            }
            BlockKind::RawMarkdown
            | BlockKind::FrontMatter
            | BlockKind::Comment
            | BlockKind::HtmlBlock
            | BlockKind::MathBlock
            | BlockKind::MermaidBlock => {
                let indentation = "  ".repeat(list_depth);
                let raw_markdown = block_ref
                    .record
                    .raw_fallback
                    .clone()
                    .unwrap_or_else(|| block_ref.record.title_markdown());
                for line in raw_markdown.split('\n') {
                    if indentation.is_empty() {
                        lines.push(line.to_string());
                    } else {
                        lines.push(format!("{indentation}{line}"));
                    }
                }
            }
            BlockKind::BulletedListItem
            | BlockKind::TaskListItem { .. }
            | BlockKind::NumberedListItem => {
                let indentation = "  ".repeat(list_depth);
                let child_list_depth = list_depth + 1;
                // 裸记号（`-`/`1.` 行尾没有空格的空项）：账上首行让开的字节正好是
                // 缩进加记号本身时，这一行在文件里就只有记号——按模型拼会多出一个
                // 尾随空格，把没碰过的字节改写掉。
                let marker_bytes = match block_ref.kind() {
                    BlockKind::NumberedListItem => {
                        block_ref.list_ordinal.unwrap_or(1).to_string().len() + 1
                    }
                    _ => 1,
                };
                let bare_marker = block_ref.record.title.visible_text().is_empty()
                    && block_ref.record.source_line_prefixes.first()
                        == Some(&((indentation.len() + marker_bytes) as u32));
                // 项标记后直接跟公式（`- $$…$$`）：公式本来长在标记行上，首行并回
                // 标记行、续行用子块缩进，不能先落一行空标题（`- `）再缩进公式——
                // 3 行会被写成 4 行。
                let marker_math_child = if block_ref.record.math_on_marker_line
                    && block_ref.record.title.visible_text().is_empty()
                {
                    block_ref.children.first().and_then(|child| {
                        (child.read(cx).kind() == BlockKind::MathBlock).then(|| child.clone())
                    })
                } else {
                    None
                };
                if bare_marker {
                    let marker = match block_ref.kind() {
                        BlockKind::NumberedListItem => format!(
                            "{}{}",
                            block_ref.list_ordinal.unwrap_or(1),
                            block_ref.record.list_marker.delimiter_or_default()
                        ),
                        _ => block_ref.record.list_marker.bullet_or_default().to_string(),
                    };
                    lines.push(format!("{indentation}{marker}"));
                } else if let Some(math_child) = marker_math_child.as_ref() {
                    let math_ref = math_child.read(cx);
                    let raw = math_ref
                        .record
                        .raw_fallback
                        .clone()
                        .unwrap_or_else(|| math_ref.record.title_markdown());
                    let mut math_lines = raw.split('\n');
                    // 空标题时 `markdown_line` 落的就是标记前缀本身（尾随空格在内）。
                    let marker_line =
                        block_ref
                            .record
                            .markdown_line_with_root(
                                list_depth,
                                block_ref.list_ordinal,
                                block_ref.quote_depth == 0,
                            );
                    lines.push(format!(
                        "{marker_line}{}",
                        math_lines.next().unwrap_or_default()
                    ));
                    let child_indentation = "  ".repeat(child_list_depth);
                    for line in math_lines {
                        lines.push(format!("{child_indentation}{line}"));
                    }
                } else {
                    lines.push(
                        block_ref
                            .record
                            .markdown_line_with_root(
                                list_depth,
                                block_ref.list_ordinal,
                                block_ref.quote_depth == 0,
                            ),
                    );
                }
                // 首个公式子块已经并进标记行时不再重复落笔。
                let skipped_children = usize::from(marker_math_child.is_some());
                for child in block_ref.children.get(skipped_children..).unwrap_or_default() {
                    let child_ref = child.read(cx);
                    if Self::list_child_requires_leading_blank_line(child_ref) {
                        lines.push(String::new());
                    }
                    Self::collect_single_block_markdown_lines(
                        child_ref,
                        child_list_depth,
                        cx,
                        lines,
                    );
                }
            }
            BlockKind::Heading { .. } => {
                // Setext 标题（根级才有）写回照抄下划线原文：ATX 是规范写法，
                // 但文件里写的是 `Title\n===`，未编辑的标题不该被换形状。
                let setext_underline = if list_depth == 0 && block_ref.quote_depth == 0 {
                    block_ref.record.setext_underline.clone()
                } else {
                    None
                };
                if let Some(underline) = setext_underline {
                    for line in block_ref.record.title_markdown().split('\n') {
                        lines.push(line.to_string());
                    }
                    lines.push(underline);
                } else {
                    lines.push(
                        block_ref
                            .record
                            .markdown_line_with_root(
                                list_depth,
                                block_ref.list_ordinal,
                                block_ref.quote_depth == 0,
                            ),
                    );
                    let child_list_depth = list_depth + usize::from(block_ref.kind().is_list_item());
                    Self::collect_markdown_lines(
                        &block_ref.children,
                        child_list_depth,
                        cx,
                        lines,
                        false,
                    );
                }
            }
            _ => {
                lines.push(
                    block_ref
                        .record
                        .markdown_line_with_root(
                            list_depth,
                            block_ref.list_ordinal,
                            block_ref.quote_depth == 0,
                        ),
                );
                let child_list_depth = list_depth + usize::from(block_ref.kind().is_list_item());
                Self::collect_markdown_lines(
                    &block_ref.children,
                    child_list_depth,
                    cx,
                    lines,
                    false,
                );
            }
        }
    }

    fn list_child_requires_leading_blank_line(block_ref: &Block) -> bool {
        if block_ref.kind() != BlockKind::Paragraph || !block_ref.children.is_empty() {
            return false;
        }

        let markdown = block_ref.record.title_markdown();
        !markdown.is_empty() && parse_standalone_image(&markdown).is_none()
    }

    fn collect_markdown_lines(
        blocks: &[Entity<Block>],
        depth: usize,
        cx: &App,
        lines: &mut Vec<String>,
        blank_line_between_siblings: bool,
    ) {
        let mut first = true;
        let mut previous_was_list_item = false;
        for block in blocks {
            let current_is_list_item = block.read(cx).kind().is_list_item();
            if !first
                && blank_line_between_siblings
                && !(previous_was_list_item && current_is_list_item)
            {
                lines.push(String::new());
            }
            first = false;

            let block_ref = block.read(cx);
            Self::collect_single_block_markdown_lines(block_ref, depth, cx, lines);
            previous_was_list_item = current_is_list_item;
        }
    }
}


#[cfg(test)]
mod tests;

#[cfg(test)]
thread_local! { pub(super) static ROOT_LOOKUP_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
