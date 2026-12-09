//! PDF 页面的只读宿主，批注与原始文件分开保存。
use super::Editor;
use anyhow::Context as _;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, EntityId, Global, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _,
    WeakEntity, Window, div, hsla,
};
use gpui_pdf::{Highlight, NormRect, PdfStyle, PdfView};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    cell::Cell,
    collections::{HashMap, VecDeque},
    fs,
    io::{ErrorKind, Read as _},
    path::{Path, PathBuf},
    rc::Rc,
};

const MAX_ANNOTATION_BYTES: usize = 2 * 1024 * 1024;

fn raster_quality(scale_factor: f32) -> f32 {
    // 高分屏的像素开销随缩放平方增长，预读相邻页也会乘上这份开销。
    1.5 / scale_factor.max(1.5)
}

pub(crate) fn is_pdf_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Annotation {
    id: u64,
    page: usize,
    target: AnnotationTarget,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum AnnotationTarget {
    Text {
        quote: String,
        occurrence: usize,
    },
    Area {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
    },
}

impl Annotation {
    fn into_highlight(self) -> Highlight {
        let (quote, occurrence, region) = match self.target {
            AnnotationTarget::Text { quote, occurrence } => (quote, occurrence, None),
            AnnotationTarget::Area {
                x,
                y,
                width,
                height,
            } => (
                String::new(),
                0,
                Some(NormRect {
                    x,
                    y,
                    w: width,
                    h: height,
                }),
            ),
        };
        Highlight {
            id: self.id,
            page: self.page,
            quote,
            occurrence,
            color: hsla(0.14, 0.95, 0.55, 0.45),
            region,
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
        target: AnnotationTarget,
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
        AnnotationChange::Add { page, target } => {
            if annotations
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
            annotations.push(Annotation { id, page, target });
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
    fn open(
        pdf: &Path,
        editor: WeakEntity<Editor>,
        cx: &mut gpui::App,
    ) -> anyhow::Result<Entity<Self>> {
        if let Some(store) = cx
            .default_global::<AnnotationStores>()
            .0
            .get(pdf)
            .and_then(WeakEntity::upgrade)
        {
            return Ok(store);
        }
        let config = crate::config::VeloraConfigDirs::from_system()?
            .config_dir()
            .to_path_buf();
        let store = cx.new(|cx| {
            let mut state = Self {
                pdf: pdf.into(),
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
        stores.insert(pdf.into(), store.downgrade());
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

    fn highlights(&self) -> Vec<Highlight> {
        self.annotations
            .iter()
            .cloned()
            .map(Annotation::into_highlight)
            .collect()
    }
}

fn confirm_delete_highlight(
    id: u64,
    preview_id: EntityId,
    editor: WeakEntity<Editor>,
    store: Entity<AnnotationStore>,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    window.defer(cx, move |_, cx| {
        let detail = {
            let state = store.read(cx);
            let Some(annotation) = state
                .annotations
                .iter()
                .find(|annotation| annotation.id == id)
            else {
                return;
            };
            match &annotation.target {
                AnnotationTarget::Text { quote, .. } => Some(quote.clone().into()),
                AnnotationTarget::Area { .. } => None,
            }
        };
        let result = editor.update(cx, |editor, cx| {
            if editor.modal_is_open()
                || editor
                    .pdf_preview
                    .as_ref()
                    .is_none_or(|preview| preview.entity_id() != preview_id)
            {
                return;
            }
            let strings = cx.global::<crate::i18n::I18nManager>().strings_arc();
            editor.show_modal_with_destructive_button(
                super::modal::ModalSpec {
                    title: strings.pdf_delete_highlight_confirm.clone().into(),
                    detail,
                    buttons: vec![
                        strings.preferences_cancel.clone().into(),
                        strings.annotation_delete.clone().into(),
                    ],
                    default_index: 0,
                    cancel_index: 0,
                },
                1,
                move |choice, _, _, cx| {
                    if choice == 1 {
                        let editor = cx.weak_entity();
                        store.update(cx, |store, cx| {
                            store.enqueue(Some(AnnotationChange::Remove(id)), editor, cx)
                        });
                    }
                },
                cx,
            );
        });
        if let Err(error) = result {
            eprintln!("无法显示删除 PDF 高亮的确认框：{error}");
        }
    });
}

pub(super) struct PdfPreview {
    path: PathBuf,
    viewer: Entity<PdfView>,
    style: Rc<Cell<PdfStyle>>,
    quality: Rc<Cell<f32>>,
}

impl PdfPreview {
    fn new(
        path: PathBuf,
        editor: WeakEntity<Editor>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let style = Rc::new(Cell::new(pdf_style(cx)));
        let quality = Rc::new(Cell::new(raster_quality(window.scale_factor())));
        let viewer = cx.new(|cx| {
            let style = style.clone();
            let quality = quality.clone();
            let mut view = PdfView::new(
                path.clone(),
                Rc::new(move || style.get()),
                Rc::new(move || quality.get()),
                cx,
            );
            view.fit_width(cx);
            view
        });

        cx.subscribe(&viewer, |_, _, _: &gpui_pdf::PdfEvent, cx| cx.notify())
            .detach();
        let handle = window.window_handle();
        cx.on_release(move |preview, cx| {
            let viewer = preview.viewer.clone();
            // 分屏移除也会销毁宿主。不在旧窗口的更新栈里重入，等它退出后释放图集。
            cx.defer(move |cx| {
                if cx.windows().contains(&handle)
                    && let Err(error) = handle.update(cx, |_, window, cx| {
                        viewer.update(cx, |viewer, cx| viewer.release(window, cx));
                    })
                {
                    // 窗口一起关闭时图集已经随窗口释放。
                    eprintln!("PDF 视图销毁时原窗口不可用：{error}");
                }
            });
        })
        .detach();

        match AnnotationStore::open(&path, editor.clone(), cx) {
            Ok(store) => {
                let preview_id = cx.entity_id();
                cx.observe(&store, |preview, store, cx| {
                    let highlights = store.read(cx).highlights();
                    preview
                        .viewer
                        .update(cx, |viewer, cx| viewer.set_highlights(highlights, cx));
                })
                .detach();
                let highlights = store.read(cx).highlights();
                viewer.update(cx, |view, cx| {
                    view.set_highlights(highlights, cx);
                    let save = {
                        let store = store.clone();
                        let editor = editor.clone();
                        move |page, target, _: &mut Window, cx: &mut gpui::App| {
                            let editor = editor.clone();
                            store.update(cx, |store, cx| {
                                store.enqueue(
                                    Some(AnnotationChange::Add { page, target }),
                                    editor,
                                    cx,
                                );
                            });
                        }
                    };
                    let save_text = save.clone();
                    view.set_on_create_highlight(Rc::new(
                        move |page, quote, occurrence, _, window, cx| {
                            save_text(
                                page,
                                AnnotationTarget::Text { quote, occurrence },
                                window,
                                cx,
                            );
                        },
                    ));
                    view.set_on_create_area(
                        Rc::new(move |page, area, _, window, cx| {
                            save(
                                page,
                                AnnotationTarget::Area {
                                    x: area.x,
                                    y: area.y,
                                    width: area.w,
                                    height: area.h,
                                },
                                window,
                                cx,
                            );
                        }),
                        cx,
                    );
                    view.set_on_highlight(Rc::new(move |id, window, cx| {
                        confirm_delete_highlight(
                            id,
                            preview_id,
                            editor.clone(),
                            store.clone(),
                            window,
                            cx,
                        );
                    }));
                });
            }
            Err(error) => {
                cx.defer(move |cx| report_annotations_error(&editor, error, cx));
            }
        }
        Self {
            path,
            viewer,
            style,
            quality,
        }
    }
}

fn report_annotations_error(editor: &WeakEntity<Editor>, error: anyhow::Error, cx: &mut gpui::App) {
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

fn pdf_style(cx: &gpui::App) -> PdfStyle {
    let theme = cx.global::<crate::theme::ThemeManager>().derived_theme(cx);
    PdfStyle {
        bg: theme.colors.editor_background,
        border: theme.colors.dialog_border,
        placeholder_bg: theme.colors.dialog_surface,
        placeholder_fg: theme.colors.dialog_muted,
        header_fg: theme.colors.text_default,
        header_muted: theme.colors.dialog_muted,
    }
}

impl Render for PdfPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.style.set(pdf_style(cx));
        self.quality.set(raster_quality(window.scale_factor()));
        let content = if self.viewer.read(cx).is_locked() {
            let message = cx
                .global::<crate::i18n::I18nManager>()
                .strings()
                .pdf_locked
                .clone();
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(self.style.get().header_muted)
                .child(message)
                .into_any_element()
        } else {
            self.viewer.clone().into_any_element()
        };
        div()
            .id("velora-pdf-preview")
            .debug_selector(|| "velora-pdf-preview".into())
            .size_full()
            .min_w(gpui::px(0.0))
            .min_h(gpui::px(0.0))
            .child(content)
    }
}

impl Editor {
    pub(super) fn pdf_is_active(&self) -> bool {
        self.file_path.as_deref().is_some_and(is_pdf_path)
    }

    fn ensure_pdf_preview(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<PdfPreview>> {
        let path = self.file_path.as_ref().filter(|path| is_pdf_path(path))?;
        if let Some(preview) = &self.pdf_preview
            && preview.read(cx).path == *path
        {
            return Some(preview.clone());
        }
        let path = path.clone();
        let editor = cx.weak_entity();
        let preview = cx.new(|cx| PdfPreview::new(path, editor, window, cx));
        self.pdf_preview = Some(preview.clone());
        Some(preview)
    }

    pub(super) fn render_pdf_preview(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let preview = self.ensure_pdf_preview(window, cx);
        div()
            .id("pdf-pane")
            .size_full()
            .flex_1()
            .min_w(gpui::px(0.0))
            .min_h(gpui::px(0.0))
            // 分屏命令读取正文区的尺寸；PDF 自有滚动容器，不复用正文的滚轮行为。
            .track_scroll(&self.scroll_handle)
            .children(preview)
            .into_any_element()
    }

    pub(super) fn with_pdf_view(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
        callback: impl FnOnce(&mut PdfView, &mut Context<PdfView>),
    ) -> bool {
        let Some(preview) = self.ensure_pdf_preview(window, cx) else {
            return false;
        };
        let viewer = preview.read(cx).viewer.clone();
        viewer.update(cx, callback);
        true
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

#[cfg(test)]
mod tests {
    use super::*;

    fn write_highlight(
        path: &Path,
        page: usize,
        target: AnnotationTarget,
    ) -> anyhow::Result<Vec<Annotation>> {
        change_annotations(path, AnnotationChange::Add { page, target })
    }

    #[test]
    fn pdf_highlights_round_trip_without_writing_to_pdf() {
        let root = PdfTestDirectory::new();
        let pdf = root.path().join("原文.pdf");
        let original = include_bytes!("../../fixtures/pdf/reading.pdf");
        fs::write(&pdf, original).unwrap();
        let store = root.path().join("separate").join("annotations.json");
        assert!(read_annotations(&store).unwrap().is_empty());
        let text = || AnnotationTarget::Text {
            quote: "Velora draft evidence".into(),
            occurrence: 0,
        };
        let area = || AnnotationTarget::Area {
            x: 0.1,
            y: 0.15,
            width: 0.4,
            height: 0.25,
        };
        write_highlight(&store, 0, text()).unwrap();
        write_highlight(&store, 0, area()).unwrap();
        write_highlight(&store, 0, area()).unwrap();
        let mut items = read_annotations(&store)
            .unwrap()
            .into_iter()
            .map(Annotation::into_highlight);
        let highlight = items.next().unwrap();
        assert_eq!((highlight.page, highlight.occurrence), (0, 0));
        assert_eq!(highlight.quote, "Velora draft evidence");
        assert!(highlight.region.is_none());
        let region = items.next().unwrap().region.unwrap();
        assert_eq!(
            (region.x, region.y, region.w, region.h),
            (0.1, 0.15, 0.4, 0.25)
        );
        assert!(items.next().is_none());
        let remaining = change_annotations(&store, AnnotationChange::Remove(highlight.id)).unwrap();
        assert_eq!(remaining.len(), 1);
        assert!(matches!(remaining[0].target, AnnotationTarget::Area { .. }));
        assert_eq!(fs::read(pdf).unwrap(), original);
    }

    #[test]
    fn pdf_never_overwrites_corrupt_annotation_data() {
        let root = PdfTestDirectory::new();
        let store = root.path().join("annotations.json");
        fs::write(&store, "invalid JSON").unwrap();
        assert!(
            write_highlight(
                &store,
                0,
                AnnotationTarget::Text {
                    quote: "quote".into(),
                    occurrence: 0
                }
            )
            .is_err()
        );
        assert_eq!(fs::read_to_string(store).unwrap(), "invalid JSON");
    }

    #[test]
    fn pdf_fixture_exposes_renderable_text() {
        let bytes = include_bytes!("../../fixtures/pdf/reading.pdf");
        let document = gpui_pdf::parse(std::sync::Arc::new(bytes.to_vec())).unwrap();
        let text = gpui_pdf::extract_page_text(&document, 0).unwrap();
        assert!(text.text().contains("Velora draft evidence"));
        let image = gpui_pdf::render_page(&document, 0, 1.0).unwrap();
        assert!(image.size(0).width > gpui::DevicePixels(0));
    }

    #[test]
    fn pdf_raster_quality_caps_high_dpi_work() {
        assert_eq!(raster_quality(1.0), 1.0);
        assert_eq!(raster_quality(1.5), 1.0);
        assert_eq!(2.0 * raster_quality(2.0), 1.5);
        assert_eq!(3.0 * raster_quality(3.0), 1.5);
    }

    #[gpui::test]
    fn pdf_region_deletion_preserves_the_document_and_other_highlights(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::editor::tests::common::{init_editor_test_app, redraw};
        use gpui::{point, px, size};
        use gpui_kit::test::TestWindowExt as _;

        init_editor_test_app(cx);
        let directory = PdfTestDirectory::new();
        let _config = crate::config::override_test_config_root(directory.path().join("config"));
        let path = directory.path().join("reading.pdf");
        let original = include_bytes!("../../fixtures/pdf/reading.pdf");
        fs::write(&path, original).unwrap();
        let store = annotation_path(&path).unwrap();
        write_highlight(
            &store,
            0,
            AnnotationTarget::Text {
                quote: "Velora draft evidence".into(),
                occurrence: 0,
            },
        )
        .unwrap();

        for reopen in [false, true] {
            let (editor, visual) =
                cx.add_window_view(|_, cx| Editor::from_markdown(cx, String::new(), None));
            visual.simulate_resize(size(px(1100.0), px(750.0)));
            visual.update(|window, cx| {
                window.activate_window();
                editor.update(cx, |editor, cx| {
                    editor.open_workspace_file(path.clone(), window, cx);
                    if !reopen {
                        assert!(
                            editor.with_pdf_view(window, cx, |view, cx| view.toggle_area_mode(cx))
                        );
                    }
                });
            });
            redraw(visual);
            redraw(visual);
            let pivot = visual.debug_bounds("velora-pdf-preview").unwrap().center();
            if reopen {
                let highlight = pivot + point(px(18.0), px(16.0));
                for confirm in [false, true] {
                    visual.simulate_click(highlight, gpui::Modifiers::none());
                    redraw(visual);
                    visual.update(|window, cx| {
                        editor.update(cx, |editor, cx| {
                            let spec = editor.modal_spec().expect("点击高亮应提供删除入口");
                            let choice = if confirm { 1 } else { spec.cancel_index };
                            editor.dismiss_modal(choice, window, cx);
                        });
                    });
                    redraw(visual);
                    assert_eq!(
                        read_annotations(&store).unwrap().len(),
                        if confirm { 1 } else { 2 }
                    );
                }
            } else {
                visual.update(|window, cx| {
                    window.drag(pivot, pivot + point(px(36.0), px(32.0)), cx);
                });
                redraw(visual);
                let saved = read_annotations(&store).unwrap();
                assert_eq!(saved.len(), 2);
                assert!(matches!(saved[1].target, AnnotationTarget::Area { .. }));
            }
        }

        assert!(matches!(
            read_annotations(&store).unwrap()[0].target,
            AnnotationTarget::Text { .. }
        ));
        assert_eq!(fs::read(path).unwrap(), original);
    }
}
