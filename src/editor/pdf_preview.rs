//! PDF 页面的只读宿主，批注与原始文件分开保存。

mod render;
#[cfg(test)]
mod tests;

use super::Editor;
use anyhow::Context as _;
use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, EntityId, EventEmitter, FocusHandle,
    Focusable as _, Global, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    Point, RenderImage, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _,
    WeakEntity, Window, div, point, px,
};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_pdf::{
    Document, LoadError, NormPoint, NormRect, OutlineItem, PAGE_WIDTH, PageText, PdfLink,
    extract_page_text, keep_window, outline, page_dims, page_links, parse, render_page,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    io::{ErrorKind, Read as _},
    path::{Path, PathBuf},
    sync::Arc,
};

const MAX_ANNOTATION_BYTES: usize = 2 * 1024 * 1024;
const PAGE_GAP: f32 = 10.0;
const PAGE_PAD_Y: f32 = 16.0;
const SCROLLBAR_W: f32 = 12.0;
const MIN_THUMB_H: f32 = 32.0;
const MIN_ZOOM: f32 = 0.5;
const MAX_ZOOM: f32 = 3.0;
const ZOOM_STEP: f32 = 1.25;
const MAX_RENDER_SCALE: f32 = 4.0;
const MIN_DRAG: f32 = 0.005;
const ANNOTATION_RAIL_RESERVE: f32 = 220.0;
const ANNOTATION_RAIL_MIN_VIEWPORT_W: f32 = 900.0;
const DEGENERATE_LINE_HEIGHT_PT: f32 = 3.5;
const DEFAULT_TYPE3_LINE_HEIGHT_PT: f32 = 13.0;
const TYPE3_ASCENT_RATIO: f32 = 0.82;

fn raster_quality(scale_factor: f32) -> f32 {
    // 高分屏的像素开销随缩放平方增长，预读相邻页也会乘上这份开销。
    1.5 / scale_factor.max(1.5)
}

pub(crate) fn is_pdf_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
}

/// 修正 Type3 字体（如 Chromium 导出的系统可变字体）在 `gpui-pdf` 中退化为 1pt 基线细条的选区框。
fn normalize_visual_rects(mut rects: Vec<NormRect>, page_pt_h: f32) -> Vec<NormRect> {
    if rects.is_empty() || page_pt_h <= 0.0 {
        return rects;
    }
    let mut min_line_step_pt: Option<f32> = None;
    for pair in rects.windows(2) {
        let b0 = (pair[0].y + pair[0].h) * page_pt_h;
        let b1 = (pair[1].y + pair[1].h) * page_pt_h;
        let step = (b1 - b0).abs();
        if (8.0..=42.0).contains(&step) {
            min_line_step_pt = Some(min_line_step_pt.map_or(step, |current| current.min(step)));
        }
    }
    let estimated_pt = min_line_step_pt
        .map(|step| (step * 0.78).clamp(10.0, 26.0))
        .unwrap_or(DEFAULT_TYPE3_LINE_HEIGHT_PT);

    for rect in &mut rects {
        if rect.h * page_pt_h < DEGENERATE_LINE_HEIGHT_PT {
            let baseline = rect.y + rect.h;
            let height = (estimated_pt / page_pt_h).min(1.0);
            rect.y = (baseline - height * TYPE3_ASCENT_RATIO).clamp(0.0, (1.0 - height).max(0.0));
            rect.h = height;
        }
    }
    rects
}

fn display_height((w, h): (f32, f32), page_width: f32) -> f32 {
    if w > 0.0 {
        page_width * (h / w)
    } else {
        page_width
    }
}

fn current_page(dims: &[(f32, f32)], page_width: f32, scroll_y: f32) -> usize {
    let top = scroll_y.max(0.0);
    let mut y = PAGE_PAD_Y;
    for (index, dim) in dims.iter().enumerate() {
        let page_bottom = y + display_height(*dim, page_width);
        if page_bottom > top {
            return index;
        }
        y = page_bottom + PAGE_GAP;
    }
    dims.len().saturating_sub(1)
}

fn page_top_y(dims: &[(f32, f32)], page_width: f32, index: usize) -> f32 {
    let mut y = PAGE_PAD_Y;
    for dim in dims.iter().take(index) {
        y += display_height(*dim, page_width) + PAGE_GAP;
    }
    y
}

