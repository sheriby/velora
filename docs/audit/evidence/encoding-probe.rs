#[allow(dead_code)]
#[path = "../../../src/editor/buffer/file_shape.rs"]
mod file_shape;

use file_shape::FileShape;

fn utf16_with_bom(text: &str, little_endian: bool) -> Vec<u8> {
    let mut bytes = if little_endian { vec![0xFF, 0xFE] } else { vec![0xFE, 0xFF] };
    for unit in text.encode_utf16() {
        bytes.extend(if little_endian { unit.to_le_bytes() } else { unit.to_be_bytes() });
    }
    bytes
}

fn main() {
    let mut mismatches = 0;
    for little_endian in [true, false] {
        for initial in ['\u{FEFF}', '\u{FFFE}'] {
            let expected = format!("{initial}正文😀\r\n");
            let raw = utf16_with_bom(&expected, little_endian);
            let (shape, actual) = FileShape::detect_and_decode(&raw);
            let reencoded_edit = shape.encode(&format!("{actual}!"));
            let expected_edit = utf16_with_bom(&format!("{expected}!"), little_endian);
            let preserves_bytes = reencoded_edit == expected_edit;
            println!("{shape:?} 起首 U+{:04X}；预期 {expected:?}；实际 {actual:?}", initial as u32);
            println!("追加一个字符后，重新编码的字节与预期一致：{preserves_bytes}");
            mismatches += usize::from(actual != expected || !preserves_bytes);
        }
    }
    println!("解码或编辑后编码不一致 {mismatches}/4");
    std::process::exit(i32::from(mismatches != 0));
}
