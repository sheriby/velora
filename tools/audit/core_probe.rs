// 度量的模块由 benchmark.py 从当前构建和工作树接入。
#![allow(dead_code, unused_imports)]
include!(env!("VELORA_AUDIT_MODULES"));

use std::{hint::black_box, path::Path, time::Instant};
use pulldown_cmark::{Options, Parser};
use buffer::TextBuffer;
use search::search_engine::CompiledQuery;
use search::SearchOptions;

fn timed<T>(name: &str, operation: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let output = black_box(operation());
    println!("{name}\t{}", start.elapsed().as_nanos());
    output
}

fn main() -> anyhow::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [mode, path, repeats] if mode == "document" => document(Path::new(path), repeats.parse()?),
        [mode, path, expected, repeats] if mode == "mermaid" => {
            mermaid_probe(Path::new(path), expected == "ok", repeats.parse()?)
        }
        [mode, chars, repeats] if mode == "fuzzy" => fuzzy(chars.parse()?, repeats.parse()?),
        _ => anyhow::bail!("参数应为 document <path> <repeats>、mermaid <path> <ok|err> <repeats> 或 fuzzy <chars> <repeats>"),
    }
}

fn document(path: &Path, repeats: usize) -> anyhow::Result<()> {
    let query = CompiledQuery::compile("velora", SearchOptions::default())
        .map_err(|error| anyhow::anyhow!(error.message))?;
    for _ in 0..repeats {
        let loaded = timed("read_decode", || encoding::load_document(path))?;
        let text = timed("normalize", || encoding::normalize_document_text(&loaded.text));
        let mut buffer = timed("buffer_build", || TextBuffer::from_text(&text));
        anyhow::ensure!(buffer.byte_len() == text.len(), "缓冲区长度错误");
        let end = buffer.byte_len();
        timed("buffer_edit_head", || buffer.edit(0..0, "x"));
        timed("buffer_edit_tail", || buffer.edit(end + 1..end + 1, "x"));
        let events = timed("export_parser_events", || Parser::new_ext(&text, markdown_options()).into_offset_iter().count());
        anyhow::ensure!(events > 0, "输入未被解析");
        let hits = timed("search_find_all", || query.find_all(text.as_bytes()));
        let replaced = timed("replace_literal_core", || {
            let mut replaced = String::with_capacity(text.len());
            let mut start = 0;
            for hit in &hits {
                replaced.push_str(&text[start..hit.range.start]);
                replaced.push_str("VELORA");
                start = hit.range.end;
            }
            replaced.push_str(&text[start..]);
            replaced
        });
        anyhow::ensure!(replaced.len() == text.len(), "等长替换改变了字节数");
        timed("buffer_snapshot", || buffer.text());
        println!("events\t{events}");
        println!("hits\t{}", hits.len());
    }
    Ok(())
}

fn mermaid_probe(path: &Path, expected_ok: bool, repeats: usize) -> anyhow::Result<()> {
    use mermaid::{MermaidSource, render_mermaid_svg_for_theme};
    let body = std::fs::read_to_string(path)?;
    let source = MermaidSource { raw: String::new(), body, info: "mermaid".into() };
    for dark in [false, true] {
        let cold = if dark { "dark_svg_cold" } else { "light_svg_cold" };
        let hot = if dark { "dark_svg_hot" } else { "light_svg_hot" };
        let rendered = timed(cold, || render_mermaid_svg_for_theme(&source, 740.0, dark));
        if expected_ok {
            let rendered = rendered?;
            anyhow::ensure!(rendered.svg.contains("</svg>"), "SVG 不完整");
            anyhow::ensure!(rendered.path.is_file(), "显示缓存未落盘");
            anyhow::ensure!(rendered.display_width.is_finite() && rendered.display_width > 0.0, "宽度无效");
            anyhow::ensure!(rendered.display_height.is_finite() && rendered.display_height > 0.0, "高度无效");
            println!("svg_bytes\t{}", rendered.svg.len());
            println!("width_millipx\t{}", (rendered.display_width * 1000.0).round() as u64);
            println!("height_millipx\t{}", (rendered.display_height * 1000.0).round() as u64);
            for _ in 0..repeats {
                let warm = timed(hot, || render_mermaid_svg_for_theme(&source, 740.0, dark))?;
                anyhow::ensure!(warm.svg == rendered.svg, "相同键的冷暖结果不一致");
            }
        } else {
            anyhow::ensure!(rendered.is_err(), "无效图表产生了 SVG");
        }
    }
    Ok(())
}

fn fuzzy(chars: usize, repeats: usize) -> anyhow::Result<()> {
    let text = "a".repeat(chars);
    let query = CompiledQuery::compile("az", SearchOptions { fuzzy: true, ..SearchOptions::default() })
        .map_err(|error| anyhow::anyhow!(error.message))?;
    for _ in 0..repeats {
        let result = timed("fuzzy_no_match", || query.find_all(text.as_bytes()));
        anyhow::ensure!(result.is_empty(), "样本不应有命中");
    }
    Ok(())
}
