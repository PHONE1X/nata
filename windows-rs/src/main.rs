#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#[cfg(windows)]
mod desktop;
#[cfg(windows)]
mod platform;
#[cfg(windows)]
mod recorder;
#[cfg(windows)]
fn main() {
    if let Err(e) = desktop::run() {
        platform::alert(&format!("{e:#}"));
    }
}
#[cfg(not(windows))]
fn main() {
    eprintln!(
        "Windows-приложение. На других системах доступны cargo test --lib и офлайн-проверка примера."
    );
}
