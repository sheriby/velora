//! Mermaid fenced-block parsing and SVG rendering helpers.
//! 缓存写入 velora 独立目录。

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

mod display;
pub(crate) use display::request_diagram;

use anyhow::{Context as _, anyhow};
use merman::svg::SvgPipeline;
use merman::{
    Engine, MermaidConfig, OperationControl, RenderOutput, RenderRequest, Renderer, SvgRequest,
};

use crate::components::block::BlockKind;

const MERMAID_FONT_SIZE: f32 = 16.0;

/// 进程内缓存最多记几条显示结果。草稿每编辑一次就产生一个新键，不设上限就会一直
/// 攒整份 SVG（与 latex 那份同一档：256 条）。
const MERMAID_MEMORY_CACHE_LIMIT: usize = 256;

/// 进程内的渲染结果缓存。
///
/// 渲染是**每次重绘**都跑的：正文里每张可见且失焦的图都会调到这里，而磁盘缓存命中
/// 也要付 `create_dir_all`（两次）加 `fs::read_to_string`（两次：基础 SVG 与显示 SVG）。
/// 形状照 `latex/mod.rs` 的 `LatexSvgCache`：`OnceLock<Mutex<..>>` + 条数上限 + 有序淘汰。
///
/// 为什么不只缓存渲染结果：算显示缩放要用渲染器的**固有尺寸**，它平时只能靠读基础
/// SVG 得到。把固有尺寸也按正文键记一份，命中时就无需再读取基础文件。
#[derive(Default)]
struct MermaidSvgMemoryCache {
    intrinsic: HashMap<String, MermaidSvgSize>,
    renders: HashMap<String, MermaidSvgRender>,
    order: VecDeque<String>,
}

static MEMORY_CACHE: OnceLock<Mutex<MermaidSvgMemoryCache>> = OnceLock::new();

fn memory_cache() -> &'static Mutex<MermaidSvgMemoryCache> {
    MEMORY_CACHE.get_or_init(|| Mutex::new(MermaidSvgMemoryCache::default()))
}

/// 锁中毒按「未命中」处理：缓存未命中永远是对的，只是多付一次磁盘。
fn lock_memory_cache() -> Option<std::sync::MutexGuard<'static, MermaidSvgMemoryCache>> {
    memory_cache().lock().ok()
}

/// 命中时只检查显示文件是否存在，无需重读或解析 SVG。
fn memory_cached_render(
    base_key: &str,
    available_width: f32,
) -> Option<MermaidSvgRender> {
    let intrinsic = {
        let cache = lock_memory_cache()?;
        *cache.intrinsic.get(base_key)?
    };
    let scale = mermaid_display_scale(intrinsic.width, intrinsic.height, available_width);
    let display_key = display_cache_key(base_key, scale);
    let cache = lock_memory_cache()?;
    let rendered = cache.renders.get(&display_key)?.clone();
    // 已挂载的窗口持有 SVG 正文，后续请求仍要补回被清理的磁盘缓存。
    rendered.image.path.is_file().then_some(rendered)
}

impl MermaidSvgMemoryCache {
    fn remember_intrinsic(&mut self, base_key: &str, size: MermaidSvgSize) {
        if self.intrinsic.len() >= MERMAID_MEMORY_CACHE_LIMIT
            && !self.intrinsic.contains_key(base_key)
        {
            // 这张表每条只记固有尺寸，超上限整张清掉：最坏多读一次基础 SVG。
            self.intrinsic.clear();
        }
        self.intrinsic.insert(base_key.to_string(), size);
    }
}

fn remember_render(display_key: &str, rendered: &MermaidSvgRender) {
    let Some(mut cache) = lock_memory_cache() else {
        return;
    };
    let MermaidSvgMemoryCache { renders, order, .. } = &mut *cache;
    super::svg_cache::remember_render(
        renders,
        order,
        display_key.to_string(),
        rendered.clone(),
        MERMAID_MEMORY_CACHE_LIMIT,
    );
}

impl MermaidSvgRender {
    pub(crate) fn preview_region(&self, region: [f32; 4], scale: f32)
        -> anyhow::Result<crate::components::document_image::GeneratedSvg>
    {
        let svg = &self.image.svg;
        let (start, end) = svg_root_tag_range(svg)?;
        let root = &svg[start..end];
        let [offset_x, offset_y, _, _] = svg_root_attr(root, "viewBox").and_then(|v| parse_view_box(&v))
            .unwrap_or([0.0, 0.0, self.intrinsic.width, self.intrinsic.height]);
        let [x, y, width, height] = region;
        let size = MermaidSvgSize { width: width.max(1.0), height: height.max(1.0) };
        let region = [offset_x + x / scale, offset_y + y / scale, width / scale, height / scale];
        let root = rewrite_svg_root_tag(root, size, Some(region))?;
        let result = format!("{}{}{}", &svg[..start], root, &svg[end..]);
        let key = format!("tile-{:x}-{:x}-{:x}-{:x}-{:x}.svg",
            x.to_bits(), y.to_bits(), width.to_bits(), height.to_bits(), scale.to_bits());
        Ok(crate::components::document_image::GeneratedSvg {
            path: self.image.path.with_extension(key), svg: result.into(),
        })
    }
}

/// Opening fence metadata for a Mermaid fenced code block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MermaidFence {
    /// Fence marker, either backtick or tilde.
    pub(crate) marker: char,
    /// Opening fence run length.
    pub(crate) len: usize,
}

/// Parsed Mermaid source preserved from Markdown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MermaidSource {
    /// Full Markdown source, including the opening and closing fences.
    pub(crate) raw: String,
    /// Mermaid diagram source between the fences.
    pub(crate) body: String,
    /// The full info string after the opening fence.
    pub(crate) info: String,
}

/// Result of rendering a Mermaid diagram into an SVG cache file.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MermaidSvgRender {
    pub(crate) image: crate::components::document_image::GeneratedSvg,
    pub(crate) intrinsic: MermaidSvgSize,
    /// Concrete display width encoded into the cached SVG.
    pub(crate) display_width: f32,
    /// Concrete display height encoded into the cached SVG.
    pub(crate) display_height: f32,
    /// Scale applied to the renderer's intrinsic SVG size for editor display.
    pub(crate) display_scale: f32,
}

/// Concrete dimensions encoded into a display SVG.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MermaidSvgSize {
    pub(crate) width: f32,
    pub(crate) height: f32,
}

/// Returns true when a fenced code info string declares Mermaid content.
pub(crate) fn is_mermaid_info_string(info: Option<&str>) -> bool {
    info.and_then(|info| info.split_whitespace().next())
        .is_some_and(|first| {
            first.eq_ignore_ascii_case("mermaid") || first.eq_ignore_ascii_case("mmd")
        })
}

/// Parse a line as a Mermaid opening fence.
pub(crate) fn parse_mermaid_fence_start(line: &str) -> Option<MermaidFence> {
    let trimmed = BlockKind::strip_code_fence_indent(line)?.trim_end();
    let marker = trimmed.chars().next()?;
    if marker != '`' && marker != '~' {
        return None;
    }

    let len = trimmed.chars().take_while(|ch| *ch == marker).count();
    if len < 3 {
        return None;
    }

    let info = trimmed[marker.len_utf8() * len..].trim();
    if marker == '`' && info.contains('`') {
        return None;
    }

    is_mermaid_info_string((!info.is_empty()).then_some(info))
        .then_some(MermaidFence { marker, len })
}

/// Returns true when `line` closes the given Mermaid fence.
pub(crate) fn is_mermaid_closing_fence(line: &str, fence: MermaidFence) -> bool {
    BlockKind::closes_code_fence(line, fence.marker, fence.len)
}

