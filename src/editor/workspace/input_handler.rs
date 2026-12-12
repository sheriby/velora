use super::*;

// 正文块与 Kit 输入持有各自的输入法状态，Editor 仅处理自身浮层草稿。
impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let kind = self.active_overlay_input(window)?;
        let text = self.input_text(kind);
        let start = search_utf16_to_utf8(text, range.start);
        let end = search_utf16_to_utf8(text, range.end).max(start);
        *actual_range = Some(search_utf8_to_utf16(text, start)..search_utf8_to_utf16(text, end));
        Some(text[start..end].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let kind = self.active_overlay_input(window)?;
        let text = self.input_text(kind).to_string();
        let range = self.input_selection(kind);
        Some(UTF16Selection {
            range: search_utf8_to_utf16(&text, range.start)..search_utf8_to_utf16(&text, range.end),
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        let kind = self.active_overlay_input(window)?;
        let text = self.input_text(kind).to_string();
        self.input_marked(kind).map(|range| {
            search_utf8_to_utf16(&text, range.start)..search_utf8_to_utf16(&text, range.end)
        })
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(kind) = self.active_overlay_input(window) else {
            return;
        };
        let was_marked = self.input_marked(kind).is_some();
        match kind {
            OverlayInputKind::FormulaEditor => {
                if let Some(state) = self.formula_editor.as_mut() {
                    state.marked_range = None;
                }
            }
        }
        if was_marked {
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(kind) = self.active_overlay_input(window) else {
            return;
        };
        let query = self.input_text(kind).to_string();
        let range = range
            .map(|range| {
                search_utf16_to_utf8(&query, range.start)..search_utf16_to_utf8(&query, range.end)
            })
            .or_else(|| self.input_marked(kind))
            .unwrap_or_else(|| self.input_selection(kind));
        self.replace_overlay_input_text(kind, range, text, None, false, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(kind) = self.active_overlay_input(window) else {
            return;
        };
        let query = self.input_text(kind).to_string();
        let range = range
            .map(|range| {
                search_utf16_to_utf8(&query, range.start)..search_utf16_to_utf8(&query, range.end)
            })
            .or_else(|| self.input_marked(kind))
            .unwrap_or_else(|| self.input_selection(kind));
        let selected = new_selected_range.map(|range| {
            search_utf16_to_utf8(new_text, range.start)..search_utf16_to_utf8(new_text, range.end)
        });
        self.replace_overlay_input_text(kind, range, new_text, selected, true, cx);
    }

    fn bounds_for_range(
        &mut self,
        _range: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(bounds)
    }

    fn character_index_for_point(
        &mut self,
        _position: Point<Pixels>,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let kind = self.active_overlay_input(window)?;
        Some(self.input_text(kind).encode_utf16().count())
    }
}

/// 搜索允许展示相交的模糊命中。替换按源顺序取互不相交的一组，计数和写回共用。
pub(super) fn replacement_ranges(hits: &[SearchHit]) -> impl Iterator<Item = std::ops::Range<usize>> + '_ {
    let mut end = 0;
    hits.iter().filter_map(move |hit| {
        if hit.range.start < end {
            return None;
        }
        end = hit.range.end;
        Some(hit.range.clone())
    })
}

pub(crate) fn count_matches_in_source(source: &str, matcher: &SearchMatcher) -> usize {
    replacement_ranges(&matcher.find_all_in_text(source)).count()
}

pub(crate) fn replace_in_source(source: &str, matcher: &SearchMatcher, replacement: &str) -> String {
    let mut updated = String::with_capacity(source.len());
    let mut cursor = 0;
    for range in replacement_ranges(&matcher.find_all_in_text(source)) {
        if let Some(gap) = source.get(cursor..range.start) {
            updated.push_str(gap);
            updated.push_str(replacement);
            cursor = range.end;
        }
    }
    if let Some(suffix) = source.get(cursor..) {
        updated.push_str(suffix);
    }
    updated
}

/// 悬停提示要用到的两样东西：节点种类（里面是路径）与显示名。
///
/// 整棵 `WorkspaceTreeNode` 带着子树，克隆它比一次 `fs::metadata` 贵得多；而提示的
/// 那次 stat 只有用户真的悬停时才该付。行构造期先把这两样搬进惰性回调，帧上就只剩
/// 一次路径克隆。
#[derive(Clone)]
pub(crate) struct TreeTooltipFacts {
    kind: WorkspaceTreeKind,
    label: String,
}

impl TreeTooltipFacts {
    pub(crate) fn from_node(node: &WorkspaceTreeNode) -> Self {
        Self {
            kind: node.kind.clone(),
            label: node.label.clone(),
        }
    }

    fn is_dir(&self) -> bool {
        matches!(self.kind, WorkspaceTreeKind::Directory(_))
    }
}

/// Hover tooltip text for a tree node: relative path, size, and modified time
/// for files; just the path for directories (roadmap D7).
pub(crate) fn tree_node_tooltip(node: &TreeTooltipFacts) -> String {
    let path = match &node.kind {
        WorkspaceTreeKind::Directory(path)
        | WorkspaceTreeKind::MarkdownFile(path)
        | WorkspaceTreeKind::CodeFile(path)
        | WorkspaceTreeKind::OtherFile(path) => path,
        WorkspaceTreeKind::Heading { .. } => return node.label.clone(),
    };
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(_) => return node.label.clone(),
    };
    if node.is_dir() {
        return node.label.clone();
    }
    let size = metadata.len();
    let size_text = if size >= 1024 * 1024 {
        format!("{:.1} MiB", size as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.1} KiB", size as f64 / 1024.0)
    };
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| {
            time.duration_since(std::time::UNIX_EPOCH).ok()
        })
        .map(|elapsed| {
            let seconds = elapsed.as_secs();
            chrono_like_date_string(seconds)
        })
        .unwrap_or_default();
    format!("{} · {} · {modified}", node.label, size_text)
}

