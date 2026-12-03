//! 正文、预览及 AI 面板订阅同一份后台布局。请求完成后按各视图当前源码取图。

use super::{MermaidSource, MermaidSvgRender, mermaid_cache_key, render_mermaid_svg_for_theme};
use gpui::{App, AppContext, EntityId, Global, SharedString};
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

type DisplayResult = Result<MermaidSvgRender, SharedString>;

#[derive(Clone, Eq, PartialEq, Hash)]
struct DisplayKey {
    body: String,
    width: u32,
    dark: bool,
}

struct CachedDiagram {
    result: DisplayResult,
    retry_at: Option<Instant>,
}

#[derive(Default)]
struct DiagramRequests {
    pending: HashMap<DisplayKey, HashSet<EntityId>>,
    ready: HashMap<DisplayKey, CachedDiagram>,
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
    let key = DisplayKey {
        body: mermaid_cache_key(&source.body),
        width: width.to_bits(),
        dark,
    };
    if let Some(cached) = cx
        .try_global::<DiagramRequests>()
        .and_then(|requests| requests.ready.get(&key))
        && cached
            .retry_at
            .is_none_or(|retry_at| cx.background_executor().now() < retry_at)
    {
        return Some(cached.result.clone());
    }
    let requests = cx.default_global::<DiagramRequests>();
    if let Some(views) = requests.pending.get_mut(&key) {
        views.insert(view);
        return None;
    }
    requests.pending.insert(key.clone(), HashSet::from([view]));
    let source = source.clone();
    let worker =
        cx.background_spawn(async move { render_mermaid_svg_for_theme(&source, width, dark) });
    cx.spawn(async move |cx| {
        let result = worker.await;
        cx.update(|cx| {
            // 磁盘错误可能随时恢复。保留短暂冷却可以避免错误提示引起重绘和重试循环。
            let retry_at = result
                .as_ref()
                .err()
                .filter(|error| error.is::<std::io::Error>())
                .map(|_| cx.background_executor().now() + Duration::from_secs(1));
            let result = result.map_err(|error| error.to_string().into());
            let requests = cx.global_mut::<DiagramRequests>();
            let views = requests.pending.remove(&key).unwrap_or_default();
            if requests.ready.contains_key(&key) {
                requests.order.retain(|previous| previous != &key);
            } else if requests.ready.len() >= super::MERMAID_MEMORY_CACHE_LIMIT
                && let Some(old) = requests.order.pop_front()
            {
                requests.ready.remove(&old);
            }
            requests.order.push_back(key.clone());
            requests
                .ready
                .insert(key, CachedDiagram { result, retry_at });
            for view in views {
                cx.notify(view);
            }
        });
    })
    .detach();
    None
}