/// Parse raw fenced Markdown into the Mermaid diagram source it contains.
pub(crate) fn parse_mermaid_fence_source(raw: &str) -> Option<MermaidSource> {
    let raw = raw.trim_matches('\n').to_string();
    let lines = raw.split('\n').collect::<Vec<_>>();
    if lines.len() < 2 {
        return None;
    }

    let opening = BlockKind::strip_code_fence_indent(lines[0])?.trim_end();
    let fence = parse_mermaid_fence_start(opening)?;
    let info = opening[fence.marker.len_utf8() * fence.len..]
        .trim()
        .to_string();
    if !is_mermaid_closing_fence(lines.last()?, fence) {
        return None;
    }

    let body = lines[1..lines.len() - 1].join("\n");
    Some(MermaidSource { raw, body, info })
}

/// Render Mermaid source into a cached SVG sized for editor display.
pub(crate) fn render_mermaid_svg_for_display(
    source: &MermaidSource,
    available_width: f32,
) -> anyhow::Result<MermaidSvgRender> {
    render_mermaid_svg_for_display_with(source, available_width, render_mermaid_raw)
}

pub(crate) fn render_mermaid_svg_for_theme(source: &MermaidSource, available_width: f32, dark: bool) -> anyhow::Result<MermaidSvgRender> {
    if !dark { return render_mermaid_svg_for_display(source, available_width); }
    let key = format!("{}-dark", mermaid_cache_key(&source.body));
    render_mermaid_display_cached(source, available_width, render_mermaid_dark_raw, &key)
}

fn render_mermaid_svg_for_display_with(
    source: &MermaidSource,
    available_width: f32,
    renderer: MermaidRenderer,
) -> anyhow::Result<MermaidSvgRender> {
    let base_key = mermaid_cache_key(&source.body);
    render_mermaid_display_cached(source, available_width, renderer, &base_key)
}

fn render_mermaid_display_cached(source: &MermaidSource, available_width: f32, renderer: MermaidRenderer, base_key: &str) -> anyhow::Result<MermaidSvgRender> {
    if let Some(rendered) = memory_cached_render(base_key, available_width) {
        return Ok(rendered);
    }

    let base_path = mermaid_base_cache_path(base_key)?;
    let base_svg = render_mermaid_to_svg_cached_with(&source.body, &base_path, renderer)?;
    let intrinsic = svg_intrinsic_size(&base_svg)?;
    if let Some(mut cache) = lock_memory_cache() {
        cache.remember_intrinsic(base_key, intrinsic);
    }
    let scale = mermaid_display_scale(intrinsic.width, intrinsic.height, available_width);

    let display_key = display_cache_key(base_key, scale);
    let display_path = mermaid_display_cache_path(&display_key)?;
    if let Some(svg) = read_svg_cache(&display_path) {
        let (start, end) = svg_root_tag_range(&svg)?;
        let size = svg_root_explicit_size(&svg[start..end])?;
        let rendered = MermaidSvgRender {
            intrinsic,
            image: crate::components::document_image::GeneratedSvg { path: display_path, svg: svg.into() },
            display_width: size.width,
            display_height: size.height,
            display_scale: scale,
        };
        remember_render(&display_key, &rendered);
        return Ok(rendered);
    }

    let (svg, size) = scale_mermaid_svg_for_display(&base_svg, scale)?;
    write_svg_cache(&display_path, &svg)?;
    let rendered = MermaidSvgRender {
        intrinsic,
        image: crate::components::document_image::GeneratedSvg { path: display_path, svg: svg.into() },
        display_width: size.width,
        display_height: size.height,
        display_scale: scale,
    };
    remember_render(&display_key, &rendered);
    Ok(rendered)
}

/// Render a Mermaid diagram body into cached SVG text.
pub(crate) fn render_mermaid_to_svg(source: &str) -> anyhow::Result<String> {
    let key = mermaid_cache_key(source);
    let path = mermaid_base_cache_path(&key)?;
    render_mermaid_to_svg_cached_with(source, &path, render_mermaid_raw)
}

pub(crate) fn render_mermaid_to_svg_for_theme(source: &str, dark: bool) -> anyhow::Result<String> {
    if !dark { return render_mermaid_to_svg(source); }
    let path = mermaid_base_cache_path(&format!("{}-dark", mermaid_cache_key(source)))?;
    render_mermaid_to_svg_cached_with(source, &path, render_mermaid_dark_raw)
}

type MermaidRenderer = fn(&str) -> anyhow::Result<String>;

fn render_mermaid_to_svg_cached_with(
    source: &str,
    path: &Path,
    renderer: MermaidRenderer,
) -> anyhow::Result<String> {
    if let Some(svg) = read_svg_cache(path) {
        return Ok(svg);
    }

    // 正文宽度和预览宽度可以不同，但各自缩放前使用同一份基础布局。
    type LayoutLocks = HashMap<PathBuf, std::sync::Weak<Mutex<()>>>;
    static IN_FLIGHT: OnceLock<Mutex<LayoutLocks>> = OnceLock::new();
    let lock = {
        let mut locks = IN_FLIGHT.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner());
        locks.retain(|_, weak| weak.strong_count() > 0);
        let entry = locks.entry(path.to_owned()).or_default();
        entry.upgrade().unwrap_or_else(|| {
            let lock = std::sync::Arc::new(Mutex::new(()));
            *entry = std::sync::Arc::downgrade(&lock);
            lock
        })
    };
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(svg) = read_svg_cache(path) {
        return Ok(svg);
    }
    let svg = renderer(source)?;
    write_svg_cache(path, &svg)?;
    Ok(svg)
}

fn render_mermaid_raw(source: &str) -> anyhow::Result<String> {
    render_mermaid_with_theme(source, false)
}

fn render_mermaid_dark_raw(source: &str) -> anyhow::Result<String> {
    render_mermaid_with_theme(source, true)
}

#[cfg(test)]
pub(crate) fn audit_mermaid_raw_calls() -> usize {
    RAW_CALLS.get()
}

