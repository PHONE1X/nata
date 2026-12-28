//! Same HTTPS and integrity path as the GUI; no microphone, credentials or registry.
use anyhow::{Context, Result};
use std::{env, path::PathBuf};
fn main() -> Result<()> {
    let folder = PathBuf::from(
        env::args_os()
            .nth(1)
            .context("install_models <целевая папка>")?,
    );
    nata_windows::engine::install(&folder, |f| println!("{f}"))?;
    println!("3/3 файлов проверены по SHA-256.");
    Ok(())
}