pub(crate) fn chrono_like_date_string(seconds: u64) -> String {
    let days = seconds / 86_400;
    // Civil-from-days algorithm (Howard Hinnant) for a UTC date.
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    let seconds_of_day = seconds % 86_400;
    let (hour, minute) = (seconds_of_day / 3600, (seconds_of_day % 3600) / 60);
    format!("{y:04}-{m:02}-{d:02} {hour:02}:{minute:02}")
}

pub(crate) fn file_label(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

pub(crate) fn file_node_id(path: &Path) -> String {
    // id 必须与来源无关：同一条路径从 `canonicalize`（Windows 带 `\\?\` 前缀）
    // 和从 `read_dir` 拿到的写法可能不同，直接拼字符串会让「按路径找节点」在
    // Windows 上找不到。
    let normalized = crate::file_url::strip_verbatim_prefix(path);
    format!("file:{}", normalized.to_string_lossy())
}

pub(crate) fn stable_node_hash(id: &str) -> u64 {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    id.hash(&mut hasher);
    hasher.finish()
}

pub(crate) fn clamp_workspace_panel_width(width: f32, available_width: f32) -> f32 {
    let maximum = (available_width - 320.0).clamp(WORKSPACE_PANEL_MIN_WIDTH, 600.0);
    width.clamp(WORKSPACE_PANEL_MIN_WIDTH, maximum)
}

pub(crate) fn prune_outline_state(workspace: &mut WorkspaceState, outline: &[WorkspaceTreeNode]) {
    let mut current_ids = HashSet::new();
    collect_node_ids(outline, &mut current_ids);
    workspace
        .expanded
        .retain(|id| !is_outline_node_id(id) || current_ids.contains(id));

    if matches!(
        &workspace.selected,
        Some(WorkspaceSelection::Outline(id)) if !current_ids.contains(id)
    ) {
        workspace.selected = None;
    }
}

pub(crate) fn collect_node_ids(nodes: &[WorkspaceTreeNode], ids: &mut HashSet<String>) {
    for node in nodes {
        ids.insert(node.id.clone());
        collect_node_ids(&node.children, ids);
    }
}

/// 大纲节点 id 带行号，标题上方增删一行就会让整棵树换一套 id；展开与选中按
/// id 记账，换 id 等于把状态清空再按默认层级重铺。重拼前后各按文档序取一份
/// 标题清单，用「层级 + 文字」在旧清单里顺序对位，把状态迁到新 id 上。
pub(crate) fn migrate_outline_state(
    expanded: &mut HashSet<String>,
    selected: &mut Option<WorkspaceSelection>,
    previous: &[WorkspaceTreeNode],
    next: &[WorkspaceTreeNode],
) {
    fn signatures(nodes: &[WorkspaceTreeNode], out: &mut Vec<(String, u8, String)>) {
        for node in nodes {
            if let WorkspaceTreeKind::Heading { level, .. } = node.kind {
                out.push((node.id.clone(), level, node.label.clone()));
            }
            signatures(&node.children, out);
        }
    }
    let mut old = Vec::new();
    signatures(previous, &mut old);
    if old.is_empty() {
        return;
    }
    let mut new = Vec::with_capacity(old.len());
    signatures(next, &mut new);

    let mut mapping = HashMap::new();
    let mut cursor = 0;
    for (new_id, level, label) in &new {
        while let Some((old_id, old_level, old_label)) = old.get(cursor) {
            cursor += 1;
            if old_level == level && old_label == label {
                mapping.insert(old_id.as_str(), new_id.as_str());
                break;
            }
        }
    }
    if mapping.is_empty() {
        return;
    }
    if expanded
        .iter()
        .any(|id| mapping.get(id.as_str()).is_some_and(|next| *next != id))
    {
        *expanded = expanded
            .iter()
            .map(|id| match mapping.get(id.as_str()) {
                Some(next) if is_outline_node_id(id) => (*next).to_string(),
                _ => id.clone(),
            })
            .collect();
    }
    if let Some(WorkspaceSelection::Outline(id)) = selected.as_ref()
        && let Some(next) = mapping.get(id.as_str())
    {
        *selected = Some(WorkspaceSelection::Outline((*next).to_string()));
    }
}

pub(crate) fn is_outline_node_id(id: &str) -> bool {
    id.starts_with("outline:")
}

/// Marks every heading node at or above `max_level` expanded so the outline
/// opens down to that level (level 2 = H1/H2 expanded, showing H3 leaves).
pub(crate) fn expand_outline_to_level(
    nodes: &[WorkspaceTreeNode],
    max_level: u8,
    expanded: &mut HashSet<String>,
) {
    for node in nodes {
        if let WorkspaceTreeKind::Heading { level, .. } = &node.kind {
            if *level <= max_level {
                expanded.insert(node.id.clone());
            }
        }
        expand_outline_to_level(&node.children, max_level, expanded);
    }
}

/// 把大纲树压平为 `[TOC]` 块用的条目列表（roadmap C2），保持文档顺序。
pub(crate) fn flatten_outline_entries(nodes: &[WorkspaceTreeNode]) -> Vec<TocEntry> {
    fn visit(nodes: &[WorkspaceTreeNode], entries: &mut Vec<TocEntry>) {
        for node in nodes {
            if let WorkspaceTreeKind::Heading { line, level } = node.kind {
                entries.push(TocEntry {
                    level,
                    title: node.label.clone(),
                    line,
                });
            }
            visit(&node.children, entries);
        }
    }
    let mut entries = Vec::new();
    visit(nodes, &mut entries);
    entries
}

/// 一条标题在大纲里的位置：整篇行号、层级、标题文字。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OutlineHeading {
    pub(crate) line: usize,
    pub(crate) level: u8,
    pub(crate) label: String,
}

