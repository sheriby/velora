//! 正文、预览及 AI 面板订阅同一份后台布局。请求完成后按各视图当前源码取图。

use super::{MermaidSource, MermaidSvgRender, mermaid_cache_key, render_mermaid_svg_for_theme};
use gpui::{App, AppContext, EntityId, Global, SharedString};
use std::collections::{HashMap, HashSet, VecDeque};

type DisplayResult = Result<MermaidSvgRender, SharedString>;

#[derive(Clone, Eq, PartialEq, Hash)]
struct DisplayKey {
    body: String,
    width: u32,
    dark: bool,
}

#[derive(Default)]
struct DiagramRequests {
    pending: HashMap<DisplayKey, HashSet<EntityId>>,
    ready: HashMap<DisplayKey, DisplayResult>,
    order: VecDeque<DisplayKey>,
}
impl Global for DiagramRequests {}

pub(crate) fn request_diagram(
    source: &MermaidSource,
    available_width: f32,
    dark: bool,
    view: EntityId,
    cx: &mut App,
) -> Option<DisplayResult> {
    let width = available_width.max(1.0).round();
    let key = DisplayKey { body: mermaid_cache_key(&source.body), width: width.to_bits(), dark };
    let requests = cx.default_global::<DiagramRequests>();
    if let Some(result) = requests.ready.get(&key) {
        return Some(result.clone());
    }
    if let Some(views) = requests.pending.get_mut(&key) {
        views.insert(view);
        return None;
    }
    requests.pending.insert(key.clone(), HashSet::from([view]));
    let source = source.clone();
    let worker = cx.background_spawn(async move {
        render_mermaid_svg_for_theme(&source, width, dark).map_err(|error| error.to_string().into())
    });
    cx.spawn(async move |cx| {
        let result = worker.await;
        cx.update(|cx| {
            let requests = cx.global_mut::<DiagramRequests>();
            let views = requests.pending.remove(&key).unwrap_or_default();
            if requests.ready.len() >= super::MERMAID_MEMORY_CACHE_LIMIT
                && let Some(old) = requests.order.pop_front()
            {
                requests.ready.remove(&old);
            }
            requests.order.push_back(key.clone());
            requests.ready.insert(key, result);
            for view in views { cx.notify(view); }
        });
    }).detach();
    None
}
