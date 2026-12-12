//! Lightweight workspace panel state, file-tree scanning, and outline parsing.

use crate::config::DiskVersion;
pub(super) use std::collections::{HashMap, HashSet};
pub(super) use std::fs;
pub(super) use std::ops::Range;
pub(super) use std::path::{Path, PathBuf};
pub(super) use std::time::Duration;

pub(super) use anyhow::{Context as _, Result};
pub(super) use gpui::*;

pub(super) use super::{
    BlockKind, CursorLocation, DocumentView, Editor, UndoSelectionSnapshot, CURSOR_HISTORY_LIMIT,
};
pub(super) use crate::editor::modal::ModalSpec;
pub(super) use crate::components::{CursorHistoryBack, CursorHistoryForward, TocEntry};
pub(super) use crate::config::TreeSortPreference;
pub(super) use crate::i18n::{I18nManager, I18nStrings};
pub(super) use crate::theme::{Theme, ThemeManager};

pub(crate) mod split;

/// 未命名文档使用稳定的标签身份，不能把它当作可读写的磁盘路径。
pub(crate) fn untitled_document_id(path: &Path) -> Option<uuid::Uuid> {
    let (identity, _) = path.to_str()?.strip_prefix("untitled:")?.split_once('/')?;
    uuid::Uuid::parse_str(identity).ok()
}

pub(crate) fn untitled_document_path(id: uuid::Uuid, number: usize) -> PathBuf {
    PathBuf::from(format!("untitled:{id}/Untitled-{number}"))
}

pub(super) const WORKSPACE_ACTIVITY_WIDTH: Rems = rems(3.0);
const WORKSPACE_PANEL_MIN_WIDTH: f32 = 180.0;
const MARKDOWN_ICON: &str = "icon/workspace/markdown.svg";
const CODE_ICON: &str = "icon/workspace/code.svg";
const TAB_CLOSE_ICON: &str = "icon/workspace/tab-close.svg";
const GENERIC_FILE_ICON: &str = "icon/workspace/generic-file.svg";
const IMAGE_ICON: &str = "icon/workspace/image.svg";
pub(crate) const WORKSPACE_NODE_HEIGHT: f32 = 24.0;
/// 文件树里一行文字的字号（按界面字号缩放）。原来用的是 Kit 的 `text_sm`（0.875rem），
/// 跟着 Kit 主题的基准字号走，比侧栏其它地方大一号，满屏目录看着像正文。
pub(crate) const WORKSPACE_NODE_TEXT_SIZE: f32 = 13.0;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum WorkspaceTab {
    #[default]
    Files,
    Search,
    Outline,
}

