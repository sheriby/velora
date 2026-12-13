//! 正文媒体在仍有绘制它的元素时共享一次解码。

use gpui::{
    App, AppContext, BorrowAppContext, Entity, Global, ImageCacheItem, ImageSource, Img, Resource,
    WeakEntity, Window, img,
};
use std::collections::HashMap;

struct ImageEntry {
    image: WeakEntity<ImageCacheItem>,
    retry_on_failure: bool,
}

#[derive(Default)]
struct DocumentImages(HashMap<Resource, ImageEntry>);

impl Global for DocumentImages {}

fn active_image(resource: &Resource, cx: &App) -> Option<Entity<ImageCacheItem>> {
    let entry = cx.try_global::<DocumentImages>()?.0.get(resource)?;
    let image = entry.image.upgrade()?;
    if entry.retry_on_failure && matches!(image.read(cx).get(), Some(Err(_))) {
        return None;
    }
    Some(image)
}

pub(crate) fn retry_failed_remote_images(cx: &mut App) {
    if !cx.has_global::<DocumentImages>() {
        return;
    }
    // 旧请求可能在代理切换后才失败。等绘制时再判断，保留在途请求和已解码的图片。
    cx.update_global::<DocumentImages, _>(|images, cx| {
        for (resource, entry) in &mut images.0 {
            if matches!(resource, Resource::Uri(_))
                && let Some(image) = entry.image.upgrade()
            {
                entry.retry_on_failure = !matches!(image.read(cx).get(), Some(Ok(_)));
            }
        }
    });
    cx.refresh_windows();
}

fn shared_image(resource: &Resource, cx: &mut App) -> Entity<ImageCacheItem> {
    if let Some(image) = active_image(resource, cx) {
        return image;
    }
    let image = cx.new(|cx| {
        let id = cx.entity_id();
        let key = resource.clone();
        cx.on_release(move |item: &mut ImageCacheItem, cx| {
            // 同一路径可能已经有了新一代图片；旧实体最后释放时只注销自己的弱引用。
            if cx
                .try_global::<DocumentImages>()
                .and_then(|images| images.0.get(&key))
                .is_some_and(|entry| entry.image.entity_id() == id)
            {
                cx.global_mut::<DocumentImages>().0.remove(&key);
            }
            if let Some(Ok(image)) = item.get() {
                cx.drop_image(image, None);
            }
        })
        .detach();
        ImageCacheItem::new(resource, cx)
    });
    cx.default_global::<DocumentImages>().0.insert(
        resource.clone(),
        ImageEntry {
            image: image.downgrade(),
            retry_on_failure: false,
        },
    );
    image
}

pub(crate) fn document_image(source: impl Into<ImageSource>) -> Img {
    let source = source.into();
    let ImageSource::Resource(resource) = source else {
        return img(source);
    };
    img(move |window: &mut Window, cx: &mut App| {
        let image = shared_image(&resource, cx);
        // GPUI 会在元素退出绘制树时清掉这份强引用，多个窗口之间仍共用同一张图。
        window.with_global_id(
            ("document-image", image.entity_id()).into(),
            |id, window| {
                window.with_element_state(id, |_: Option<Entity<ImageCacheItem>>, window| {
                    (image.read(cx).use_image(window), image)
                })
            },
        )
    })
}

pub(crate) fn invalidate_document_image(resource: &Resource, cx: &mut App) {
    if let Some(image) = active_image(resource, cx) {
        image.update(cx, |item, cx| {
            if let Some(Ok(previous)) = item.get() {
                cx.drop_image(previous, None);
            }
            *item = ImageCacheItem::new(resource, cx);
        });
        cx.refresh_windows();
    }
}

pub(crate) fn natural_image_size(
    source: &crate::components::ImageResolvedSource,
    previous: Option<gpui::Size<gpui::Pixels>>,
    cx: &App,
) -> Option<gpui::Size<gpui::Pixels>> {
    use crate::components::ImageResolvedSource;

    let (resource, path) = match source {
        ImageResolvedSource::Local(path) => (Resource::from(path.clone()), path.as_path()),
        ImageResolvedSource::Remote(uri) => {
            let url = uri.as_ref();
            let path = url.split(['?', '#']).next()?;
            (Resource::from(uri.clone()), std::path::Path::new(path))
        }
    };
    // 离屏会释放位图。重新挂载到解码完成之间沿用上次尺寸，避免视口上方的
    // 图片先塌成零高再撑开。确定加载失败后改由错误占位决定高度。
    let image = match active_image(&resource, cx).and_then(|entry| entry.read(cx).get()) {
        Some(Ok(image)) => image,
        Some(Err(_)) => return None,
        None => return previous,
    };
    // GPUI 的 SVG 缓存是超采样位图，不能把解码宽度当作排版宽度。
    let scale = if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("svg")) {
        gpui::SMOOTH_SVG_SCALE_FACTOR
    } else {
        1.0
    };
    let size = image.size(0);
    (size.width.0 > 0 && size.height.0 > 0)
        .then(|| size.map(|dimension| gpui::px(dimension.0 as f32 / scale)))
}

#[cfg(test)]
pub(crate) fn decoded_document_image(
    resource: &Resource,
    cx: &App,
) -> Option<std::sync::Arc<gpui::RenderImage>> {
    active_image(resource, cx)?.read(cx).get()?.ok()
}