/// 走到某一行时的围栏状态：`None` 是围栏外，`Some((记号字符, 记号长度))` 是还在
/// 某个围栏里面。闭栏要认得开栏用的字符与长度，所以只带一个 bool 不够——
/// 反引号围栏里的 `~~~` 不是闭栏。
pub(crate) type OutlineFence = Option<(char, usize)>;

/// 一根块在大纲里的那一份，按「这块自己的行」算好存着。
///
/// 分块扫再拼起来，与整篇扫一遍，必须给出同一个结果：`headings` 由
/// [`outline_headings`] 这同一个函数产出，行号只是差了 `first_line`。
/// 源码视图按固定行数切片，围栏、文首属性和 Setext 标题都可能跨片。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OutlineSegment {
    /// 围栏状态变了必须重新扫描。围栏内的 `#` 不参与大纲。
    pub(crate) fence_in: OutlineFence,
    /// 片首有多少行仍在文首属性里。
    pub(crate) metadata_lines: usize,
    /// Setext 下划线需要回看前片时，首个不合格的行也是缓存依赖。
    pub(crate) lookbehind: usize,
    /// 这段第一行在整篇里的行号。存绝对行号，但块整体上移/下移时可以用
    /// [`Self::shifted_to`] 平移，不必回头重扫字节。
    pub(crate) first_line: usize,
    /// 扫这一段时它占的字节数。字节数变了就说明这段的字节被重新分配过（拆块、合块
    /// 把接缝挪了位置），那份摘要不再是这段的了——必须重扫。
    pub(crate) byte_len: usize,
    /// 这段有几行（闸门用它数「一次按键真重扫了多少行」）。
    pub(crate) lines: usize,
    pub(crate) headings: Vec<OutlineHeading>,
    /// 退出这段时的围栏状态，交给下一段接着扫。
    pub(crate) fence_out: OutlineFence,
}

