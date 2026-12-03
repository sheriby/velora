#![allow(dead_code)]
#[path = "../../../src/editor/buffer/file_shape.rs"]
mod file_shape;

use file_shape::FileShape;
use std::hint::black_box;
use std::io::{self, Write};
use std::path::PathBuf;
use std::time::Instant;

fn main() -> io::Result<()> {
    let directory = PathBuf::from(std::env::args_os().nth(1).expect("需要一个空临时目录"));
    let paragraph = "用于测量文档编码与读取的英文、中文 mixed UTF-8 日志。\n";
    println!("bytes,variant,trial,elapsed_ns");
    for size in [10 * 1024, 100 * 1024, 1024 * 1024, 10 * 1024 * 1024] {
        let path = directory.join(format!("{size}.txt"));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        let mut expected = paragraph.repeat(size / paragraph.len());
        expected.push_str(&" ".repeat(size - expected.len()));
        file.write_all(expected.as_bytes())?;
        drop(file);
        for trial in 0..=21 {
            for variant in [trial % 2, (trial + 1) % 2] {
                let start = Instant::now();
                let raw = std::fs::read(&path)?;
                let (decoded_shape, text) = FileShape::detect_and_decode(black_box(&raw));
                let shape = if variant == 0 {
                    FileShape::detect(black_box(&raw))
                } else {
                    decoded_shape
                };
                black_box((&raw, &text, shape));
                let elapsed = start.elapsed().as_nanos();
                assert_eq!(shape, decoded_shape);
                assert_eq!(text, expected);
                assert_eq!(raw, expected.as_bytes());
                if trial != 0 {
                    let variant = if variant == 0 { "redetect" } else { "reuse" };
                    println!("{size},{variant},{trial},{elapsed}");
                }
            }
        }
    }
    Ok(())
}
