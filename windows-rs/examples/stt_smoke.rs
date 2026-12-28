//! Headless native TinyASR check. Never opens a device, sends keys or audio.
use anyhow::{Context, Result, bail};
use std::{env, fs, path::Path};
fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.len() != 3 {
        bail!(
            "stt_smoke <папка-моделей> <16k-mono.s16le или --silence> <ru|en|uk>. Файлы моделей должны уже существовать."
        )
    }
    let dir = Path::new(&args[0]);
    let audio = if args[1] == "--silence" {
        vec![0.; 16000]
    } else {
        let p = Path::new(&args[1]);
        let size = fs::metadata(p)?.len();
        if size == 0 || size > 16000 * 2 * 120 || size % 2 != 0 {
            bail!("Неверная длина 16 кГц, s16le mono (макс. 120 с)")
        }
        fs::read(p)?
            .chunks_exact(2)
            .map(|p| i16::from_le_bytes([p[0], p[1]]) as f32 / 32768.)
            .collect()
    };
    let m = nata_windows::engine::Engine::load(dir, 4)?;
    let t = m.recognize(&audio, &args[2]).context("TinyASR")?;
    println!("{t}");
    Ok(())
}
