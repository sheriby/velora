use std::{hint::black_box, time::Instant};
fn main() {
    for mib in [1, 8, 32] {
        let input: Vec<u8> = (0..mib * 1048576).map(|i| (i % 251) as u8).collect();
        for trial in 0..12 {
            let mut expected = None;
            for new in if trial % 2 == 0 {
                [false, true]
            } else {
                [true, false]
            } {
                let started = Instant::now();
                let bytes: [u8; 32] = if new {
                    <new_sha::Sha256 as new_sha::Digest>::digest(black_box(&input)).into()
                } else {
                    <old_sha::Sha256 as old_sha::Digest>::digest(black_box(&input)).into()
                };
                let elapsed = started.elapsed().as_nanos();
                if let Some(value) = expected {
                    assert_eq!(bytes, value);
                }
                expected = Some(bytes);
                println!("sha {mib} {trial} {new} {elapsed}");
            }
        }
    }
}