impl WorkspaceTab {
    /// 会话里记的键（`session.json` 的 `sidebar_tab`）。这是稳定契约：改名字等于
    /// 让老会话退回默认面板，所以不要跟着界面文案改。
    pub(crate) fn session_key(self) -> &'static str {
        match self {
            Self::Files => "files",
            Self::Search => "search",
            Self::Outline => "outline",
        }
    }

    /// 认不出来的键（老版本写的、手改过的）一律当作没记：回到默认面板。
    pub(crate) fn from_session_key(key: &str) -> Option<Self> {
        match key {
            "files" => Some(Self::Files),
            "search" => Some(Self::Search),
            "outline" => Some(Self::Outline),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum WorkspaceTreeKind {
    Directory(PathBuf),
    MarkdownFile(PathBuf),
    CodeFile(PathBuf),
    /// 非 Markdown、非代码文件：图片可预览，其余显示无法预览提示。
    OtherFile(PathBuf),
    Heading { line: usize, level: u8 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WorkspaceTreeNode {
    id: String,
    /// 面板渲染与大纲测试都要读它，故对 editor 树可见。
    pub(super) label: String,
    kind: WorkspaceTreeKind,
    /// 归因探针（`perf_budgets.rs`）拿它数侧栏总节点数，故对 editor 树可见。
    pub(super) children: Vec<WorkspaceTreeNode>,
    /// 子目录是否已经扫过：文件恒为 `true`，扫到的目录先置 `false`，展开时才扫它
    /// 下一层（懒加载，见 `scan_workspace_dir_level`）。空目录与未扫目录靠它区分。
    pub(crate) children_loaded: bool,
    /// 这一层扫过一次但失败了（权限、目录被删、网络盘掉线）。面板的补齐每帧都跑，
    /// 失败不留痕就等于每帧重试一次 `read_dir`（还跟着一次 `notify`，帧帧不停）。
    /// 记在节点上而不是一张全局表：树重扫会长出新节点，标记自然清掉，那时再试。
    pub(crate) children_load_failed: bool,
}

pub(super) struct WorkspaceTooltip {
    pub(super) label: String,
}

impl Render for WorkspaceTooltip {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut theme = cx.global::<ThemeManager>().current().clone();
        crate::config::EditorSettings::apply_ui_typography(cx, &mut theme);
        div()
            .debug_selector(|| "workspace-tooltip".to_string())
            .px(px(8.0))
            .py(px(5.0))
            .rounded(px(6.0))
            .bg(theme.colors.dialog_surface)
            .border_1()
            .border_color(theme.colors.dialog_border)
            .shadow_md()
            .font(font(crate::config::EditorSettings::fonts(cx).ui_family))
            .text_size(px(theme.typography.ui_text_size(12.0)))
            .text_color(theme.colors.dialog_title)
            .child(self.label.clone())
    }
}

/// 改名只更新路径。已打开的文本即使改成图片或 PDF 后缀，仍要保留正文与保存能力。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DocumentKind {
    Text,
    Image,
    Pdf,
    Unsupported,
}

impl DocumentKind {
    pub(super) fn for_path(path: &Path) -> Self {
        if crate::components::Block::is_supported_local_image_path(path) {
            Self::Image
        } else if crate::editor::pdf_preview::is_pdf_path(path) {
            Self::Pdf
        } else {
            Self::Text
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct WorkspaceDocumentTab {
    path: PathBuf,
    kind: DocumentKind,
    recovery_id: uuid::Uuid,
    file_version: DiskVersion,
    markdown: std::sync::Arc<String>,
    file_shape: Option<super::buffer::FileShape>,
    dirty: bool,
    /// 预览标签（用户需求）：单击树节点打开，切换到其它文件时未修改的
    /// 预览标签被替换、不再占据标签栏；双击打开或产生修改后转为固定展示。
    preview: bool,
    /// 这一篇的阅读现场（视图模式 / 视口偏移 / 光标）。切走时由
    /// `snapshot_current_document` 记下，切回来按它交还（`ImportKind::Restore`）。
    /// `None` = 本次会话还没在这里读过，首次打开按渲染态、文档顶部起步。
    view: Option<DocumentView>,
}

/// 打开文件时的标签模式（用户需求：单击预览、双击固定）。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkspaceOpenMode {
    /// 仅激活已有标签（点标签栏）：不改动其固定/预览状态。
    Activate,
    /// 单击打开：新建预览标签；已修改的预览不会被后续切换替换。
    Preview,
    /// 双击/常规路径打开：新建固定标签；已有的预览标签升级为固定。
    Pinned,
}

struct WorkspacePopupMenu {
    view: Entity<gpui_kit::component::menu::PopupMenu>,
    _dismiss: Subscription,
}

struct WorkspaceContextMenu {
    position: Point<Pixels>,
    has_target: bool,
    target: Option<WorkspaceSelection>,
    can_paste: bool,
    popup: Option<WorkspacePopupMenu>,
}

struct WorkspacePanelLayout {
    state: Entity<gpui_kit::component::resizable::ResizableState>,
    focus: FocusHandle,
    preference: Pixels,
    viewport_width: Pixels,
    container_width: Pixels,
    _subscription: Subscription,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WorkspaceSearchHit {
    path: PathBuf,
    label: String,
    line: Option<usize>,
    /// Byte range of the match inside its line (used to select the match when
    /// jumping and to open the hit's file at the right spot).
    match_range: Option<Range<usize>>,
    /// Absolute byte range in the current document (document-scope hits only).
    source_range: Option<Range<usize>>,
    /// 该文件内第几个含查询词的行（0-based）。磁盘行号会因编辑器对非规范
    /// 输入的规范化而在文档内漂移，但「第 k 个含词行」的对应关系不灭——
    /// 跳转靠它而不是靠行号换算。
    match_ordinal: Option<usize>,
    preview: String,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct WorkspaceSearchHitKey {
    path: PathBuf,
    line: Option<usize>,
    source_range: Option<Range<usize>>,
}

impl WorkspaceSearchHitKey {
    fn new(hit: &WorkspaceSearchHit) -> Self {
        Self {
            path: hit.path.clone(),
            line: hit.line,
            source_range: hit.source_range.clone(),
        }
    }

    fn matches(&self, hit: &WorkspaceSearchHit) -> bool {
        self.path == hit.path && self.line == hit.line && self.source_range == hit.source_range
    }
}

/// 全量高亮同步的输入指纹。这几项一个都没变，就说明这一次只是**活动命中**挪了位
/// （F3/F4 循环、点结果行），其余块上的普通命中高亮一条都不必重算。
/// `root_count` 跟着后台续建走：续建只是补投影块，不动缓冲区版本，
/// 少了这一项就会把「新块还没高亮」当成「高亮过了」。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SearchHighlightKey {
    identity: u64,
    revision: u64,
    query: String,
    options: search_backend::SearchOptions,
    rendered: bool,
    fold_state_version: u64,
    root_count: usize,
    visible: [Range<usize>; 2],
}

#[derive(PartialEq)]
struct WorkspaceTabRevealKey {
    group: EntityId,
    path: PathBuf,
    index: usize,
    window_width: Pixels,
    viewport_width: Pixels,
    rem_size: Pixels,
    font_family: SharedString,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum WorkspaceSearchScope {
    Workspace,
    #[default]
    Document,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorkspaceMenuAction {
    NewFile,
    NewMarkdown,
    NewFolder,
    Duplicate,
    Copy,
    Paste,
    Rename,
    Delete,
    Reveal,
    CopyAbsolutePath,
    CopyRelativePath,
    CopyFileName,
}

#[derive(Clone)]
enum WorkspaceEditKind {
    File,
    Folder,
    Rename { source: PathBuf, is_directory: bool },
}

struct WorkspaceTreeListLayout {
    count: usize,
    height: Pixels,
    name_row: Option<(usize, Pixels)>,
    sizes: std::rc::Rc<Vec<Size<Pixels>>>,
}

/// 文件树一帧的行索引。节点用「从根往下的子节点下标路径」表示：行里不借
/// `&WorkspaceTreeNode`，同一帧的虚拟列表测量与预绘制才能共用这份索引。
#[derive(Default)]
pub(super) struct WorkspaceFileRows {
    rows: Vec<WorkspaceFileRow>,
    path: Vec<u32>,
    pub(super) measured_name_row: Option<usize>,
    pub(super) name_edit_row: Option<usize>,
}

pub(super) struct WorkspaceFileRow {
    kind: WorkspaceFileRowKind,
    depth: usize,
    path_start: u32,
    path_len: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WorkspaceFileRowKind {
    Node,
    NameEdit,
    Loading,
}

struct WorkspaceNameEdit {
    kind: WorkspaceEditKind,
    directory: PathBuf,
    draft: String,
    input: Entity<gpui_kit::component::input::InputState>,
    focus: FocusHandle,
    error: Option<String>,
    pending: bool,
    revealed_row: Option<usize>,
    row_height: Option<Pixels>,
    _input_subscription: Subscription,
    _blur_subscription: Subscription,
}

/// 文件树与标签共用落区；只有标签拖拽才有需要移动的来源视图。
#[derive(Clone)]
pub(super) struct EditorFileDrag {
    pub(super) from_path: PathBuf,
    pub(super) source: Option<WeakEntity<Editor>>,
}

#[derive(Clone)]
pub(super) struct WorkspaceDirectoryDrag {
    path: PathBuf,
}

/// 拖拽预览视图：被拖动标签的文件名。
pub(super) struct DraggedTabPreview {
    pub(super) label: SharedString,
}

impl Render for DraggedTabPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut theme = cx.global::<ThemeManager>().current().clone();
        crate::config::EditorSettings::apply_ui_typography(cx, &mut theme);
        let c = &theme.colors;
        div()
            .px(px(10.0))
            .py(px(4.0))
            .rounded(px(6.0))
            .bg(c.dialog_surface)
            .border_1()
            .border_color(c.dialog_border)
            .shadow_md()
            .font(font(crate::config::EditorSettings::fonts(cx).ui_family))
            .text_size(px(theme.typography.ui_text_size(12.0)))
            .text_color(c.text_default)
            .child(self.label.clone())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::editor) enum TabCloseMode {
    Confirm,
    Save,
    Discard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TabMenuAction {
    Close,
    CloseOthers,
    CloseLeft,
    CloseRight,
    CloseAll,
    Split(split::SplitDirection),
}

struct TabContextMenu {
    position: Point<Pixels>,
    target_path: PathBuf,
    popup: Option<WorkspacePopupMenu>,
}

struct SearchInputState {
    input: Entity<gpui_kit::component::input::InputState>,
    // 控件中的组词草稿不等于外部模型更新，不能据此重置输入或撤销栈。
    model_value: String,
    _subscription: Subscription,
}

/// Which search-panel input a key/IME event targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SearchInputKind {
    Query,
    Replace,
}

/// 由 Editor 输入适配器处理的浮层草稿。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OverlayInputKind {
    /// 公式编辑器弹窗的草稿输入（多行，允许换行）。
    FormulaEditor,
}

pub(crate) struct WorkspaceAutosaveDocument {
    pub(super) recovery_id: uuid::Uuid,
    pub(super) file_version: DiskVersion,
    pub(super) path: PathBuf,
    pub(super) markdown: String,
    pub(super) file_shape: Option<super::buffer::FileShape>,
    /// 缓冲区仍可直接写回的原字节。有编辑的文档在恢复快照落稳后按形状编码。
    pub(super) original_bytes: Option<std::sync::Arc<[u8]>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WorkspaceSelection {
    Directory(PathBuf),
    File(PathBuf),
    WorkspaceRoot(PathBuf),
    Outline(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct OutlineSourceState {
    buffer_id: u64,
    revision: u64,
    bytes: usize,
    lines: usize,
    root_count: usize,
    row_meta_version: u64,
    body_start: usize,
    metadata_checked_through: usize,
}

pub(super) struct WorkspaceState {
    pub(super) is_open: bool,
    pub(super) active_tab: WorkspaceTab,
    /// 侧栏面板的记忆值：搜索不参与记忆（用户要求），所以它是「最后一个不是搜索
    /// 的面板」。落盘见 `persist_session`，恢复见 `set_workspace_root`。
    pub(super) sidebar_memory_tab: WorkspaceTab,
    pub(super) root: Option<PathBuf>,
    file_tree: Option<WorkspaceTreeNode>,
    file_error: Option<String>,
    /// 外部修改冲突（自动保存检测到磁盘内容变了）：独立于 `file_error`，
    /// 只有该文件被重新加载才清除，扫描或普通错误清空不得影响它。
    external_change_conflict: Option<(PathBuf, String)>,
    pub(super) outline_tree: Vec<WorkspaceTreeNode>,
    // 只消费一次正文跟随请求，避免重绘把手动浏览大纲的位置拉回。
    outline_reveal_pending: bool,
    /// 摘要按块实体存，重投影替换过的块要重新扫描。复用时还要核对摘要的入围栏状态，
    /// 因为源码视图的一片可能从围栏中间开始。
    outline_segments: HashMap<EntityId, OutlineSegment>,
    /// 按下划线所在片的起始行排序。局部改动只须检查下一处跨片标题的回看范围。
    outline_setext_dependencies: Vec<Range<usize>>,
    outline_source: Option<OutlineSourceState>,
    /// 整份缓存作废（换文档、整篇重投影）：下一次同步无条件重扫。
    outline_stale: bool,
    /// 待重扫的字节范围。除了缓冲区自己记的「哪些字节被改过」，还要并上「区间接缝
    /// 被重新分过」的范围：拆块/合块时块自己的字节可以一个字没动，但它现在指着的
    /// 是一段不同的字节，只问缓冲区就漏掉了这一类（差分测试抓到过）。
    outline_dirty: Option<Range<usize>>,
    /// 扁平标题清单（roadmap C2）：供正文里的 `[TOC]` 块渲染目录。
    pub(crate) toc_entries: Vec<TocEntry>,
    pub(super) expanded: HashSet<String>,
    tree_refresh_task: Option<Task<()>>,
    pending_changed_paths: HashSet<PathBuf>,
    /// 在途的外部变更复查路径：同一路径一次只挂一个计时器（评审 P175）。
    pending_external_change_rechecks: HashSet<PathBuf>,
    external_document_loads: HashMap<uuid::Uuid, Task<()>>,
    paths_refresh_task: Option<Task<()>>,
    pub(super) selected: Option<WorkspaceSelection>,
    open_documents: Vec<WorkspaceDocumentTab>,
    active_document: Option<PathBuf>,
    tabs_focus: Option<FocusHandle>,
    tabs_revealed: Option<WorkspaceTabRevealKey>,
    pub(super) search_query: String,
    pub(crate) search_scope: WorkspaceSearchScope,
    search_active_index: Option<usize>,
    search_input_state: Option<SearchInputState>,
    replace_query: String,
    replace_visible: bool,
    replace_focus: Option<FocusHandle>,
    replace_input_state: Option<SearchInputState>,
    search_match_case: bool,
    pub(crate) search_whole_word: bool,
    search_use_regex: bool,
    search_fuzzy: bool,
    search_focus: Option<FocusHandle>,
    search_focus_pending: bool,
    search_select_all_pending: bool,
    search_results: Vec<WorkspaceSearchHit>,
    pub(crate) document_active_range: Option<Range<usize>>,
    pub(super) search_navigation_selection: Option<Range<usize>>,
    search_pending: bool,
    /// 模式编译失败时引擎交回的诊断，显示在搜索框下方。
    search_error: Option<String>,
    /// 当前文档的命中表缓存（见 `document_matches.rs`）。查询、开关或缓冲区
    /// 版本任一变了就重算；结果列表、高亮、跳转、全部替换四处都读它。
    document_matches: Option<DocumentMatchTable>,
    /// 文档范围当前停在第几个命中（全表索引，不是侧栏那 200 行的索引）。
    pub(crate) document_active_index: Option<usize>,
    document_match_jump_pending: bool,
    search_generation: u64,
    search_owner: std::sync::Arc<()>,
    /// 顶栏标签条横向滚动（诊断/断言用）。
    pub(crate) tabs_scroll_handle: ScrollHandle,
    /// 文件树后台扫描（roadmap D9）：任务句柄 + 代数，用于丢弃过期结果。
    tree_scan_task: Option<Task<()>>,
    tree_scan_generation: u64,
    /// 当前已持有（或正在等待）扫描结果的根：避免每帧重复发起扫描。
    tree_scan_root: Option<PathBuf>,
    /// 展开时按需扫层的在途任务，按键是目录节点 id：任务存这里才不会一丢就取消，
    /// 同一个目录也不会重复发起（渲染帧、点击都可能请求）。
    dir_scan_tasks: HashMap<String, Task<()>>,
    /// 工作区里可打开文件的名单：搜索 / 全部替换 / 快速切换 / 双链首次使用时
    /// 在后台走盘填好（`spawn_workspace_files_walk`），不再从侧栏那棵树
    /// 收集——树只加载展开过的层，拿它当名单会让范围随展开状态漂移。
    files_on_disk: Vec<PathBuf>,
    pub(super) quick_open_search: Option<super::quick_open::QuickOpenSearch>,
    /// 名单已经填好的根；`None` 表示尚未请求或仍在走盘。
    files_on_disk_root: Option<PathBuf>,
    /// 正在走盘的根：同一个根不重复发起。
    files_on_disk_walk_root: Option<PathBuf>,
    files_on_disk_task: Option<Task<()>>,
    #[cfg(test)]
    files_walk_count: usize,
    #[cfg(test)]
    paths_sort_count: usize,
    /// 文件树整树摊平的次数。渲染闸门用它确认一帧只走一遍：Kit 的虚拟列表
    /// 每帧会为测量和预绘制各调一次渲染闭包，闭包里再摊平就会成倍放大。
    #[cfg(test)]
    pub(super) tree_row_walks: std::cell::Cell<u64>,
    pending_wikilink_open: Option<(String, AnyWindowHandle)>,
    context_menu: Option<WorkspaceContextMenu>,
    name_edit: Option<WorkspaceNameEdit>,
    navigation_focus: Option<FocusHandle>,
    tree_focus: Option<FocusHandle>,
    tab_context_menu: Option<TabContextMenu>,
    panel_width: Option<f32>,
    panel_layout: Option<WorkspacePanelLayout>,
    /// 侧栏文件树滚动位置：让「点文件后重扫不跳回顶部」可断言。
    pub(crate) tree_scroll_handle: ScrollHandle,
    tree_virtual_scroll: Option<gpui_kit::component::VirtualListScrollHandle>,
    tree_list_layout: Option<WorkspaceTreeListLayout>,
    file_rows: WorkspaceFileRows,
}

impl Default for WorkspaceState {
    fn default() -> Self {
        Self {
            // 应用启动默认展开侧边栏（用户需求）：收起后可用状态栏按钮/快捷键唤出。
            // 有记忆时 `set_workspace_root` 会按记忆/设置改写这两个字段。
            is_open: true,
            active_tab: WorkspaceTab::Files,
            sidebar_memory_tab: WorkspaceTab::Files,
            root: None,
            file_tree: None,
            file_error: None,
            external_change_conflict: None,
            outline_tree: Vec::new(),
            outline_reveal_pending: false,
            outline_segments: HashMap::new(),
            outline_setext_dependencies: Vec::new(),
            outline_source: None,
            outline_stale: true,
            outline_dirty: None,
            toc_entries: Vec::new(),
            expanded: HashSet::new(),
            tree_refresh_task: None,
            pending_changed_paths: HashSet::new(),
            pending_external_change_rechecks: HashSet::new(),
            external_document_loads: HashMap::new(),
            paths_refresh_task: None,
            selected: None,
            open_documents: Vec::new(),
            active_document: None,
            tabs_focus: None,
            tabs_revealed: None,
            search_query: String::new(),
            search_scope: WorkspaceSearchScope::default(),
            search_active_index: None,
            search_input_state: None,
            replace_query: String::new(),
            replace_visible: false,
            replace_focus: None,
            replace_input_state: None,
            search_match_case: false,
            search_whole_word: false,
            search_use_regex: false,
            search_fuzzy: false,
            search_focus: None,
            search_focus_pending: false,
            search_select_all_pending: false,
            search_results: Vec::new(),
            document_active_range: None,
            search_navigation_selection: None,
            search_pending: false,
            search_error: None,
            document_matches: None,
            document_active_index: None,
            document_match_jump_pending: false,
            search_generation: 0,
            search_owner: std::sync::Arc::new(()),
            tabs_scroll_handle: ScrollHandle::new(),
            tree_scan_task: None,
            tree_scan_generation: 0,
            tree_scan_root: None,
            dir_scan_tasks: HashMap::new(),
            files_on_disk: Vec::new(),
            quick_open_search: None,
            files_on_disk_root: None,
            files_on_disk_walk_root: None,
            files_on_disk_task: None,
            #[cfg(test)]
            files_walk_count: 0,
            #[cfg(test)]
            paths_sort_count: 0,
            #[cfg(test)]
            tree_row_walks: std::cell::Cell::new(0),
            pending_wikilink_open: None,
            context_menu: None,
            name_edit: None,
            navigation_focus: None,
            tree_focus: None,
            tab_context_menu: None,
            panel_width: None,
            panel_layout: None,
            tree_scroll_handle: ScrollHandle::new(),
            tree_virtual_scroll: None,
            tree_list_layout: None,
            file_rows: WorkspaceFileRows::default(),
        }
    }
}

/// 后台任务里往某个编辑器窗口弹应用内模态（取代系统原生弹窗）。
///
/// 提示不许静默消失：窗口已关或拿不到编辑器窗口时，这条错误就没处可去了，
/// 至少写进 stderr；不然「保存失败」这类消息会连一句话都不留。
fn show_async_message_modal(
    window_handle: AnyWindowHandle,
    cx: &mut AsyncApp,
    build: impl FnOnce(&crate::i18n::I18nStrings) -> (String, String),
) {
    let Some(handle) = cx.update(|cx| crate::ui::window_content::<Editor>(window_handle, cx)) else {
        let detail = cx
            .update(|cx| {
                let strings = cx.global::<crate::i18n::I18nManager>().strings().clone();
                let (title, detail) = build(&strings);
                format!("{title}: {detail}")
            });
        eprintln!("无法显示提示（窗口不是编辑器窗口）：{detail}");
        return;
    };
    let result = handle.update(cx, move |editor, _window, cx| {
        let strings = cx.global::<crate::i18n::I18nManager>().strings().clone();
        let (title, detail) = build(&strings);
        editor.show_message_modal(title, detail, cx);
    });
    if let Err(error) = result {
        eprintln!("无法显示提示：{error}（窗口可能已关闭）");
    }
}

/// 「<名> copy[ 序号]」式唯一副本路径（roadmap D6，与右键「创建副本」共用）。
/// 标签路径是否落在工作区根目录内（两边都尽力规范化，失败则按原样比较）。
fn path_is_within_root(root: &Path, path: &Path) -> bool {
    let normalize = |value: &Path| -> PathBuf { crate::file_url::canonical_path(value) };
    normalize(path).starts_with(normalize(root))
}

pub(crate) fn unique_workspace_copy_path(dir: &Path, source: &Path) -> PathBuf {
    let stem = source
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let extension = source
        .extension()
        .map(|extension| format!(".{}", extension.to_string_lossy()))
        .unwrap_or_default();
    let mut candidate = dir.join(format!("{stem} copy{extension}"));
    let mut counter = 2u32;
    while candidate.exists() {
        candidate = dir.join(format!("{stem} copy {counter}{extension}"));
        counter += 1;
    }
    candidate
}

fn unique_workspace_file_name(dir: &Path, preferred_name: &str) -> PathBuf {
    let preferred = Path::new(preferred_name);
    let stem = preferred
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("image");
    let extension = preferred
        .extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| format!(".{extension}"))
        .unwrap_or_default();
    let mut candidate = dir.join(preferred_name);
    let mut counter = 2u32;
    while candidate.exists() {
        candidate = dir.join(format!("{stem} {counter}{extension}"));
        counter += 1;
    }
    candidate
}

/// 剪贴板图片字节的 8 位十六进制摘要（与编辑器粘贴命名一致，roadmap D6/B10）。
pub(crate) fn pasted_image_bytes_hash(bytes: &[u8]) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    format!("{:08x}", hasher.finish() as u32)
}

pub(crate) fn clipboard_image_extension(format: gpui::ImageFormat) -> &'static str {
    match format {
        gpui::ImageFormat::Png => "png",
        gpui::ImageFormat::Jpeg => "jpg",
        gpui::ImageFormat::Webp => "webp",
        gpui::ImageFormat::Gif => "gif",
        gpui::ImageFormat::Svg => "svg",
        gpui::ImageFormat::Bmp => "bmp",
        gpui::ImageFormat::Tiff => "tiff",
        gpui::ImageFormat::Ico => "ico",
        gpui::ImageFormat::Pnm => "pnm",
    }
}


// 各子模块的自由函数/类型经此聚合，供根与兄弟模块(含 tests)按原路径引用。
pub(super) use file_tree::*;
pub(super) use input_handler::*;
pub(super) use render_panel::*;
pub(super) use search_backend::*;
pub(super) use search_engine::*;
pub(super) use document_matches::*;

impl WorkspaceState {
    /// 所有打开标签的 markdown 源码（只读）：保存后的孤儿图片清扫按它判断
    /// 素材是否仍被引用。
    pub(crate) fn open_document_sources(&self) -> impl Iterator<Item = &str> {
        self.open_documents.iter().map(|tab| tab.markdown.as_str())
    }

    fn retire_search(&mut self) {
        self.search_generation = self.search_generation.wrapping_add(1);
        self.search_owner = std::sync::Arc::new(());
    }

    /// 搜索调度代数（每次 schedule_workspace_search +1）。测试用它钉住
    /// 「条件没变的导航不再重新调度」。
    #[cfg(test)]
    pub(crate) fn search_generation(&self) -> u64 {
        self.search_generation
    }

    /// 当前命中表是否已经对应该缓冲区、查询与选项（导航可直接复用）。
    pub(crate) fn document_match_table_matches(
        &self,
        identity: u64,
        query: &str,
        options: crate::editor::workspace::SearchOptions,
    ) -> bool {
        self.document_matches.as_ref().is_some_and(|table| {
            table.identity == identity && table.query == query && table.options == options
        })
    }
}

actions!(workspace_menu, [RenameWorkspaceEntry]);

mod context_menus;
mod tree_edit;
mod document_matches;
mod documents;
mod file_tree;
mod find_replace;
mod input_handler;
mod overlay_input;
mod prompts;
mod render_panel;
mod render_search;
mod render_tabs;
mod render_tree;
mod search_backend;
mod search_engine;
mod session_watcher;
mod sidebar;
mod tabs;
mod tree_ops;
mod tree_sync;

#[cfg(test)]
mod search_bench;

#[cfg(test)]
mod tests;