fn render_scale(page_width: f32, scale_factor: f32, quality: f32, page_pt_width: f32) -> f32 {
    if page_pt_width > 0.0 {
        (page_width * scale_factor * quality / page_pt_width).clamp(0.5, MAX_RENDER_SCALE)
    } else {
        1.5
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Annotation {
    id: u64,
    page: usize,
    target: AnnotationTarget,
    #[serde(default)]
    note: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum AnnotationTarget {
    Text {
        quote: String,
        occurrence: usize,
    },
    // 保留旧版 JSON 反序列化兼容，界面不再创建或展示区域高亮。
    Area {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
    },
}

impl Annotation {
    fn text_target(&self) -> Option<(&str, usize)> {
        match &self.target {
            AnnotationTarget::Text { quote, occurrence } => Some((quote.as_str(), *occurrence)),
            AnnotationTarget::Area { .. } => None,
        }
    }
}

fn annotation_file(pdf: &Path, config: &Path) -> PathBuf {
    let canonical = crate::file_url::canonical_path(pdf);
    let key =
        data_encoding::HEXLOWER.encode(&Sha256::digest(canonical.as_os_str().as_encoded_bytes()));
    config.join("pdf-highlights").join(format!("{key}.json"))
}

#[cfg(test)]
fn annotation_path(pdf: &Path) -> anyhow::Result<PathBuf> {
    Ok(annotation_file(
        pdf,
        crate::config::VeloraConfigDirs::from_system()?.config_dir(),
    ))
}

fn read_annotations(path: &Path) -> anyhow::Result<Vec<Annotation>> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut bytes = Vec::new();
    file.take(MAX_ANNOTATION_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    anyhow::ensure!(bytes.len() <= MAX_ANNOTATION_BYTES, "PDF 批注文件过大");
    serde_json::from_slice(&bytes).context("无法读取 PDF 批注")
}

enum AnnotationChange {
    Add {
        page: usize,
        quote: String,
        occurrence: usize,
        note: String,
    },
    Update {
        id: u64,
        note: String,
    },
    Remove(u64),
}

fn change_annotations(path: &Path, change: AnnotationChange) -> anyhow::Result<Vec<Annotation>> {
    let directory = path.parent().context("PDF 批注路径缺少目录")?;
    fs::create_dir_all(directory)?;
    // 原子替换保护读者；文件锁把跨窗口、跨进程的读改写合在一次事务里。
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("lock"))?;
    lock.lock()?;
    let mut annotations = read_annotations(path)?;
    match change {
        AnnotationChange::Add {
            page,
            quote,
            occurrence,
            note,
        } => {
            let target = AnnotationTarget::Text { quote, occurrence };
            if note.trim().is_empty()
                && annotations
                    .iter()
                    .any(|item| item.page == page && item.target == target)
            {
                return Ok(annotations);
            }
            let id = loop {
                let candidate = uuid::Uuid::new_v4().as_u128() as u64;
                if candidate != 0 && annotations.iter().all(|item| item.id != candidate) {
                    break candidate;
                }
            };
            annotations.push(Annotation {
                id,
                page,
                target,
                note,
            });
        }
        AnnotationChange::Update { id, note } => {
            let Some(item) = annotations.iter_mut().find(|item| item.id == id) else {
                return Ok(annotations);
            };
            item.note = note;
        }
        AnnotationChange::Remove(id) => {
            let Some(index) = annotations.iter().position(|item| item.id == id) else {
                return Ok(annotations);
            };
            annotations.remove(index);
        }
    }
    let contents = serde_json::to_vec(&annotations)?;
    anyhow::ensure!(contents.len() <= MAX_ANNOTATION_BYTES, "PDF 批注文件过大");
    crate::config::write_config_bytes_atomic(path, &contents)?;
    Ok(annotations)
}

#[derive(Default)]
struct AnnotationStores(HashMap<PathBuf, WeakEntity<AnnotationStore>>);

impl Global for AnnotationStores {}

struct AnnotationStore {
    pdf: PathBuf,
    config: PathBuf,
    annotations: Vec<Annotation>,
    pending: VecDeque<(Option<AnnotationChange>, WeakEntity<Editor>)>,
    working: bool,
}

impl AnnotationStore {
    fn open(pdf: &Path, editor: WeakEntity<Editor>, cx: &mut App) -> anyhow::Result<Entity<Self>> {
        let key = crate::file_url::canonical_path(pdf);
        if let Some(store) = cx
            .default_global::<AnnotationStores>()
            .0
            .get(&key)
            .and_then(WeakEntity::upgrade)
        {
            return Ok(store);
        }
        let config = crate::config::VeloraConfigDirs::from_system()?
            .config_dir()
            .to_path_buf();
        let store = cx.new(|cx| {
            let mut state = Self {
                pdf: key.clone(),
                config,
                annotations: Vec::new(),
                pending: VecDeque::new(),
                working: false,
            };
            state.enqueue(None, editor, cx);
            state
        });
        let stores = &mut cx.default_global::<AnnotationStores>().0;
        stores.retain(|_, store| store.upgrade().is_some());
        stores.insert(key, store.downgrade());
        Ok(store)
    }

    fn enqueue(
        &mut self,
        change: Option<AnnotationChange>,
        editor: WeakEntity<Editor>,
        cx: &mut Context<Self>,
    ) {
        self.pending.push_back((change, editor));
        self.start_next(cx);
    }

    fn start_next(&mut self, cx: &mut Context<Self>) {
        if self.working {
            return;
        }
        let Some((change, editor)) = self.pending.pop_front() else {
            return;
        };
        self.working = true;
        let pdf = self.pdf.clone();
        let config = self.config.clone();
        let owner = cx.entity();
        cx.spawn(async move |_, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let path = annotation_file(&pdf, &config);
                    match change {
                        Some(change) => change_annotations(&path, change),
                        None => read_annotations(&path),
                    }
                })
                .await;

            owner.update(cx, |store, cx| {
                store.working = false;
                match result {
                    Ok(annotations) => {
                        store.annotations = annotations;
                        cx.notify();
                    }
                    Err(error) => report_annotations_error(&editor, error, cx),
                }
                store.start_next(cx);
            });
        })
        .detach();
    }

    fn text_annotations(&self) -> Vec<Annotation> {
        self.annotations
            .iter()
            .filter(|item| item.text_target().is_some())
            .cloned()
            .collect()
    }

    fn find(&self, id: u64) -> Option<Annotation> {
        self.annotations.iter().find(|item| item.id == id).cloned()
    }
}