impl OutlineSegment {
    pub(super) fn can_reuse_prefix(
        &self,
        first_line: usize,
        dirty: Option<&Range<usize>>,
        buffer: &crate::editor::buffer::TextBuffer,
    ) -> bool {
        self.lookbehind == 0 || (self.first_line == first_line && dirty.is_none_or(|region| {
            // 删除整行时新范围可能为空，仍然要检查它的起点。
            region.end < buffer.line_start(first_line.saturating_sub(self.lookbehind))
                || region.start >= buffer.line_start(first_line)
        }))
    }

    /// 平移行号（内容没变，只是这块被上面的编辑挪了位置）。
    pub(crate) fn shifted_to(&self, first_line: usize) -> Self {
        let delta = first_line as i64 - self.first_line as i64;
        Self {
            fence_in: self.fence_in,
            metadata_lines: self.metadata_lines,
            lookbehind: self.lookbehind,
            first_line,
            byte_len: self.byte_len,
            lines: self.lines,
            headings: self
                .headings
                .iter()
                .map(|heading| OutlineHeading {
                    line: (heading.line as i64 + delta).max(0) as usize,
                    level: heading.level,
                    label: heading.label.clone(),
                })
                .collect(),
            fence_out: self.fence_out,
        }
    }

    /// 内容与另一段相同吗？行号平移不算内容变了。
    pub(crate) fn same_content_as(&self, other: &Self) -> bool {
        self.fence_in == other.fence_in
            && self.fence_out == other.fence_out
            && self.lines == other.lines
            && self.headings.len() == other.headings.len()
            && self
                .headings
                .iter()
                .zip(other.headings.iter())
                .all(|(mine, theirs)| {
                    mine.level == theirs.level
                        && mine.label == theirs.label
                        && mine.line == theirs.line
                })
    }
}

