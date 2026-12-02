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