fn report_annotations_error(editor: &WeakEntity<Editor>, error: anyhow::Error, cx: &mut App) {
    eprintln!("PDF 批注处理失败：{error:#}");
    if let Err(close_error) = editor.update(cx, |editor, cx| {
        let title = cx
            .global::<crate::i18n::I18nManager>()
            .strings()
            .pdf_annotation_unavailable
            .clone();
        editor.show_message_modal(title, format!("{error:#}"), cx);
    }) {
        eprintln!("显示 PDF 批注错误时编辑器已关闭：{close_error}");
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FitMode {
    Width,
    Page,
}

#[derive(Default, Clone)]
struct PageSlot {
    image: Option<Arc<RenderImage>>,
    image_gen: u64,
    loading: bool,
}

enum TextSlot {
    Loading,
    Ready(PageText),
    Failed,
}

struct SearchMatch {
    page: usize,
    occurrence: usize,
    rects: Vec<NormRect>,
}

#[derive(Clone, Debug)]
pub(super) struct PdfTextSelection {
    pub(super) page: usize,
    pub(super) quote: String,
    pub(super) occurrence: usize,
    pub(super) selected_text: String,
    pub(super) rects: Vec<NormRect>,
}

struct ScrollbarMetrics {
    track_top: f32,
    track_h: f32,
    thumb_h: f32,
    thumb_top: f32,
    max_scroll: f32,
    thumb_max_travel: f32,
}

struct PreparedPdf {
    doc: Arc<Document>,
    dims: Vec<(f32, f32)>,
    outline: Vec<OutlineItem>,
    links: Vec<Vec<PdfLink>>,
}

fn prepare_pdf(bytes: Arc<Vec<u8>>) -> Result<PreparedPdf, LoadError> {
    let doc = parse(bytes)?;
    let dims = page_dims(&doc);
    let toc = outline(&doc);
    let links = page_links(&doc);
    Ok(PreparedPdf {
        doc,
        dims,
        outline: toc,
        links,
    })
}

pub(super) enum PdfPreviewEvent {
    OverlayChanged,
}

impl EventEmitter<PdfPreviewEvent> for PdfPreview {}

pub(super) struct PdfPreview {
    path: PathBuf,
    editor: WeakEntity<Editor>,
    store: Option<Entity<AnnotationStore>>,
    pdf: Option<Arc<Document>>,
    locked: bool,
    load_error: Option<SharedString>,
    dims: Vec<(f32, f32)>,
    pages: Vec<PageSlot>,
    scroll: ScrollHandle,
    scrollbar_drag: Option<f32>,
    fit: Option<FitMode>,
    fit_viewport: (f32, f32),
    fit_rail_reserved: bool,
    zoom: f32,
    last_quality: f32,
    generation: u64,
    pending_drops: Vec<Arc<RenderImage>>,
    page_input: Option<String>,
    focus: FocusHandle,
    outline: Vec<OutlineItem>,
    toc_open: bool,
    links: Vec<Vec<PdfLink>>,
    page_text: HashMap<usize, TextSlot>,
    sel_drag: Option<(usize, NormPoint, NormPoint)>,
    text_selection: Option<PdfTextSelection>,
    search_open: bool,
    search_input: Entity<InputState>,
    _search_subscription: gpui::Subscription,
    search_query: String,
    matches: Vec<SearchMatch>,
    current_match: Option<usize>,
}

impl PdfPreview {
    fn new(
        path: PathBuf,
        editor: WeakEntity<Editor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let load_path = path.clone();
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    let bytes = Arc::new(fs::read(&load_path).map_err(|e| e.to_string())?);
                    Ok::<_, String>(prepare_pdf(bytes))
                })
                .await;
            let _ = this.update(cx, |this, cx| match loaded {
                Ok(Ok(prepared)) => this.install_document(prepared, cx),
                Ok(Err(LoadError::Locked)) => {
                    this.locked = true;
                    cx.notify();
                }
                Ok(Err(LoadError::Other(message))) => {
                    this.load_error = Some(message.into());
                    cx.notify();
                }
                Err(message) => {
                    this.load_error = Some(message.into());
                    cx.notify();
                }
            });
        })
        .detach();

        let store = match AnnotationStore::open(&path, editor.clone(), cx) {
            Ok(store) => {
                cx.observe(&store, |_, _, cx| {
                    cx.emit(PdfPreviewEvent::OverlayChanged);
                    cx.notify();
                })
                .detach();
                Some(store)
            }
            Err(error) => {
                let editor = editor.clone();
                cx.defer(move |cx| report_annotations_error(&editor, error, cx));
                None
            }
        };

        let handle = window.window_handle();
        cx.on_release(move |preview, cx| {
            let mut images = std::mem::take(&mut preview.pending_drops);
            for slot in std::mem::take(&mut preview.pages) {
                if let Some(image) = slot.image {
                    images.push(image);
                }
            }
            if images.is_empty() {
                return;
            }
            // 分屏移除也会销毁宿主。不在旧窗口的更新栈里重入，等它退出后释放图集。
            cx.defer(move |cx| {
                if cx.windows().contains(&handle)
                    && let Err(error) = handle.update(cx, |_, window, cx| {
                        for image in images {
                            cx.drop_image(image, Some(window));
                        }
                    })
                {
                    eprintln!("PDF 视图销毁时原窗口不可用：{error}");
                }
            });
        })
        .detach();

        let search_input = cx.new(|cx| InputState::new(window, cx));
        let search_subscription = cx.subscribe(&search_input, |this, input, event, cx| {
            if this.search_open && matches!(event, InputEvent::Change) {
                let query = input.read(cx).value().to_string();
                if query != this.search_query {
                    this.search_query = query;
                    this.on_search_query_changed(cx);
                }
            }
        });
        Self {
            path,
            editor,
            store,
            pdf: None,
            locked: false,
            load_error: None,
            dims: Vec::new(),
            pages: Vec::new(),
            scroll: ScrollHandle::new(),
            scrollbar_drag: None,
            fit: Some(FitMode::Width),
            fit_viewport: (0.0, 0.0),
            fit_rail_reserved: false,
            zoom: 1.0,
            last_quality: raster_quality(window.scale_factor()),
            generation: 0,
            pending_drops: Vec::new(),
            page_input: None,
            focus: cx.focus_handle(),
            outline: Vec::new(),
            toc_open: false,
            links: Vec::new(),
            page_text: HashMap::new(),
            sel_drag: None,
            text_selection: None,
            search_open: false,
            search_input,
            _search_subscription: search_subscription,
            search_query: String::new(),
            matches: Vec::new(),
            current_match: None,
        }
    }

    fn install_document(&mut self, prepared: PreparedPdf, cx: &mut Context<Self>) {
        let count = prepared.dims.len();
        self.pdf = Some(prepared.doc);
        self.dims = prepared.dims;
        self.outline = prepared.outline;
        self.links = prepared.links;
        for slot in std::mem::replace(&mut self.pages, vec![PageSlot::default(); count]) {
            if let Some(image) = slot.image {
                self.pending_drops.push(image);
            }
        }
        self.page_text.clear();
        self.locked = false;
        self.load_error = None;
        self.apply_fit(cx);
        if self.search_open {
            self.on_search_query_changed(cx);
        }
        cx.notify();
    }

    pub(super) fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    fn page_width(&self) -> f32 {
        PAGE_WIDTH * self.zoom
    }

    fn has_outline(&self) -> bool {
        !self.outline.is_empty()
    }

    fn annotations(&self, cx: &App) -> Vec<Annotation> {
        self.store
            .as_ref()
            .map(|store| store.read(cx).text_annotations())
            .unwrap_or_default()
    }

    fn should_reserve_annotation_rail(&self, viewport_w: f32, cx: &App) -> bool {
        self.fit == Some(FitMode::Width)
            && viewport_w >= ANNOTATION_RAIL_MIN_VIEWPORT_W
            && self
                .annotations(cx)
                .iter()
                .any(|item| !item.note.trim().is_empty())
    }

    fn current_page_index(&self) -> usize {
        let scroll_y = f32::from(-self.scroll.offset().y);
        current_page(&self.dims, self.page_width(), scroll_y)
    }

    fn set_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        self.fit = None;
        self.apply_zoom(zoom, cx);
    }

    fn apply_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        let clamped = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        if (clamped - self.zoom).abs() < 0.001 {
            return;
        }
        let anchor = self.current_page_index();
        self.zoom = clamped;
        self.generation = self.generation.wrapping_add(1);
        self.go_to_page(anchor, cx);
        if self.text_selection.is_some() {
            cx.emit(PdfPreviewEvent::OverlayChanged);
        }
        cx.notify();
    }

    fn fit_width(&mut self, cx: &mut Context<Self>) {
        self.toggle_fit(FitMode::Width, cx);
    }

    fn fit_page(&mut self, cx: &mut Context<Self>) {
        self.toggle_fit(FitMode::Page, cx);
    }

    fn toggle_fit(&mut self, mode: FitMode, cx: &mut Context<Self>) {
        self.fit = if self.fit == Some(mode) {
            None
        } else {
            Some(mode)
        };
        self.apply_fit(cx);
        cx.notify();
    }

    fn apply_fit(&mut self, cx: &mut Context<Self>) {
        let Some(mode) = self.fit else {
            return;
        };
        let viewport = self.scroll.bounds().size;
        let (vw, vh) = (f32::from(viewport.width), f32::from(viewport.height));
        if vw <= 1.0 || vh <= 1.0 {
            return;
        }
        let reserve_rail = self.should_reserve_annotation_rail(vw, cx);
        self.fit_viewport = (vw, vh);
        self.fit_rail_reserved = reserve_rail;
        let rail_space = if reserve_rail {
            ANNOTATION_RAIL_RESERVE
        } else {
            0.0
        };
        let avail_w = (vw - SCROLLBAR_W - 8.0 - rail_space).max(50.0);
        let zoom = match mode {
            FitMode::Width => avail_w / PAGE_WIDTH,
            FitMode::Page => {
                let (pw, ph) = self
                    .dims
                    .get(self.current_page_index())
                    .copied()
                    .filter(|(w, h)| *w > 0.0 && *h > 0.0)
                    .unwrap_or((612.0, 792.0));
                let avail_h = (vh - 2.0 * PAGE_PAD_Y).max(50.0);
                (avail_h / (PAGE_WIDTH * (ph / pw))).min(avail_w / PAGE_WIDTH)
            }
        };
        self.apply_zoom(zoom, cx);
    }

    fn zoom_in(&mut self, cx: &mut Context<Self>) {
        self.set_zoom(self.zoom * ZOOM_STEP, cx);
    }

    fn zoom_out(&mut self, cx: &mut Context<Self>) {
        self.set_zoom(self.zoom / ZOOM_STEP, cx);
    }

    fn reset_zoom(&mut self, cx: &mut Context<Self>) {
        self.set_zoom(1.0, cx);
    }

    fn go_to_page(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.dims.is_empty() {
            return;
        }
        let target = index.min(self.dims.len() - 1);
        let y = if target == 0 {
            0.0
        } else {
            page_top_y(&self.dims, self.page_width(), target)
        };
        self.scroll.set_offset(point(px(0.0), px(-y)));
        if self.text_selection.is_some() {
            cx.emit(PdfPreviewEvent::OverlayChanged);
        }
        cx.notify();
    }

    fn next_page(&mut self, cx: &mut Context<Self>) {
        self.go_to_page(self.current_page_index() + 1, cx);
    }

    fn prev_page(&mut self, cx: &mut Context<Self>) {
        self.go_to_page(self.current_page_index().saturating_sub(1), cx);
    }

    fn toggle_toc(&mut self, cx: &mut Context<Self>) {
        self.toc_open = !self.toc_open;
        cx.notify();
    }

    pub(super) fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.page_input = None;
        if !self.search_open {
            self.search_open = true;
            self.on_search_query_changed(cx);
        }
        self.search_input
            .update(cx, |input, cx| input.select_all(window, cx));
        window.focus(&self.search_input.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_open = false;
        self.matches.clear();
        self.current_match = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn on_search_query_changed(&mut self, cx: &mut Context<Self>) {
        self.current_match = None;
        if self.search_query.trim().is_empty() {
            self.matches.clear();
            cx.notify();
            return;
        }
        for page in 0..self.dims.len() {
            self.ensure_page_text(page, cx);
        }
        self.recompute_matches(cx);
    }

    fn text_loading(&self) -> bool {
        (self.pdf.is_none() && !self.locked && self.load_error.is_none())
            || self
                .page_text
                .values()
                .any(|slot| matches!(slot, TextSlot::Loading))
    }

    fn recompute_matches(&mut self, cx: &mut Context<Self>) {
        // 补齐前面的页会改变全局序号，同一行的命中又共享纵坐标。页内阅读顺序始终不变。
        let previous = self
            .current_match
            .and_then(|index| self.matches.get(index))
            .map(|item| (item.page, item.occurrence));
        self.matches.clear();
        let query = self.search_query.trim();
        for (page, &(_, height)) in self.dims.iter().enumerate() {
            let Some(TextSlot::Ready(page_text)) = self.page_text.get(&page) else {
                continue;
            };
            for (occurrence, rects) in page_text.find_matches(query).into_iter().enumerate() {
                if !rects.is_empty() {
                    self.matches.push(SearchMatch {
                        page,
                        occurrence,
                        rects: normalize_visual_rects(rects, height),
                    });
                }
            }
        }
        self.current_match = previous.and_then(|key| {
            self.matches
                .iter()
                .position(|item| (item.page, item.occurrence) == key)
        });
        if self.current_match.is_none()
            && let Some(index) = self.match_from_viewport()
        {
            self.current_match = Some(index);
            self.goto_match(index, cx);
        }
        cx.notify();
    }

    fn match_from_viewport(&self) -> Option<usize> {
        if self.matches.is_empty() {
            return None;
        }
        let page_width = self.page_width();
        let scroll_y = f32::from(-self.scroll.offset().y).max(0.0);
        let index = self.matches.iter().position(|item| {
            let Some(&dim) = self.dims.get(item.page) else {
                return false;
            };
            let ry = item.rects.first().map(|r| r.y).unwrap_or(0.0);
            page_top_y(&self.dims, page_width, item.page) + ry * display_height(dim, page_width)
                >= scroll_y
        });
        Some(index.unwrap_or(0))
    }

    pub(super) fn next_match(&mut self, cx: &mut Context<Self>) {
        if self.matches.is_empty() {
            return;
        }
        let count = self.matches.len();
        let next = self.current_match.map_or(0, |cur| (cur + 1) % count);
        self.current_match = Some(next);
        self.goto_match(next, cx);
    }

    pub(super) fn prev_match(&mut self, cx: &mut Context<Self>) {
        if self.matches.is_empty() {
            return;
        }
        let count = self.matches.len();
        let prev = self
            .current_match
            .map_or(0, |cur| (cur + count - 1) % count);
        self.current_match = Some(prev);
        self.goto_match(prev, cx);
    }

    fn goto_match(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(matched) = self.matches.get(index) else {
            return;
        };
        let Some(&dim) = self.dims.get(matched.page) else {
            return;
        };
        let ry = matched.rects.first().map(|r| r.y).unwrap_or(0.0);
        let rh = matched.rects.first().map(|r| r.h).unwrap_or(0.0);
        let page_width = self.page_width();
        let disp_h = display_height(dim, page_width);
        let top = page_top_y(&self.dims, page_width, matched.page) + ry * disp_h;
        let bottom = top + rh * disp_h;
        let scroll_y = f32::from(-self.scroll.offset().y).max(0.0);
        let viewport_h = f32::from(self.scroll.bounds().size.height).max(1.0);
        if top < scroll_y + 8.0 || bottom > scroll_y + viewport_h - 8.0 {
            let y = (top - 80.0).max(0.0);
            self.scroll.set_offset(point(px(0.0), px(-y)));
        }
        cx.notify();
    }

    fn point_to_page(
        &self,
        pos: Point<Pixels>,
        require_inside_x: bool,
    ) -> Option<(usize, NormPoint)> {
        let probe = f32::from(pos.y) - f32::from(self.scroll.offset().y);
        let pos_x = f32::from(pos.x);
        for index in 0..self.dims.len() {
            let Some(bounds) = self.scroll.bounds_for_item(index) else {
                continue;
            };
            let top = f32::from(bounds.origin.y);
            let height = f32::from(bounds.size.height);
            if height > 0.0 && probe >= top && probe < top + height {
                let left = f32::from(bounds.origin.x);
                let width = f32::from(bounds.size.width).max(1.0);
                if require_inside_x && (pos_x < left || pos_x > left + width) {
                    return None;
                }
                return Some((
                    index,
                    NormPoint {
                        x: ((pos_x - left) / width).clamp(0.0, 1.0),
                        y: ((probe - top) / height).clamp(0.0, 1.0),
                    },
                ));
            }
        }
        None
    }

    fn page_rect_to_screen(&self, page: usize, rect: NormRect) -> Option<Bounds<Pixels>> {
        let cb = self.scroll.bounds_for_item(page)?;
        let width = f32::from(cb.size.width);
        let height = f32::from(cb.size.height);
        if width <= 0.0 || height <= 0.0 {
            return None;
        }
        Some(Bounds::new(
            point(
                cb.origin.x + px(rect.x * width),
                cb.origin.y + self.scroll.offset().y + px(rect.y * height),
            ),
            gpui::size(px(rect.w * width), px(rect.h * height)),
        ))
    }

    pub(super) fn selection_screen_bounds(&self) -> Option<Bounds<Pixels>> {
        if self.sel_drag.is_some() {
            return None;
        }
        let selection = self.text_selection.as_ref()?;
        let viewport = self.scroll.bounds();
        let mut union: Option<Bounds<Pixels>> = None;
        for rect in &selection.rects {
            let Some(screen) = self.page_rect_to_screen(selection.page, *rect) else {
                continue;
            };
            union = Some(match union {
                Some(existing) => existing.union(&screen),
                None => screen,
            });
        }
        let bounds = union?;
        // 选区完全滚出 PDF 正文视口（或滚到顶栏之下）时不浮出选区工具栏。
        if bounds.bottom() <= viewport.top() || bounds.top() >= viewport.bottom() {
            return None;
        }
        Some(bounds)
    }

    fn has_selection(&self) -> bool {
        self.text_selection.is_some()
    }

    fn clear_selection(&mut self, cx: &mut Context<Self>) {
        if self.text_selection.take().is_some() {
            cx.emit(PdfPreviewEvent::OverlayChanged);
            cx.notify();
        }
    }

    fn selected_text(&self) -> Option<String> {
        let selection = self.text_selection.as_ref()?;
        (!selection.selected_text.is_empty()).then(|| selection.selected_text.clone())
    }

    fn copy_selection(&self, cx: &mut App) -> bool {
        let Some(text) = self.selected_text() else {
            return false;
        };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        true
    }

    fn ensure_page_text(&mut self, page: usize, cx: &mut Context<Self>) {
        if self.page_text.contains_key(&page) {
            return;
        }
        let Some(pdf) = self.pdf.clone() else {
            return;
        };
        self.page_text.insert(page, TextSlot::Loading);
        cx.spawn(async move |this, cx| {
            let extracted = cx
                .background_executor()
                .spawn(async move { extract_page_text(&pdf, page) })
                .await;
            let Some(this) = this.upgrade() else {
                return;
            };
            this.update(cx, |this, cx| {
                this.page_text.insert(
                    page,
                    match extracted {
                        Some(page_text) => TextSlot::Ready(page_text),
                        None => TextSlot::Failed,
                    },
                );
                cx.notify();
                if this.search_open && !this.search_query.trim().is_empty() && !this.text_loading()
                {
                    this.recompute_matches(cx);
                }
            });
        })
        .detach();
    }

    fn ensure_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for image in std::mem::take(&mut self.pending_drops) {
            cx.drop_image(image, Some(window));
        }
        if self.dims.is_empty() || self.pdf.is_none() {
            return;
        }
        let quality = raster_quality(window.scale_factor()).clamp(0.25, 3.0);
        if (quality - self.last_quality).abs() > 0.01 {
            self.last_quality = quality;
            self.generation = self.generation.wrapping_add(1);
        }

        let page_width = self.page_width();
        let scale_factor = window.scale_factor();
        let scroll_y = f32::from(-self.scroll.offset().y);
        let viewport_h = f32::from(self.scroll.bounds().size.height);
        let (start, end) = keep_window(&self.dims, page_width, scroll_y, viewport_h);
        let generation = self.generation;

        // 可见页提前抽文本层：先选文字再批注时拖选立即可用，已有批注也会同步定位。
        for page in start..=end {
            self.ensure_page_text(page, cx);
        }

        let mut to_render = Vec::new();
        let mut to_evict = Vec::new();
        for (index, slot) in self.pages.iter_mut().enumerate() {
            let in_window = index >= start && index <= end;
            if in_window {
                if !slot.loading && (slot.image.is_none() || slot.image_gen != generation) {
                    slot.loading = true;
                    to_render.push(index);
                }
            } else if let Some(image) = slot.image.take() {
                slot.image_gen = 0;
                to_evict.push(image);
            }
        }
        for image in to_evict {
            cx.drop_image(image, Some(window));
        }
        if to_render.is_empty() {
            return;
        }

        let center = (start + end) / 2;
        to_render.sort_by_key(|&index| (index as i64 - center as i64).unsigned_abs());

        let Some(pdf) = self.pdf.clone() else {
            return;
        };
        for index in to_render {
            let Some(&(page_pt_w, _)) = self.dims.get(index) else {
                continue;
            };
            let pdf = pdf.clone();
            let scale = render_scale(page_width, scale_factor, quality, page_pt_w);
            cx.spawn(async move |this, cx| {
                let rendered = cx
                    .background_executor()
                    .spawn(async move { render_page(&pdf, index, scale).ok() })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    let in_window = {
                        let pw = this.page_width();
                        let sy = f32::from(-this.scroll.offset().y);
                        let vh = f32::from(this.scroll.bounds().size.height);
                        let (s, e) = keep_window(&this.dims, pw, sy, vh);
                        index >= s && index <= e
                    };
                    let gen_now = this.generation;
                    let mut retired = None;
                    if let Some(slot) = this.pages.get_mut(index) {
                        slot.loading = false;
                        if gen_now == generation
                            && in_window
                            && let Some(image) = rendered
                        {
                            retired = slot.image.replace(image);
                            slot.image_gen = generation;
                        }
                    }
                    if let Some(old) = retired {
                        this.pending_drops.push(old);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn scrollbar_metrics(&self) -> Option<ScrollbarMetrics> {
        if self.dims.is_empty() {
            return None;
        }
        let bounds = self.scroll.bounds();
        let viewport_h = f32::from(bounds.size.height);
        if viewport_h < 1.0 {
            return None;
        }
        let page_width = self.page_width();
        let content_h = 2.0 * PAGE_PAD_Y
            + self
                .dims
                .iter()
                .map(|dim| display_height(*dim, page_width))
                .sum::<f32>()
            + (self.dims.len().saturating_sub(1)) as f32 * PAGE_GAP;
        if content_h <= viewport_h + 1.0 {
            return None;
        }
        let max_scroll = content_h - viewport_h;
        let scroll_y = f32::from(-self.scroll.offset().y).clamp(0.0, max_scroll);
        let track_h = viewport_h;
        let thumb_h = (viewport_h / content_h * track_h)
            .max(MIN_THUMB_H)
            .min(track_h);
        let thumb_max_travel = (track_h - thumb_h).max(0.0);
        let thumb_top = if max_scroll > 0.0 {
            scroll_y / max_scroll * thumb_max_travel
        } else {
            0.0
        };
        Some(ScrollbarMetrics {
            track_top: f32::from(bounds.origin.y),
            track_h,
            thumb_h,
            thumb_top,
            max_scroll,
            thumb_max_travel,
        })
    }

    fn request_add_highlight(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else {
            return;
        };
        let Some(selection) = self.text_selection.take() else {
            return;
        };
        cx.emit(PdfPreviewEvent::OverlayChanged);
        cx.notify();
        let editor = self.editor.clone();
        store.update(cx, |store, cx| {
            store.enqueue(
                Some(AnnotationChange::Add {
                    page: selection.page,
                    quote: selection.quote,
                    occurrence: selection.occurrence,
                    note: String::new(),
                }),
                editor,
                cx,
            );
        });
    }

    fn request_add_annotation(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.text_selection.is_none() {
            return;
        }
        let preview_id = cx.entity_id();
        let editor = self.editor.clone();
        window.defer(cx, move |window, cx| {
            if let Err(error) = editor.update(cx, |editor, cx| {
                editor.open_pdf_annotation_prompt_for_preview(preview_id, window, cx);
            }) {
                eprintln!("打开 PDF 批注输入框失败：{error}");
            }
        });
    }

    fn request_edit_annotation(
        &self,
        annotation_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let preview_id = cx.entity_id();
        let editor = self.editor.clone();
        window.defer(cx, move |window, cx| {
            if let Err(error) = editor.update(cx, |editor, cx| {
                editor.open_pdf_annotation_editor(preview_id, annotation_id, window, cx);
            }) {
                eprintln!("打开 PDF 批注编辑框失败：{error}");
            }
        });
    }

    fn request_annotation_context_menu(
        &self,
        position: Point<Pixels>,
        annotation_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let preview_id = cx.entity_id();
        let editor = self.editor.clone();
        window.defer(cx, move |_, cx| {
            if let Err(error) = editor.update(cx, |editor, cx| {
                editor.open_pdf_annotation_context_menu(position, preview_id, annotation_id, cx);
            }) {
                eprintln!("打开 PDF 批注右键菜单失败：{error}");
            }
        });
    }

    fn request_selection_context_menu(
        &self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.text_selection.is_none() {
            return;
        }
        let preview_id = cx.entity_id();
        let editor = self.editor.clone();
        window.defer(cx, move |_, cx| {
            if let Err(error) = editor.update(cx, |editor, cx| {
                editor.open_pdf_selection_context_menu(position, preview_id, cx);
            }) {
                eprintln!("打开 PDF 选区右键菜单失败：{error}");
            }
        });
    }
}

impl Editor {
    pub(super) fn pdf_is_active(&self) -> bool {
        self.document_kind == super::workspace::DocumentKind::Pdf && self.file_path.is_some()
    }

    fn ensure_pdf_preview(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<PdfPreview>> {
        let path = self.file_path.as_ref().filter(|_| self.pdf_is_active())?;
        if let Some(preview) = &self.pdf_preview
            && preview.read(cx).path == *path
        {
            return Some(preview.clone());
        }
        let path = path.clone();
        let editor = cx.weak_entity();
        let preview = cx.new(|cx| PdfPreview::new(path, editor, window, cx));
        cx.subscribe(&preview, |_, _, _: &PdfPreviewEvent, cx| cx.notify())
            .detach();
        self.pdf_preview = Some(preview.clone());
        Some(preview)
    }

    pub(super) fn render_pdf_preview(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let preview = self.ensure_pdf_preview(window, cx);
        div()
            .id("pdf-pane")
            .size_full()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            // 分屏命令读取正文区的尺寸；PDF 自有滚动容器，不复用正文的滚轮行为。
            .track_scroll(&self.scroll_handle)
            .children(preview)
            .into_any_element()
    }

    pub(super) fn with_pdf_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        callback: impl FnOnce(&mut PdfPreview, &mut Window, &mut Context<PdfPreview>),
    ) -> bool {
        let Some(preview) = self.ensure_pdf_preview(window, cx) else {
            return false;
        };
        preview.update(cx, |preview, cx| callback(preview, window, cx));
        true
    }

    pub(super) fn pdf_preview_focus_handle(
        &self,
        preview_id: EntityId,
        cx: &App,
    ) -> Option<FocusHandle> {
        let preview = self
            .pdf_preview
            .as_ref()
            .filter(|preview| preview.entity_id() == preview_id)?;
        Some(preview.read(cx).focus_handle())
    }

    pub(super) fn pdf_selection_screen_bounds(&self, cx: &App) -> Option<Bounds<Pixels>> {
        let preview = self.pdf_preview.as_ref()?;
        preview.read(cx).selection_screen_bounds()
    }

    pub(super) fn copy_active_pdf_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(text) = self
            .pdf_preview
            .as_ref()
            .and_then(|preview| preview.read(cx).selected_text())
        else {
            return false;
        };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        true
    }

    pub(super) fn copy_pdf_selection_for_preview(
        &mut self,
        preview_id: EntityId,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(text) = self
            .pdf_preview
            .as_ref()
            .filter(|preview| preview.entity_id() == preview_id)
            .and_then(|preview| preview.read(cx).selected_text())
        else {
            return false;
        };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        true
    }

    pub(super) fn open_pdf_annotation_prompt(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(preview_id) = self.pdf_preview.as_ref().map(Entity::entity_id) else {
            return false;
        };
        self.open_pdf_annotation_prompt_for_preview(preview_id, window, cx)
    }

    pub(super) fn open_pdf_annotation_prompt_for_preview(
        &mut self,
        preview_id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.modal_is_open() {
            return false;
        }
        let Some(preview) = self
            .pdf_preview
            .as_ref()
            .filter(|preview| preview.entity_id() == preview_id)
            .cloned()
        else {
            return false;
        };
        let (store, selection) = {
            let state = preview.read(cx);
            let Some(store) = state.store.clone() else {
                return false;
            };
            let Some(selection) = state.text_selection.clone() else {
                return false;
            };
            (store, selection)
        };
        let strings = cx.global::<crate::i18n::I18nManager>().strings_arc();
        self.show_annotation_modal(
            super::modal::ModalSpec {
                title: strings.annotation_confirm.clone().into(),
                detail: None,
                buttons: vec![
                    strings.open_link_cancel.clone().into(),
                    strings.annotation_confirm.clone().into(),
                ],
                default_index: 1,
                cancel_index: 0,
            },
            strings.annotation_input.clone().into(),
            SharedString::default(),
            window,
            cx,
            move |text, editor, cx| {
                let note = text.trim().to_string();
                if note.is_empty() {
                    return;
                }
                if editor
                    .pdf_preview
                    .as_ref()
                    .is_some_and(|current| current.entity_id() == preview_id)
                {
                    preview.update(cx, |preview, cx| preview.clear_selection(cx));
                }
                let weak_editor = cx.weak_entity();
                store.update(cx, |store, cx| {
                    store.enqueue(
                        Some(AnnotationChange::Add {
                            page: selection.page,
                            quote: selection.quote,
                            occurrence: selection.occurrence,
                            note,
                        }),
                        weak_editor,
                        cx,
                    );
                });
            },
        );
        true
    }

    pub(super) fn add_pdf_highlight_from_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(preview_id) = self.pdf_preview.as_ref().map(Entity::entity_id) else {
            return false;
        };
        self.add_pdf_highlight_for_preview(preview_id, cx)
    }

    pub(super) fn add_pdf_highlight_for_preview(
        &mut self,
        preview_id: EntityId,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(preview) = self
            .pdf_preview
            .as_ref()
            .filter(|preview| preview.entity_id() == preview_id)
            .cloned()
        else {
            return false;
        };
        let had_selection = preview.read(cx).has_selection();
        if !had_selection {
            return false;
        }
        preview.update(cx, |preview, cx| preview.request_add_highlight(cx));
        true
    }

    pub(super) fn pdf_annotation_has_note(
        &self,
        preview_id: EntityId,
        annotation_id: u64,
        cx: &App,
    ) -> bool {
        let Some(preview) = self
            .pdf_preview
            .as_ref()
            .filter(|preview| preview.entity_id() == preview_id)
        else {
            return false;
        };
        let Some(store) = preview.read(cx).store.as_ref() else {
            return false;
        };
        store
            .read(cx)
            .find(annotation_id)
            .is_some_and(|item| !item.note.trim().is_empty())
    }

    pub(super) fn open_pdf_annotation_editor(
        &mut self,
        preview_id: EntityId,
        annotation_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal_is_open() {
            return;
        }
        let Some(preview) = self
            .pdf_preview
            .as_ref()
            .filter(|preview| preview.entity_id() == preview_id)
            .cloned()
        else {
            return;
        };
        let Some(store) = preview.read(cx).store.clone() else {
            return;
        };
        let Some(annotation) = store.read(cx).find(annotation_id) else {
            return;
        };
        let original = annotation.note.clone();
        let strings = cx.global::<crate::i18n::I18nManager>().strings_arc();
        let is_new_note = annotation.note.trim().is_empty();
        let title = if is_new_note {
            strings.annotation_confirm.clone()
        } else {
            strings.annotation_edit.clone()
        };
        let confirm_label = if is_new_note {
            strings.annotation_confirm.clone()
        } else {
            strings.preferences_save.clone()
        };
        self.show_annotation_modal(
            super::modal::ModalSpec {
                title: title.into(),
                detail: None,
                buttons: vec![
                    strings.open_link_cancel.clone().into(),
                    confirm_label.into(),
                ],
                default_index: 1,
                cancel_index: 0,
            },
            strings.annotation_input.clone().into(),
            annotation.note.into(),
            window,
            cx,
            move |text, _, cx| {
                let note = text.trim().to_string();
                if note.is_empty() || note == original {
                    return;
                }
                let weak_editor = cx.weak_entity();
                store.update(cx, |store, cx| {
                    store.enqueue(
                        Some(AnnotationChange::Update {
                            id: annotation_id,
                            note,
                        }),
                        weak_editor,
                        cx,
                    );
                });
            },
        );
    }

    pub(super) fn delete_pdf_annotation(
        &mut self,
        preview_id: EntityId,
        annotation_id: u64,
        cx: &mut Context<Self>,
    ) {
        let Some(preview) = self
            .pdf_preview
            .as_ref()
            .filter(|preview| preview.entity_id() == preview_id)
            .cloned()
        else {
            return;
        };
        let Some(store) = preview.read(cx).store.clone() else {
            return;
        };
        let weak_editor = cx.weak_entity();
        store.update(cx, |store, cx| {
            store.enqueue(Some(AnnotationChange::Remove(annotation_id)), weak_editor, cx);
        });
    }
}

#[cfg(test)]
pub(crate) struct PdfTestDirectory(PathBuf);

#[cfg(test)]
impl PdfTestDirectory {
    pub(crate) fn new() -> Self {
        let path = std::env::temp_dir().join(format!("velora-pdf-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

#[cfg(test)]
impl Drop for PdfTestDirectory {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!("清理 PDF 测试目录失败：{error}");
        }
    }
}
