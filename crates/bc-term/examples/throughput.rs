//! Measures the emulator alone and with a UI taking frames at 120 Hz.
use std::time::{Duration, Instant};

use bc_term::{Emulator, GridSize, Palette};

fn main() {
    let mut chunk = String::new();
    for i in 0..2000 {
        chunk += &format!(
            "\x1b[3{}m{i:6}\x1b[0m el veloz murciélago hindú comía feliz \x1b[1mcardillo\x1b[0m y kiwi\r\n",
            i % 8
        );
    }
    let mut e = Emulator::new(GridSize::new(200, 60), Palette::DARK, 10_000);
    let start = Instant::now();
    let mut bytes = 0;
    while start.elapsed() < Duration::from_secs(1) {
        for part in chunk.as_bytes().chunks(64 << 10) {
            e.feed(part);
            bytes += part.len();
        }
    }
    println!("feed: {:.0} MB/s", bytes as f64 / start.elapsed().as_secs_f64() / 1e6);
    let start = Instant::now();
    let n = 2000;
    for _ in 0..n {
        std::hint::black_box(e.frame(true));
    }
    println!("frame 200x60: {:.0} us", start.elapsed().as_secs_f64() / n as f64 * 1e6);
}