/// 生成物的键由源码和显示参数决定。窗口持有 SVG 正文，磁盘缓存可以随时回收。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GeneratedSvg {
    pub(crate) path: std::path::PathBuf,
    pub(crate) svg: std::sync::Arc<str>,
}

impl std::hash::Hash for GeneratedSvg {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.path.hash(state);
    }
}

type DecodedSvg = Option<std::sync::Arc<gpui::RenderImage>>;

#[derive(Default)]
struct MountedSvgs(HashMap<std::path::PathBuf, WeakEntity<DecodedSvg>>);
impl Global for MountedSvgs {}

impl gpui::Asset for GeneratedSvg {
    type Source = Self;
    type Output = Result<std::sync::Arc<gpui::RenderImage>, gpui::ImageCacheError>;

    fn load(source: Self, cx: &mut App)
        -> impl std::future::Future<Output = Self::Output> + Send + 'static
    {
        let renderer = cx.svg_renderer();
        async move { renderer.render_single_frame(source.svg.as_bytes(), 1.0).map_err(Into::into) }
    }
}

impl GeneratedSvg {
    fn mount(&self, cx: &mut App) -> Entity<DecodedSvg> {
        if let Some(existing) = cx.try_global::<MountedSvgs>()
            .and_then(|images| images.0.get(&self.path)).and_then(WeakEntity::upgrade)
        {
            return existing;
        }
        let source = self.clone();
        let owner = cx.new(|cx| {
            let id = cx.entity_id();
            cx.on_release(move |decoded: &mut DecodedSvg, cx| {
                if cx.try_global::<MountedSvgs>().and_then(|images| images.0.get(&source.path))
                    .is_some_and(|entry| entry.entity_id() == id)
                {
                    cx.global_mut::<MountedSvgs>().0.remove(&source.path);
                    cx.remove_asset::<GeneratedSvg>(&source);
                    if let Some(image) = decoded.take() { cx.drop_image(image, None); }
                }
            }).detach();
            None
        });
        cx.default_global::<MountedSvgs>().0.insert(self.path.clone(), owner.downgrade());
        owner
    }
}

impl From<GeneratedSvg> for ImageSource {
    fn from(source: GeneratedSvg) -> Self {
        ImageSource::Custom(std::sync::Arc::new(move |window, cx| {
            let owner = source.mount(cx);
            let result = window.use_asset::<GeneratedSvg>(&source, cx);
            if owner.read(cx).is_none() && let Some(Ok(image)) = &result {
                owner.update(cx, |decoded, _| *decoded = Some(image.clone()));
            }
            window.with_global_id(("generated-svg", owner.entity_id()).into(), |id, window| {
                window.with_element_state(id, |_: Option<Entity<DecodedSvg>>, _| (result, owner))
            })
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::GeneratedSvg;
    use gpui::{Context, IntoElement, ParentElement, Render, TestAppContext, Window, div};

    struct MountedImage(Option<GeneratedSvg>);

    impl Render for MountedImage {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().children(self.0.clone().map(super::document_image))
        }
    }

    #[gpui::test]
    fn client_change_leaves_failed_local_images_for_the_file_watcher(cx: &mut TestAppContext) {
        let missing =
            std::env::temp_dir().join(format!("velora-missing-{}.svg", uuid::Uuid::new_v4()));
        let resource = gpui::Resource::from(missing);
        let original = cx.update(|cx| super::shared_image(&resource, cx));
        cx.run_until_parked();
        cx.update(|cx| {
            assert!(matches!(original.read(cx).get(), Some(Err(_))));
            super::retry_failed_remote_images(cx);
            let current = super::shared_image(&resource, cx);
            assert_eq!(current.entity_id(), original.entity_id());
        });
    }

    #[gpui::test]
    fn audit_generated_svg_remains_decodable_across_windows_after_disk_eviction(cx: &mut TestAppContext) {
        let path = std::env::temp_dir().join(format!("velora-mounted-{}.svg", uuid::Uuid::new_v4()));
        let svg = GeneratedSvg {
            path,
            svg: r#"<svg xmlns="http://www.w3.org/2000/svg" width="12" height="8"><rect width="12" height="8"/></svg>"#.into(),
        };
        std::fs::write(&svg.path, svg.svg.as_bytes()).unwrap();
        std::fs::remove_file(&svg.path).unwrap();
        let mut other_app = cx.clone();
        let (first, view) = cx.add_window_view(|_, _| MountedImage(Some(svg.clone())));
        let (second, other) = other_app.add_window_view(|_, _| MountedImage(Some(svg.clone())));
        for window in [&mut *view, &mut *other] {
            window.update(|window, cx| window.draw(cx).clear(cx));
            window.run_until_parked();
            window.update(|window, cx| {
                window.draw(cx).clear(cx);
                assert!(window.get_asset::<GeneratedSvg>(&svg, cx).unwrap().is_ok());
            });
        }
        first.update(view, |state, cx| { state.0 = None; cx.notify(); });
        view.update(|window, cx| window.draw(cx).clear(cx));
        view.run_until_parked();
        other.update(|_, cx| assert!(cx.has_asset::<GeneratedSvg>(&svg)));
        second.update(other, |state, cx| { state.0 = None; cx.notify(); });
        other.update(|window, cx| window.draw(cx).clear(cx));
        other.run_until_parked();
        other.update(|_, cx| assert!(!cx.has_asset::<GeneratedSvg>(&svg)));
    }
}