/// 扫一段行，按出现顺序取出其中的标题。`first_line` 是这段第一行在整篇里的行号，
/// `fence_in` 是走到这一段时的围栏状态（源码视图按行切片时，``` 会跨过片与片的接缝，
/// 后一片是从围栏**里面**开始的）。返回退出时的围栏状态，交给下一段接着用。
///
/// 大纲读的是文件里的那份文本，所以 Setext 标题必须在这里也认得——以前它读重新
/// 序列化的文本，Setext 已经被转成 `#` 才进来。
pub(super) fn outline_headings(
    first_line: usize,
    lines: &str,
    fence_in: OutlineFence,
    body_start: usize,
    source_buffer: Option<&crate::editor::buffer::TextBuffer>,
) -> OutlineSegment {
    let mut headings = Vec::new();
    let mut fence = fence_in;
    let metadata_lines = body_start.saturating_sub(first_line);
    let mut lookbehind = 0;
    let mut paragraph_start = metadata_lines;
    let mut byte_end = 0;
    for (offset, raw) in lines.split_inclusive('\n').enumerate() {
        let byte_start = byte_end;
        byte_end += raw.len();
        if offset < metadata_lines {
            continue;
        }
        let line = raw.trim_end_matches(['\n', '\r']);
        if let Some((marker, len)) = fence {
            if crate::components::BlockKind::closes_code_fence(line, marker, len) {
                fence = None;
            }
            paragraph_start = offset + 1;
            continue;
        }

        // 围栏判据与块树同一处（`BlockKind`）：行首缩进、记号同族、长度都按那一份。
        // 以前这里用 `trim_start()` 之后的行判，四格缩进的 ``` 当场出栏，代码块里的
        // `#` 就成了大纲条目（`[TOC]` 跟着生成错误的目录）。
        if let Some(opener) = crate::components::BlockKind::parse_code_fence_opening(
            crate::components::BlockKind::strip_code_fence_indent(line)
                .unwrap_or_default()
                .trim_end(),
        ) {
            fence = Some((opener.ch, opener.len));
            paragraph_start = offset + 1;
            continue;
        }

        if let Some((level, label)) = BlockKind::parse_atx_heading_line(line) {
            headings.push(OutlineHeading { line: first_line + offset, level, label });
        } else if let Some(level) = BlockKind::parse_setext_underline(line) {
            // 只在下划线处回看前面的段落，普通长段落无需在每个片尾拷贝。
            let mut caption = lines.get(..byte_start).unwrap_or_default()
                .lines().rev().take(offset.saturating_sub(paragraph_start))
                .take_while(|text| crate::editor::document::line_is_setext_heading_content(text))
                .map(|text| text.trim().to_owned()).collect::<Vec<_>>();
            if caption.len() == offset && let Some(buffer) = source_buffer {
                for previous in (body_start..first_line).rev() {
                    lookbehind += 1;
                    let text = buffer.slice(buffer.line_range(previous));
                    if BlockKind::parse_setext_underline(&text).is_some()
                        || !crate::editor::document::line_is_setext_heading_content(&text)
                    {
                        break;
                    }
                    caption.push(text.trim().to_owned());
                }
            }
            if !caption.is_empty() {
                caption.reverse();
                headings.push(OutlineHeading {
                    line: first_line + offset - caption.len(),
                    level,
                    label: caption.join(" "),
                });
            }
        } else if !line.trim().is_empty() {
            continue;
        }
        paragraph_start = offset + 1;
    }
    OutlineSegment {
        fence_in,
        metadata_lines,
        lookbehind,
        first_line,
        byte_len: lines.len(),
        lines: lines.lines().count(),
        headings,
        fence_out: fence,
    }
}

/// 一段（通常是一根块）行的大纲摘要。
pub(crate) fn outline_segment(
    first_line: usize,
    source: &str,
    fence_in: OutlineFence,
) -> OutlineSegment {
    let body_start = if first_line == 0 {
        crate::components::markdown::frontmatter::front_matter_closing_line(source.lines())
            .map_or(0, |end| end + 1)
    } else {
        0
    };
    outline_headings(first_line, source, fence_in, body_start, None)
}

/// 把按文档顺序排好的标题拼成嵌套树。嵌套只由层级序列决定，所以逐段拼出来
/// 与整篇扫出来的树一致。
pub(crate) fn nest_outline_headings(headings: &[OutlineHeading]) -> Vec<WorkspaceTreeNode> {
    let mut roots: Vec<WorkspaceTreeNode> = Vec::new();
    let mut stack: Vec<(u8, Vec<usize>)> = Vec::new();
    for heading in headings {
        let level = heading.level;
        while stack
            .last()
            .is_some_and(|(parent_level, _)| *parent_level >= level)
        {
            stack.pop();
        }

        let node = WorkspaceTreeNode {
            id: format!("outline:{}", heading.line),
            label: heading.label.clone(),
            kind: WorkspaceTreeKind::Heading {
                line: heading.line,
                level,
            },
            children: Vec::new(),
            children_loaded: true,
            children_load_failed: false,
        };

        let siblings = if let Some((_, parent_path)) = stack.last() {
            children_at_path_mut(&mut roots, parent_path)
        } else {
            &mut roots
        };
        siblings.push(node);

        let mut node_path = stack
            .last()
            .map(|(_, path)| path.clone())
            .unwrap_or_default();
        node_path.push(siblings.len() - 1);
        stack.push((level, node_path));
    }

    roots
}

pub(crate) fn build_outline_tree(markdown: &str) -> Vec<WorkspaceTreeNode> {
    nest_outline_headings(&outline_segment(0, markdown, None).headings)
}

pub(crate) fn children_at_path_mut<'a>(
    nodes: &'a mut Vec<WorkspaceTreeNode>,
    path: &[usize],
) -> &'a mut Vec<WorkspaceTreeNode> {
    let mut current = nodes;
    for &index in path {
        current = &mut current[index].children;
    }
    current
}

