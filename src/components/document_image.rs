//! 正文媒体在仍有绘制它的元素时共享一次解码。

use gpui::{
    App, AppContext, Entity, Global, ImageCacheItem, ImageSource, Img, Resource, WeakEntity,
    Window, img,
};
use std::collections::HashMap;

#[derive(Default)]
struct DocumentImages(HashMap<Resource, WeakEntity<ImageCacheItem>>);

impl Global for DocumentImages {}

fn active_image(resource: &Resource, cx: &App) -> Option<Entity<ImageCacheItem>> {
    cx.try_global::<DocumentImages>()?
        .0
        .get(resource)?
        .upgrade()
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
                .is_some_and(|entry| entry.entity_id() == id)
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
    cx.default_global::<DocumentImages>()
        .0
        .insert(resource.clone(), image.downgrade());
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