#[cfg(test)]
thread_local! {
    static RAW_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn render_mermaid_with_theme(source: &str, dark: bool) -> anyhow::Result<String> {
    #[cfg(test)]
    RAW_CALLS.set(RAW_CALLS.get() + 1);
    if !looks_like_supported_mermaid_source(source) {
        return Err(anyhow::anyhow!("unsupported Mermaid diagram"));
    }
    // 作者常给 classDef/style 配浅色填充却漏掉 color；深色主题的白字会直接
    // 变成浅底白字。按填充亮度补一个对比文字色，主题只提供其余默认值。
    let source = ensure_authored_fill_text_contrast(source);
    let config = MermaidConfig::from_value(serde_json::json!({
        "layout": "dagre",
        "theme": if dark { "dark" } else { "default" },
        "look": "classic",
        "htmlLabels": false,
        // resvg 按首个可用字体选主字体，Arial 在前会让中文落入任意缺字回退。
        "fontFamily": "PingFang SC, Microsoft YaHei, Arial, sans-serif",
        "themeVariables": { "fontSize": format!("{MERMAID_FONT_SIZE}px") },
        "flowchart": { "useMaxWidth": false, "wrappingWidth": 240, "minNodeWidth": 0 }
    }));
    let renderer = Renderer::new().with_engine(Engine::new().with_site_config(config));
    // GPUI 的 resvg 不绘制 foreignObject；用户配置启用 HTML 标签时也要保留 SVG 文本。
    let request = SvgRequest {
        pipeline: Some(SvgPipeline::resvg_safe()),
        ..Default::default()
    };
    let output = renderer.render(RenderRequest::svg(&source, OperationControl::new(), request))?;
    let RenderOutput::Svg(Some(svg)) = output else {
        return Err(anyhow!("Mermaid renderer produced no diagram"));
    };
    Ok(svg.into_parts().0)
}

const AUTHORED_DARK_TEXT: &str = "#1f2328";
const AUTHORED_LIGHT_TEXT: &str = "#f0f6fc";

fn ensure_authored_fill_text_contrast(source: &str) -> String {
    let mut output = String::with_capacity(source.len() + 32);
    for line in source.lines() {
        match rewritten_style_line(line) {
            Some(rewritten) => output.push_str(&rewritten),
            None => output.push_str(line),
        }
        output.push('\n');
    }
    output
}

fn rewritten_style_line(line: &str) -> Option<String> {
    let trimmed = line.trim_start();
    let indent = &line[..line.len() - trimmed.len()];
    for keyword in ["classDef ", "style "] {
        if let Some(rest) = trimmed.strip_prefix(keyword)
            && let Some(styles) = styles_with_contrast_text(rest)
        {
            return Some(format!("{indent}{keyword}{styles}"));
        }
    }
    None
}

/// `rest` 形如 `name fill:#fff8e1,stroke:#f9a825`；只补 `color`，不动作者
/// 已经写明的颜色，也不猜非十六进制/非 rgb 的填充。
fn styles_with_contrast_text(rest: &str) -> Option<String> {
    let split = rest.find(char::is_whitespace)?;
    let (target, styles) = rest.split_at(split);
    let styles = styles.trim_start();
    if styles.is_empty() {
        return None;
    }
    let mut fill = None;
    for part in styles.split(',') {
        let Some((key, value)) = part.split_once(':') else {
            continue;
        };
        let key = key.trim();
        if key.eq_ignore_ascii_case("color") {
            return None;
        }
        if key.eq_ignore_ascii_case("fill") {
            fill = Some(value.trim());
        }
    }
    let text = if relative_luminance(fill?)? >= 0.179 {
        AUTHORED_DARK_TEXT
    } else {
        AUTHORED_LIGHT_TEXT
    };
    Some(format!("{target} {styles},color:{text}"))
}

fn relative_luminance(value: &str) -> Option<f32> {
    let value = value.trim();
    let (r, g, b) = if let Some(hex) = value.strip_prefix('#') {
        let component = |part: Option<&str>| -> Option<f32> {
            let part = part?;
            let channel = if part.len() == 1 {
                u8::from_str_radix(part, 16).ok().map(|v| f32::from(v) * 17.0)?
            } else {
                f32::from(u8::from_str_radix(part, 16).ok()?)
            };
            Some(channel / 255.0)
        };
        match hex.len() {
            3 => (
                component(hex.get(0..1))?,
                component(hex.get(1..2))?,
                component(hex.get(2..3))?,
            ),
            6 | 8 => (
                component(hex.get(0..2))?,
                component(hex.get(2..4))?,
                component(hex.get(4..6))?,
            ),
            _ => return None,
        }
    } else {
        let inner = value.strip_prefix("rgb(")?.strip_suffix(')')?;
        let mut parts = inner.split(',').map(|part| part.trim().parse::<f32>().ok());
        (
            parts.next()?? / 255.0,
            parts.next()?? / 255.0,
            parts.next()?? / 255.0,
        )
    };
    let channel = |value: f32| {
        if value <= 0.03928 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    Some(0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b))
}

/// SVG 缓存键的格式版本串：渲染器/键口径升级后旧档自然失效。
const MERMAID_SVG_CACHE_VERSION: &str = "mermaid-svg-v4";

/// Stable cache key for Mermaid content.
pub(crate) fn mermaid_cache_key(source: &str) -> String {
    let mut hasher = DefaultHasher::new();
    source.hash(&mut hasher);
    format!("{MERMAID_SVG_CACHE_VERSION}-{:016x}", hasher.finish())
}

/// Stable cache key for editor display SVG content and scale.
///
/// scale 是随窗口宽度连续变化的量：按 0.001 分档后进键，拖宽度不再一个
/// 像素一个新键（缓存目录按「每张图 × 每种宽度」膨胀）。
#[cfg(test)]
fn mermaid_display_cache_key(source: &str, scale: f32) -> String {
    display_cache_key(&mermaid_cache_key(source), scale)
}

fn display_cache_key(base_key: &str, scale: f32) -> String {
    let bucketed = ((scale * 1000.0).round() as i64).to_string();
    let mut hasher = DefaultHasher::new();
    base_key.hash(&mut hasher);
    bucketed.hash(&mut hasher);
    format!("{MERMAID_SVG_CACHE_VERSION}-{:016x}", hasher.finish())
}

#[cfg(test)]
thread_local! {
    // 并行的其他测试也会读取 SVG，计数不能跨线程汇总。
    static TEST_CACHE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn note_cache_read() {
    TEST_CACHE_READS.with(|reads| reads.set(reads.get() + 1));
}

/// 读 SVG 缓存：缺失或读不出按未命中；半截文件（无闭合 `</svg>`，断电/
/// 并发写的产物）同样算未命中，下一次重渲染自愈。base 与 display 共用。
fn read_svg_cache(path: &Path) -> Option<String> {
    #[cfg(test)]
    note_cache_read();
    let svg = fs::read_to_string(path).ok()?;
    svg.contains("</svg>").then_some(svg)
}

/// 写 SVG 缓存：同目录 `<name>.<pid>.tmp` + rename，半截文件不会顶掉
/// 好档。base 与 display 共用。
fn write_svg_cache(path: &Path, svg: &str) -> anyhow::Result<()> {
    super::svg_cache::write(path, svg, super::svg_cache::MERMAID_LAYER)
}

/// gpui 的 img 管线把 SVG 按双倍过采样栅格化，单边超过 8192 设备像素时会在
/// `svg_renderer.rs:rasterize_tree` 里静默钳小位图、再由 GPU 拉伸回显示尺寸，
/// 大图文字发虚（issue #12：656×11234.8 的图被钳成 478×8192 后放大 2.74 倍）。
/// 显示尺寸乘 2 必须留在这条预算内，常量与 vendor gpui 的
/// `SMOOTH_SVG_SCALE_FACTOR` × `MAX_SIZE` 对齐。
const MERMAID_RASTER_MAX_DEVICE_PX: f32 = 8192.0;
const MERMAID_SVG_OVERSAMPLE: f32 = 2.0;

/// Display scale used by the editor for rendered Mermaid diagrams. The scale
/// also keeps the doubled oversample raster within the device-pixel budget,
/// so the binding constraint is the longer intrinsic side.
pub(crate) fn mermaid_display_scale(
    intrinsic_width: f32,
    intrinsic_height: f32,
    available_width: f32,
) -> f32 {
    let raster_budget = MERMAID_RASTER_MAX_DEVICE_PX / MERMAID_SVG_OVERSAMPLE;
    let width_fit = available_width.max(1.0) / intrinsic_width.max(1.0);
    let raster_fit = raster_budget / intrinsic_width.max(1.0).max(intrinsic_height.max(1.0));
    width_fit.min(raster_fit).min(1.0)
}

/// Rewrites the root SVG element so GPUI sees the intended intrinsic size.
pub(crate) fn scale_mermaid_svg_for_display(
    svg: &str,
    scale: f32,
) -> anyhow::Result<(String, MermaidSvgSize)> {
    let scale = scale.max(f32::MIN_POSITIVE);
    let (start, end) = svg_root_tag_range(svg)?;
    let root_tag = &svg[start..end];
    let base_size = svg_root_size(root_tag)?;
    let size = MermaidSvgSize {
        width: (base_size.width * scale).max(1.0),
        height: (base_size.height * scale).max(1.0),
    };
    let rewritten_root = rewrite_svg_root_tag(root_tag, size, None)?;
    let mut rewritten = String::with_capacity(svg.len() + 48);
    rewritten.push_str(&svg[..start]);
    rewritten.push_str(&rewritten_root);
    rewritten.push_str(&svg[end..]);
    Ok((rewritten, size))
}

pub(crate) fn svg_intrinsic_size(svg: &str) -> anyhow::Result<MermaidSvgSize> {
    let (start, end) = svg_root_tag_range(svg)?;
    svg_root_size(&svg[start..end])
}

fn svg_root_tag_range(svg: &str) -> anyhow::Result<(usize, usize)> {
    let start = svg
        .find("<svg")
        .ok_or_else(|| anyhow!("Mermaid renderer output did not contain an SVG root"))?;
    let bytes = svg.as_bytes();
    let mut quote = None;
    let mut index = start;
    while index < bytes.len() {
        let byte = bytes[index];
        if let Some(active_quote) = quote {
            if byte == active_quote {
                quote = None;
            }
        } else if byte == b'"' || byte == b'\'' {
            quote = Some(byte);
        } else if byte == b'>' {
            return Ok((start, index + 1));
        }
        index += 1;
    }
    Err(anyhow!(
        "Mermaid renderer output had an unterminated SVG root tag"
    ))
}

fn svg_root_size(root_tag: &str) -> anyhow::Result<MermaidSvgSize> {
    if let Some(view_box) = svg_root_attr(root_tag, "viewBox")
        && let Some(size) = parse_view_box_size(&view_box)
    {
        return Ok(size);
    }

    svg_root_explicit_size(root_tag)
}

fn svg_root_explicit_size(root_tag: &str) -> anyhow::Result<MermaidSvgSize> {
    let width = svg_root_attr(root_tag, "width")
        .and_then(|value| parse_svg_length(&value))
        .ok_or_else(|| anyhow!("Mermaid SVG root did not expose a usable width"))?;
    let height = svg_root_attr(root_tag, "height")
        .and_then(|value| parse_svg_length(&value))
        .ok_or_else(|| anyhow!("Mermaid SVG root did not expose a usable height"))?;
    Ok(MermaidSvgSize { width, height })
}

fn parse_view_box_size(view_box: &str) -> Option<MermaidSvgSize> {
    let [_, _, width, height] = parse_view_box(view_box)?;
    Some(MermaidSvgSize { width, height })
}

fn parse_view_box(view_box: &str) -> Option<[f32; 4]> {
    let values = view_box
        .split(|ch: char| ch.is_ascii_whitespace() || ch == ',')
        .filter(|part| !part.is_empty())
        .map(str::parse::<f32>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let values: [f32; 4] = values.try_into().ok()?;
    (values.iter().all(|v| v.is_finite()) && values[2] > 0.0 && values[3] > 0.0).then_some(values)
}

fn parse_svg_length(value: &str) -> Option<f32> {
    let value = value.trim();
    let end = value
        .char_indices()
        .take_while(|(_, ch)| ch.is_ascii_digit() || matches!(ch, '.' | '-' | '+' | 'e' | 'E'))
        .map(|(index, ch)| index + ch.len_utf8())
        .last()?;
    let parsed = value[..end].parse::<f32>().ok()?;
    (parsed.is_finite() && parsed > 0.0).then_some(parsed)
}

fn svg_root_attr(root_tag: &str, attr_name: &str) -> Option<String> {
    svg_root_attrs(root_tag)
        .into_iter()
        .find(|attr| attr.name.eq_ignore_ascii_case(attr_name))
        .and_then(|attr| attr.value)
}

fn rewrite_svg_root_tag(root_tag: &str, size: MermaidSvgSize, region: Option<[f32; 4]>) -> anyhow::Result<String> {
    let attrs = svg_root_attrs(root_tag)
        .into_iter()
        .filter(|attr| {
            !(region.is_some() && attr.name.eq_ignore_ascii_case("viewBox")) && !["width", "height", "style"]
                .iter()
                .any(|name| attr.name.eq_ignore_ascii_case(name))
        })
        .map(|attr| attr.raw)
        .collect::<Vec<_>>();

    let mut rewritten = String::from("<svg");
    for attr in attrs {
        rewritten.push(' ');
        rewritten.push_str(attr.trim());
    }
    if let Some([x, y, width, height]) = region {
        rewritten.push_str(&format!(" viewBox=\"{x} {y} {width} {height}\""));
    }
    rewritten.push_str(&format!(
        " width=\"{:.3}\" height=\"{:.3}\">",
        size.width, size.height
    ));
    Ok(rewritten)
}

#[derive(Debug)]
struct SvgRootAttr {
    name: String,
    value: Option<String>,
    raw: String,
}

fn svg_root_attrs(root_tag: &str) -> Vec<SvgRootAttr> {
    let Some(mut index) = root_tag.find("<svg").map(|index| index + "<svg".len()) else {
        return Vec::new();
    };
    let end = root_tag.rfind('>').unwrap_or(root_tag.len());
    let bytes = root_tag.as_bytes();
    let mut attrs = Vec::new();

    while index < end {
        while index < end && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index >= end || bytes[index] == b'/' {
            break;
        }

        let attr_start = index;
        while index < end
            && !bytes[index].is_ascii_whitespace()
            && bytes[index] != b'='
            && bytes[index] != b'/'
        {
            index += 1;
        }
        let name = root_tag[attr_start..index].to_string();
        if name.is_empty() {
            break;
        }

        while index < end && bytes[index].is_ascii_whitespace() {
            index += 1;
        }

        let mut value = None;
        if index < end && bytes[index] == b'=' {
            index += 1;
            while index < end && bytes[index].is_ascii_whitespace() {
                index += 1;
            }

            if index < end && (bytes[index] == b'"' || bytes[index] == b'\'') {
                let quote = bytes[index];
                index += 1;
                let value_start = index;
                while index < end && bytes[index] != quote {
                    index += 1;
                }
                value = Some(root_tag[value_start..index].to_string());
                if index < end {
                    index += 1;
                }
            } else {
                let value_start = index;
                while index < end && !bytes[index].is_ascii_whitespace() && bytes[index] != b'/' {
                    index += 1;
                }
                value = Some(root_tag[value_start..index].to_string());
            }
        }

        let raw = root_tag[attr_start..index].trim().to_string();
        attrs.push(SvgRootAttr { name, value, raw });
    }

    attrs
}

fn mermaid_cache_dir() -> anyhow::Result<PathBuf> {
    let dir = super::svg_cache::root().join("mermaid-svg");
    fs::create_dir_all(&dir)
        .with_context(|| format!("failed to create Mermaid SVG cache '{}'", dir.display()))?;
    static STARTUP: std::sync::Once = std::sync::Once::new();
    STARTUP.call_once(|| {
        for layer in ["base", "display"] {
            super::svg_cache::schedule(&dir.join(layer), super::svg_cache::MERMAID_LAYER);
        }
    });
    Ok(dir)
}

fn mermaid_base_cache_path(key: &str) -> anyhow::Result<PathBuf> {
    mermaid_cache_file_path("base", key)
}

fn mermaid_display_cache_path(key: &str) -> anyhow::Result<PathBuf> {
    mermaid_cache_file_path("display", key)
}

fn mermaid_cache_file_path(kind: &str, key: &str) -> anyhow::Result<PathBuf> {
    let dir = mermaid_cache_dir()?.join(kind);
    fs::create_dir_all(&dir).with_context(|| {
        format!(
            "failed to create Mermaid {kind} SVG cache '{}'",
            dir.display()
        )
    })?;
    Ok(dir.join(format!("{key}.svg")))
}

fn looks_like_supported_mermaid_source(source: &str) -> bool {
    let mut in_frontmatter = false;
    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == "---" {
            in_frontmatter = !in_frontmatter;
            continue;
        }
        if in_frontmatter || trimmed.starts_with("%%") {
            continue;
        }

        let lower = trimmed.to_ascii_lowercase();
        return [
            "sequencediagram",
            "classdiagram",
            "statediagram",
            "erdiagram",
            "pie",
            "mindmap",
            "journey",
            "timeline",
            "gantt",
            "requirementdiagram",
            "gitgraph",
            "c4",
            "sankey",
            "quadrantchart",
            "zenuml",
            "block",
            "packet",
            "kanban",
            "architecture",
            "radar",
            "treemap",
            "xychart",
            "flowchart",
            "graph",
        ]
        .iter()
        .any(|prefix| lower.starts_with(prefix));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    static TEST_RENDERER_CALLS: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();

    #[test]
    fn replacing_an_intrinsic_size_keeps_other_diagrams_in_a_full_cache() {
        let mut cache = MermaidSvgMemoryCache::default();
        let size = MermaidSvgSize {
            width: 32.0,
            height: 16.0,
        };
        for key in 0..MERMAID_MEMORY_CACHE_LIMIT {
            cache.remember_intrinsic(&key.to_string(), size);
        }
        // 同一张图按新宽度生成显示文件时，其他图仍应命中内存。
        cache.remember_intrinsic("0", size);
        assert_eq!(cache.intrinsic.len(), MERMAID_MEMORY_CACHE_LIMIT);
        cache.remember_intrinsic("新图", size);
        assert!(cache.intrinsic.len() <= MERMAID_MEMORY_CACHE_LIMIT);
        assert_eq!(cache.intrinsic.get("新图"), Some(&size));
    }

    #[test]
    fn audit_mer02_continuous_writes_bound_both_svg_directories() {
        let root = std::env::temp_dir().join(format!("velora-diagrams-{}", uuid::Uuid::new_v4()));
        let dirs = [root.join("base"), root.join("display")];
        for dir in &dirs { std::fs::create_dir_all(dir).unwrap(); }
        std::thread::scope(|scope| {
            for dir in &dirs {
                scope.spawn(|| {
                    for key in 0..264 {
                        write_svg_cache(&dir.join(format!("{key}.svg")), "<svg></svg>").unwrap();
                    }
                });
            }
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let counts = loop {
            let counts = dirs.each_ref().map(|dir| std::fs::read_dir(dir).unwrap().count());
            if counts.iter().all(|count| *count <= 256) || std::time::Instant::now() >= deadline {
                break counts;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(counts, [256; 2], "图表两层缓存仍占用 {counts:?} 个文件");
    }

    #[test]
    fn themed_mermaid_uses_distinct_svg_and_cache_entries() {
        let raw = format!("```mermaid\nflowchart LR\n A[Theme {}] --> B[Result]\n```", uuid::Uuid::new_v4());
        let source = parse_mermaid_fence_source(&raw).unwrap();
        let light = render_mermaid_svg_for_theme(&source, 600.0, false).unwrap();
        let dark = render_mermaid_svg_for_theme(&source, 600.0, true).unwrap();
        assert_ne!(light.image.path, dark.image.path, "主题必须进入 SVG 缓存键");
        assert_ne!(light.image.svg, dark.image.svg, "深色图表必须由相应的渲染主题生成");
    }

    #[test]
    fn authored_mermaid_theme_remains_authoritative() {
        let raw = format!("```mermaid\n%%{{init: {{\"theme\": \"dark\"}}}}%%\nflowchart LR\n A[Authored {}] --> B[Result]\n```", uuid::Uuid::new_v4());
        let source = parse_mermaid_fence_source(&raw).unwrap();
        let light = render_mermaid_svg_for_theme(&source, 600.0, false).unwrap();
        let dark = render_mermaid_svg_for_theme(&source, 600.0, true).unwrap();
        assert_eq!(light.image.svg, dark.image.svg, "应用外观只提供默认值，不能覆盖图表自身的主题");
    }

    fn test_renderer(source: &str) -> anyhow::Result<String> {
        let calls = TEST_RENDERER_CALLS.get_or_init(|| Mutex::new(HashMap::new()));
        let mut calls = calls.lock().expect("renderer calls mutex poisoned");
        *calls.entry(source.to_string()).or_default() += 1;
        drop(calls);
        render_mermaid_raw(source)
    }

    fn reset_renderer_calls(source: &str) {
        let calls = TEST_RENDERER_CALLS.get_or_init(|| Mutex::new(HashMap::new()));
        calls
            .lock()
            .expect("renderer calls mutex poisoned")
            .remove(source);
    }

    fn renderer_calls(source: &str) -> usize {
        let calls = TEST_RENDERER_CALLS.get_or_init(|| Mutex::new(HashMap::new()));
        calls
            .lock()
            .expect("renderer calls mutex poisoned")
            .get(source)
            .copied()
            .unwrap_or(0)
    }

    fn unique_mermaid_source(label: &str) -> MermaidSource {
        MermaidSource {
            raw: format!("```mermaid\nflowchart LR\nA[{}] --> B\n```", label),
            body: format!("flowchart LR\nA[{}] --> B", label),
            info: "mermaid".to_string(),
        }
    }

    fn remove_cache_file(path: &Path) {
        if path.exists() {
            fs::remove_file(path).expect("remove cache file");
        }
    }

    #[test]
    fn detects_mermaid_info_string() {
        assert!(is_mermaid_info_string(Some("mermaid")));
        assert!(is_mermaid_info_string(Some("MMD title")));
        assert!(!is_mermaid_info_string(Some("rust")));
        assert!(!is_mermaid_info_string(None));
    }

    #[test]
    fn parses_backtick_mermaid_fence() {
        let parsed = parse_mermaid_fence_source("```mermaid\nflowchart LR\nA --> B\n```")
            .expect("mermaid fence");
        assert_eq!(parsed.info, "mermaid");
        assert_eq!(parsed.body, "flowchart LR\nA --> B");
    }

    #[test]
    fn parses_tilde_mmd_fence() {
        let parsed = parse_mermaid_fence_source("~~~MMD\nflowchart LR\nA --> B\n~~~")
            .expect("mermaid fence");
        assert_eq!(parsed.info, "MMD");
        assert_eq!(parsed.body, "flowchart LR\nA --> B");
    }

    #[test]
    fn rejects_unclosed_mermaid_fence() {
        assert!(parse_mermaid_fence_source("```mermaid\nflowchart LR").is_none());
    }

    #[test]
    fn cache_key_changes_with_source() {
        assert_ne!(
            mermaid_cache_key("flowchart LR\nA --> B"),
            mermaid_cache_key("flowchart LR\nA --> C")
        );
    }

    #[test]
    fn display_scale_keeps_small_diagrams_at_natural_size() {
        assert_eq!(mermaid_display_scale(240.0, 60.0, 720.0), 1.0);
        assert_eq!(mermaid_display_scale(260.0, 60.0, 720.0), 1.0);
    }

    #[test]
    fn display_scale_fits_wide_diagrams_to_the_text_column() {
        for width in [1400.0, 14000.0] {
            let scale = mermaid_display_scale(width, 400.0, 720.0);
            assert!(width * scale <= 720.001, "图表应适配正文列宽：{scale}");
        }
    }

    /// 显示尺寸乘 gpui img 管线的双倍过采样后不得超过 8192 设备像素的栅格预算，
    /// 否则 rasterize_tree 会静默钳小位图、再由 GPU 拉伸回显示尺寸，文字发虚
    /// （issue #12 实测：656×11234.8 的图被钳成 478×8192 后放大约 2.74 倍）。
    #[test]
    fn display_scale_caps_diagrams_within_the_svg_raster_budget() {
        let raster_budget = 8192.0 / 2.0;
        // issue #12 的实测固有尺寸：高 11234.8，远超预算。
        let scale = mermaid_display_scale(656.08, 11234.8, 720.0);
        assert!(
            11234.8 * scale <= raster_budget,
            "显示高度乘双倍过采样不得超过栅格预算：scale {scale}"
        );
        // 预算约束的是最长边：超宽的图同样受限，即便列宽装得下。
        let wide = mermaid_display_scale(12000.0, 600.0, 20000.0);
        assert!(
            12000.0 * wide <= raster_budget,
            "显示宽度乘双倍过采样同样不得超过栅格预算：scale {wide}"
        );
    }

    #[test]
    fn display_cache_key_changes_with_scale() {
        let source = "flowchart LR\nA --> B";
        assert_ne!(
            mermaid_display_cache_key(source, 1.0),
            mermaid_display_cache_key(source, 2.0)
        );
    }

    #[test]
    fn display_svg_scaling_rewrites_root_dimensions() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50" viewBox="0 0 100 50"><rect width="100" height="50"/></svg>"#;
        let (scaled, size) = scale_mermaid_svg_for_display(svg, 2.0).expect("scaled svg");

        assert_eq!(
            size,
            MermaidSvgSize {
                width: 200.0,
                height: 100.0
            }
        );
        assert!(scaled.contains(r#"width="200.000""#));
        assert!(scaled.contains(r#"height="100.000""#));
        assert!(scaled.contains(r#"viewBox="0 0 100 50""#));
    }

    #[test]
    fn display_svg_scaling_removes_responsive_root_attrs() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100%" style="max-width: 240px; aspect-ratio: 2;" viewBox="0 0 120 60"><text>x</text></svg>"#;
        let (scaled, size) = scale_mermaid_svg_for_display(svg, 1.5).expect("scaled svg");

        assert_eq!(
            size,
            MermaidSvgSize {
                width: 180.0,
                height: 90.0
            }
        );
        let root = &scaled[..scaled.find('>').unwrap()];
        assert!(root.contains(r#"width="180.000""#));
        assert!(root.contains(r#"height="90.000""#));
        assert!(!root.contains("100%"));
        assert!(!root.contains("max-width"));
        assert!(!root.contains("style="));
    }

    #[test]
    fn renders_basic_flowchart_svg() {
        let svg = render_mermaid_to_svg("flowchart LR\nA --> B").expect("svg");
        assert!(svg.contains("<svg"));
        assert!(svg.contains("</svg>"));
    }

    #[test]
    fn renders_reported_flowchart_with_endpoint_reentry_without_panicking() {
        let source = reported_complex_flowchart();
        // 绕过缓存，防止已有 SVG 掩盖调试构建中回环连线触发的布局断言。
        let rendered = std::panic::catch_unwind(|| render_mermaid_raw(&source.body));
        assert!(rendered.is_ok(), "打开报修图表时渲染器不应 panic");
        let svg = rendered
            .expect("渲染器未 panic")
            .expect("报修图表应生成 SVG");
        assert!(svg.contains("<svg"));
        assert!(svg.contains("</svg>"));
        let size = svg_intrinsic_size(&svg).expect("有效 SVG 尺寸");
        assert!(size.width > 0.0 && size.height > 0.0);
    }

    fn reported_complex_flowchart() -> MermaidSource {
        let raw = include_str!("../../../fixtures/mermaid/reported-complex-flowchart.md");
        parse_mermaid_fence_source(raw).expect("回环流程图的 Mermaid 围栏")
    }

    #[test]
    fn reported_flowchart_keeps_a_compact_portrait_layout() {
        let source = reported_complex_flowchart();
        let svg = render_mermaid_raw(&source.body).expect("报修图表应生成 SVG");
        let size = svg_intrinsic_size(&svg).expect("有效 SVG 尺寸");
        assert!(
            size.height <= size.width,
            "报修图表应紧凑展示主干与回线，不能拉成长条：{size:?}"
        );
    }

    #[test]
    fn reported_flowchart_edge_labels_hide_mermaid_quote_delimiters() {
        let source = reported_complex_flowchart();
        let svg = render_mermaid_raw(&source.body).expect("报修图表应生成 SVG");
        let document = roxmltree::Document::parse(&svg).expect("有效 SVG");
        let labels: Vec<_> = document
            .descendants()
            .filter(|node| node.is_text())
            .filter_map(|node| node.text())
            .collect();
        for label in ["文本/表格/代码任务", "工作区里有图", "工作区里有视频"] {
            assert!(
                labels.contains(&label),
                "连线标签应去掉语法引号：{label}，实际：{labels:?}"
            );
        }
    }

    #[test]
    fn reported_flowchart_native_svg_preserves_hierarchy_and_keeps_text_inside_canvas() {
        fn collect_text(group: &usvg::Group, labels: &mut Vec<(String, usvg::Rect)>) {
            for node in group.children() {
                match node {
                    usvg::Node::Group(group) => collect_text(group, labels),
                    usvg::Node::Text(text) => labels.push((
                        text.chunks().iter().map(|chunk| chunk.text()).collect(),
                        text.abs_bounding_box(),
                    )),
                    _ => {}
                }
            }
        }

        let source = reported_complex_flowchart();
        let svg = render_mermaid_raw(&source.body).expect("报修图表应生成 SVG");
        assert!(
            !svg.contains("<foreignObject"),
            "原生显示不能依赖 HTML 标签"
        );
        // 字形和通用字体映射固定，否则 usvg 可能在无匹配字体的 runner 上丢掉文本节点。
        let mut options = usvg::Options::default();
        let database = options.fontdb_mut();
        database.load_font_data(include_bytes!("../../../fixtures/fonts/mermaid-cjk-test.ttf").to_vec());
        database.set_sans_serif_family("Velora Mermaid Test");
        database.set_serif_family("Velora Mermaid Test");
        let tree =
            usvg::Tree::from_str(&svg, &options).expect("GPUI 使用的 SVG 解析器应能读取原图");
        let mut labels = Vec::new();
        collect_text(tree.root(), &mut labels);
        for (label, bounds) in &labels {
            assert!(
                bounds.x() >= -1.0
                    && bounds.y() >= -1.0
                    && bounds.right() <= tree.size().width() + 1.0
                    && bounds.bottom() <= tree.size().height() + 1.0,
                "文字不能超出画布被裁切：{label}，{bounds:?}"
            );
        }
        let top = |label: &str| {
            labels
                .iter()
                .find(|(text, _)| text.starts_with(label))
                .unwrap_or_else(|| panic!("图中缺少文字：{label}"))
                .1
                .y()
        };
        for (parent, child) in [
            ("用户/评测", "dsh 会话"),
            ("dsh 会话", "主模型:"),
            ("主模型:", "回答:"),
            ("主模型:", "read_image"),
            ("read_image", "attachment"),
            ("主模型:", "analyze_video"),
            ("analyze_video", "带时间戳"),
        ] {
            assert!(
                top(parent) < top(child),
                "主干与分支应按 TD 方向排布：{parent} → {child}"
            );
        }
    }

    #[test]
    fn display_render_uses_scaled_intrinsic_size() {
        let source =
            parse_mermaid_fence_source("```mermaid\nflowchart LR\nA --> B\n```").expect("source");
        let rendered = render_mermaid_svg_for_display(&source, 720.0).expect("display svg");

        assert!(rendered.display_width > 1.0);
        assert!(rendered.display_height > 1.0);
        assert!(rendered.display_scale > 0.0 && rendered.display_scale <= 1.0);
        assert!(
            rendered.image
                .svg
                .contains(&format!("width=\"{:.3}\"", rendered.display_width))
        );
        assert!(
            rendered.image
                .svg
                .contains(&format!("height=\"{:.3}\"", rendered.display_height))
        );
        assert!(rendered.image.path.exists());
    }

    #[test]
    fn invalid_mermaid_returns_error() {
        assert!(render_mermaid_to_svg("not a real mermaid diagram ::::").is_err());
    }

    #[test]
    fn concurrent_mermaid_svg_cache_writes_keep_complete_files() {
        let root = std::env::temp_dir().join(format!("velora-mermaid-concurrent-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).expect("建立缓存测试目录");
        let path = root.join("diagram.svg");
        let svg = format!("<svg xmlns=\"http://www.w3.org/2000/svg\"><desc>{}</desc></svg>", "a".repeat(65536));
        let barrier = std::sync::Barrier::new(8);
        let results = std::thread::scope(|scope| {
            let tasks: Vec<_> = (0..8).map(|_| scope.spawn(|| {
                barrier.wait();
                write_svg_cache(&path, &svg)
            })).collect();
            tasks.into_iter().map(|task| task.join().expect("缓存线程完成")).collect::<Vec<_>>()
        });
        assert!(results.iter().all(Result::is_ok), "相同图表的并发渲染不能抢用同一个临时文件：{results:?}");
        assert_eq!(read_svg_cache(&path).as_deref(), Some(svg.as_str()));
        fs::remove_dir_all(root).expect("清理缓存测试目录");
    }

    #[test]
    fn mermaid_chinese_labels_use_the_first_available_font_in_the_configured_stack() {
        let svg = render_mermaid_raw("flowchart LR\nA[创建订单] --> B[校验库存]").expect("生成中文图表");
        // runner 不保证安装某种系统字体；合成字库按逆优先级注册，验证顺序来自 SVG 字体栈。
        for (families, expected) in [
            (&["Arial", "Microsoft YaHei", "PingFang SC"][..], "PingFang SC"),
            (&["Arial", "Microsoft YaHei"][..], "Microsoft YaHei"),
            (&["Arial"][..], "Arial"),
        ] {
            let mut options = usvg::Options::default();
            let database = options.fontdb_mut();
            database.load_font_data(include_bytes!("../../../fixtures/fonts/mermaid-cjk-test.ttf").to_vec());
            let fixture_face = database.faces().next().cloned().expect("合成字体可解析");
            database.remove_face(fixture_face.id);
            for family in families {
                let mut face = fixture_face.clone();
                face.id = usvg::fontdb::ID::dummy();
                for (name, _) in &mut face.families {
                    *name = (*family).to_string();
                }
                database.push_face_info(face);
            }
            let selections = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let select_font = usvg::FontResolver::default_font_selector();
            options.font_resolver.select_font = Box::new({
                let selections = selections.clone();
                move |font, database| {
                    let selected = select_font(font, database);
                    let face = selected.and_then(|id| database.face(id)).expect("配置字体可解析");
                    assert!(face.families.iter().any(|(family, _)| family == expected),
                        "应优先使用可用的配置字体 {expected}，实际：{:?}", face.families);
                    selections.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    selected
                }
            });
            options.font_resolver.select_fallback = Box::new(|character, _, _| {
                panic!("合成字库应覆盖测试文本，不应触发缺字回退：{character}");
            });
            usvg::Tree::from_str(&svg, &options).expect("原生文字解析");
            assert!(selections.load(std::sync::atomic::Ordering::Relaxed) > 0, "必须实际解析图中文字的字体");
        }
    }

    #[test]
    fn mermaid_renderer_preserves_labels_across_diagram_families() {
        for (source, label) in [
            ("sequenceDiagram\nAlice->>Bob: hello", "hello"),
            ("classDiagram\nAnimal <|-- Dog", "Dog"),
            ("stateDiagram-v2\n[*] --> Idle\nIdle --> Done", "Idle"),
            ("pie\n\"Cats\" : 2\n\"Dogs\" : 3", "Cats"),
            ("mindmap\nroot((Root))\n  Branch", "Branch"),
            ("flowchart LR\nsubgraph Outer\nA[输入] --> B[输出]\nend", "输入"),
        ] {
            let svg = render_mermaid_raw(source).expect("既有图表类型应继续渲染");
            let document = roxmltree::Document::parse(&svg).expect("有效 SVG");
            assert!(document.descendants().any(|node|
                node.is_text() && node.text().is_some_and(|text| text.contains(label))),
                "图表中缺少标签：{source}");
        }
    }

    fn cache_reads() -> usize {
        TEST_CACHE_READS.with(std::cell::Cell::get)
    }

    fn reset_cache_reads() {
        TEST_CACHE_READS.with(|reads| reads.set(0));
    }

    #[test]
    fn cache_read_probe_is_isolated_between_parallel_render_threads() {
        reset_cache_reads();
        let other_reads = std::thread::spawn(|| {
            super::note_cache_read();
            cache_reads()
        })
        .join()
        .expect("渲染线程正常结束");
        assert_eq!(other_reads, 1, "计数器必须记录所在渲染线程的读盘");
        assert_eq!(cache_reads(), 0, "其他渲染线程不能污染本线程的读盘计数");
    }

    /// 第二次渲染同一条公式/图必须走内存：磁盘缓存命中也要付 `create_dir_all` 加两次
    /// `fs::read_to_string`，而渲染是**每次重绘**都跑的。这条钉住内存缓存别被绕开。
    #[test]
    fn a_second_display_render_does_not_read_the_disk_again() {
        let source = unique_mermaid_source("memory-cache-hit-skips-disk");
        let base_key = mermaid_cache_key(&source.body);
        let base_path = mermaid_base_cache_path(&base_key).expect("base path");
        remove_cache_file(&base_path);
        reset_renderer_calls(&source.body);
        reset_cache_reads();

        let first = render_mermaid_svg_for_display_with(&source, 720.0, test_renderer)
            .expect("first render");
        assert_eq!(renderer_calls(&source.body), 1);
        assert!(
            cache_reads() > 0,
            "第一次渲染一次盘都没读，这条闸门量不到东西"
        );

        reset_cache_reads();
        let second = render_mermaid_svg_for_display_with(&source, 720.0, test_renderer)
            .expect("cached render");
        assert_eq!(second, first, "内存缓存给回来的结果与第一次不一致");
        assert_eq!(
            cache_reads(),
            0,
            "第二次渲染又读了盘：内存缓存没生效"
        );
        assert_eq!(renderer_calls(&source.body), 1);

        remove_cache_file(&first.image.path);
        remove_cache_file(&base_path);
    }

    #[test]
    fn display_cache_hit_does_not_call_renderer_again() {
        let source = unique_mermaid_source("display-cache-hit-does-not-call-renderer-again");
        let base_key = mermaid_cache_key(&source.body);
        let base_path = mermaid_base_cache_path(&base_key).expect("base path");
        remove_cache_file(&base_path);

        reset_renderer_calls(&source.body);
        let first = render_mermaid_svg_for_display_with(&source, 720.0, test_renderer)
            .expect("first render");
        assert_eq!(renderer_calls(&source.body), 1);
        let display_path = first.image.path.clone();

        let second = render_mermaid_svg_for_display_with(&source, 720.0, test_renderer)
            .expect("cached render");
        assert_eq!(renderer_calls(&source.body), 1);
        assert_eq!(second.image.path, display_path);
        assert_eq!(second.display_width, first.display_width);
        assert_eq!(second.display_height, first.display_height);

        remove_cache_file(&display_path);
        remove_cache_file(&base_path);
    }

    #[test]
    fn display_cache_miss_reuses_base_cache() {
        let source = unique_mermaid_source("display-cache-miss-reuses-base-cache");
        let base_key = mermaid_cache_key(&source.body);
        let base_path = mermaid_base_cache_path(&base_key).expect("base path");
        remove_cache_file(&base_path);

        reset_renderer_calls(&source.body);
        let first = render_mermaid_svg_for_display_with(&source, 720.0, test_renderer)
            .expect("first render");
        assert_eq!(renderer_calls(&source.body), 1);
        remove_cache_file(&first.image.path);

        let second = render_mermaid_svg_for_display_with(&source, 720.0, test_renderer)
            .expect("display rebuild");
        assert_eq!(renderer_calls(&source.body), 1);
        assert!(second.image.path.exists());
        assert_eq!(second.display_width, first.display_width);
        assert_eq!(second.display_height, first.display_height);

        // 重新生成显示文件后，同键的旧记录不能提前淘汰新图。
        let key = display_cache_key(&base_key, second.display_scale);
        let entries = lock_memory_cache()
            .unwrap()
            .order
            .iter()
            .filter(|entry| *entry == &key)
            .count();
        assert_eq!(entries, 1);

        remove_cache_file(&second.image.path);
        remove_cache_file(&base_path);
    }

    #[test]
    fn display_scale_change_reuses_base_cache_with_new_display_file() {
        let source = unique_mermaid_source("display-scale-change-reuses-base-cache");
        let base_key = mermaid_cache_key(&source.body);
        let base_path = mermaid_base_cache_path(&base_key).expect("base path");
        remove_cache_file(&base_path);

        reset_renderer_calls(&source.body);
        let narrow = render_mermaid_svg_for_display_with(&source, 64.0, test_renderer)
            .expect("narrow render");
        assert_eq!(renderer_calls(&source.body), 1);

        let wide = render_mermaid_svg_for_display_with(&source, 900.0, test_renderer)
            .expect("wide render");
        assert_eq!(renderer_calls(&source.body), 1);
        assert!(wide.image.path.exists());
        assert!(narrow.display_width <= 64.0);
        assert!(wide.display_width > narrow.display_width);
        assert_ne!(narrow.image.path, wide.image.path);

        remove_cache_file(&narrow.image.path);
        remove_cache_file(&wide.image.path);
        remove_cache_file(&base_path);
    }

    #[test]
    fn display_disk_cache_preserves_fitted_dimensions_after_memory_miss() {
        let source = unique_mermaid_source("fitted-dimensions-survive-memory-miss");
        let first = render_mermaid_svg_for_display_with(&source, 64.0, test_renderer)
            .expect("缩小到正文列");
        let display_key = mermaid_display_cache_key(&source.body, first.display_scale);
        {
            let mut cache = lock_memory_cache().expect("内存缓存锁");
            cache.renders.remove(&display_key);
            cache.order.retain(|key| key != &display_key);
        }
        let second = render_mermaid_svg_for_display_with(&source, 64.0, test_renderer)
            .expect("从磁盘恢复缩放图表");
        assert_eq!(
            second.display_width, first.display_width,
            "缓存命中不能还原为未缩放宽度"
        );
        assert!((second.display_height - first.display_height).abs() < 0.001);
        remove_cache_file(&first.image.path);
        remove_cache_file(
            &mermaid_base_cache_path(&mermaid_cache_key(&source.body)).expect("基础路径"),
        );
    }
}

    /// display 键的 scale 是连续量（正文列宽随窗口宽度变化）：
    /// 不分档的话拖一下宽度一个新键、一次写盘，缓存目录按「每张图 × 每种
    /// 宽度」无限膨胀（评审报告维度二建议 16）。0.001 分档后进键。
    #[test]
    fn display_cache_key_buckets_subpixel_scale_changes() {
        let source = "flowchart LR\nA --> B";
        assert_eq!(
            mermaid_display_cache_key(source, 1.0),
            mermaid_display_cache_key(source, 1.0005),
            "亚像素 scale 差必须落在同一档"
        );
        assert_ne!(
            mermaid_display_cache_key(source, 1.0),
            mermaid_display_cache_key(source, 1.01),
            "跨档的 scale 仍要换键"
        );
    }

    /// 键带格式版本串：渲染器升级后旧档自然失效，而不是永远命中旧 SVG。
    #[test]
    fn cache_keys_carry_a_format_version() {
        assert!(
            mermaid_cache_key("flowchart LR").starts_with("mermaid-svg-v4-"),
            "base 键缺版本前缀"
        );
        assert!(
            mermaid_display_cache_key("flowchart LR", 1.0).starts_with("mermaid-svg-v4-"),
            "display 键缺版本前缀"
        );
    }

    /// 浅色填充（作者常写的 `fill:#fff8e1`）在深色主题里会撞上白字；
    /// 必须按亮度补深色文字，浅色主题下同样保持可读。
    #[test]
    fn authored_light_fills_get_contrasting_text() {
        let source = "flowchart LR\n A{决定} --> B[完成]\n classDef decision fill:#fff8e1,stroke:#f9a825\n class A decision";
        for (dark, svg) in [
            (false, render_mermaid_raw(source).unwrap()),
            (true, render_mermaid_dark_raw(source).unwrap()),
        ] {
            assert!(
                svg.contains(AUTHORED_DARK_TEXT),
                "浅色填充必须显式写入深色文字（dark={dark}）：{svg}"
            );
        }
    }

    #[test]
    fn authored_dark_fills_get_light_text() {
        let source = "flowchart LR\n A[夜间] --> B[完成]\n classDef night fill:#1f2020,stroke:#444\n class A night";
        let svg = render_mermaid_dark_raw(source).unwrap();
        assert!(svg.contains(AUTHORED_LIGHT_TEXT), "深色填充必须写浅色文字：{svg}");
    }

    #[test]
    fn authored_explicit_text_color_is_left_alone() {
        let source = "flowchart LR\n A[作者指定] --> B[完成]\n classDef custom fill:#fff8e1,color:#123456\n class A custom";
        let svg = render_mermaid_raw(source).unwrap();
        assert!(svg.contains("123456"), "作者写明的颜色不能覆盖：{svg}");
        assert!(!svg.contains(AUTHORED_DARK_TEXT), "已有 color 时不能再补一条：{svg}");
    }

    #[test]
    fn named_fill_colors_are_left_untouched() {
        let source = "flowchart LR\n A[命名色] --> B[完成]\n classDef named fill:lightgoldenrodyellow\n class A named";
        let svg = render_mermaid_raw(source).unwrap();
        assert!(
            !svg.contains(AUTHORED_DARK_TEXT) && !svg.contains(AUTHORED_LIGHT_TEXT),
            "无法计算亮度的填充不能瞎补文字色：{svg}"
        );
    }

    /// 半截缓存（无闭合 `</svg>`，断电/并发写的产物）按未命中重渲染；
    /// 写盘走同目录临时文件 + rename，成功路径不留 .tmp。
    #[test]
    fn half_written_cache_reads_as_a_miss_and_writes_are_atomic() {
        let root = std::env::temp_dir().join(format!("velora-mermaid-cache-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).expect("create root");
        let path = root.join("base.svg");
        std::fs::write(&path, "<svg xmlns=\"http://www.w3.org/2000/svg\"><g>").expect("seed half file");

        fn probe_renderer(_: &str) -> anyhow::Result<String> {
            Ok("<svg>…renderer output…</svg>".into())
        }
        let svg = render_mermaid_to_svg_cached_with("flowchart LR", &path, probe_renderer)
            .expect("re-render on half cache");
        assert_eq!(svg, "<svg>…renderer output…</svg>", "半截缓存必须重渲染");
        assert!(std::fs::read_to_string(&path).expect("read").contains("</svg>"));

        let leftovers: Vec<_> = std::fs::read_dir(&root)
            .expect("read dir")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "成功路径不得留临时文件：{leftovers:?}");
        let _ = std::fs::remove_dir_all(root);
    }

#[cfg(test)]
mod concurrent_layout_tests {
    use super::*;

    #[test]
    fn audit_mer01_two_cold_consumers_share_the_base_layout() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static LAYOUTS: AtomicUsize = AtomicUsize::new(0);
        fn render(_: &str) -> anyhow::Result<String> {
            LAYOUTS.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(40));
            Ok("<svg width=\"20\" height=\"10\"></svg>".into())
        }
        let key = uuid::Uuid::new_v4().to_string();
        let path = mermaid_base_cache_path(&key).unwrap();
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    start.wait();
                    assert!(render_mermaid_to_svg_cached_with(&key, &path, render).unwrap().contains("</svg>"));
                });
            }
        });
        assert_eq!(LAYOUTS.load(Ordering::SeqCst), 1, "同一图表只需布局一次");
    }
}

#[cfg(test)]
mod retry_tests {
    use super::*;
    use gpui::{AppContext as _, TestAppContext};

    #[gpui::test]
    fn regression_input_mermaid_recovers_from_io_error(cx: &mut TestAppContext) {
        let owner = cx.new(|_| ());
        let graph = parse_mermaid_fence_source(&format!(
            "```mermaid\nflowchart LR\n A[{}] --> B\n```",
            uuid::Uuid::new_v4()
        ))
        .unwrap();
        let path = mermaid_base_cache_path(&mermaid_cache_key(&graph.body)).unwrap();
        std::fs::create_dir(&path).unwrap();
        let request = |cx: &mut TestAppContext| {
            cx.update(|cx| request_diagram(&graph, 400., false, owner.entity_id(), cx))
        };
        assert!(request(cx).is_none());
        cx.run_until_parked();
        assert!(matches!(request(cx), Some(Err(_))));
        std::fs::remove_dir(&path).unwrap();
        assert!(
            render_mermaid_svg_for_theme(&graph, 400., false).is_ok(),
            "恢复后同一生产渲染器应可生成"
        );
        assert!(matches!(request(cx), Some(Err(_))), "连续重绘不应立即重试");
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(2));
        assert!(request(cx).is_none(), "冷却结束后应当重新请求图表");
        cx.run_until_parked();
        assert!(
            matches!(request(cx), Some(Ok(_))),
            "磁盘错误已消除，同宽同主题重新打开仍取到旧错误"
        );
    }
}
