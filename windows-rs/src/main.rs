#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#[cfg(windows)]
mod desktop;
#[cfg(windows)]
mod live_input;
#[cfg(windows)]
mod platform;
#[cfg(windows)]
mod recorder;
#[cfg(windows)]
mod uia;
#[cfg(windows)]
mod widget;

use nata_windows::cli::{self, Mode};

#[cfg(windows)]
fn attach_cli() {
    // Preserve redirection. Attach only when there is no inherited stdout handle.
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE,
    };
    unsafe {
        let handle = GetStdHandle(STD_OUTPUT_HANDLE);
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

fn app_dirs() -> anyhow::Result<(std::path::PathBuf, std::path::PathBuf)> {
    use anyhow::Context;
    let config =
        std::path::PathBuf::from(std::env::var_os("APPDATA").context("Нет APPDATA")?).join("Nata");
    let state =
        std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").context("Нет LOCALAPPDATA")?)
            .join("Nata");
    Ok((config, state))
}

#[cfg(windows)]
fn run_cli(mode: Mode) -> anyhow::Result<()> {
    use nata_windows::{
        core::{Backend, Polish, Settings},
        pipeline, post, queue,
    };
    use platform::{Provider, read_key};
    let (config, state) = app_dirs()?;
    let settings_path = config.join("config.json");
    let s = Settings::load(&settings_path)?;
    let models = state.join("models");
    #[cfg(feature = "bundled")]
    if s.backend == Backend::TinyAsr || matches!(mode, Mode::Serve | Mode::RetryFailed) {
        nata_windows::engine::install(&models, |_| {})?;
    }
    let polish = |raw: &str, settings: &Settings| {
        let google = if settings.polish == Polish::Gemini {
            read_key(Provider::Google).ok()
        } else {
            None
        };
        post::process(
            raw,
            settings,
            &config,
            &state,
            google.as_deref().map(String::as_str),
        )
    };
    match mode {
        Mode::Transcribe(path) => {
            let router = if s.backend == Backend::OpenRouter {
                read_key(Provider::Router).ok()
            } else {
                None
            };
            let raw =
                pipeline::transcribe(&path, &s, &models, router.as_deref().map(String::as_str))?;
            let (output, note, _) = polish(&raw, &s);
            if !note.is_empty() {
                eprintln!("{note}")
            }
            println!("{output}");
        }
        Mode::RetryFailed => {
            // Mutual exclusion with desktop, so an active recording is never claimed.
            let _guard = platform::Instance::new()?;
            let mut failed = 0usize;
            for job in queue::list(&state)? {
                let Ok(job) = queue::claim(&job.dir) else {
                    continue;
                };
                if job.completed() {
                    continue;
                }
                let router = if job.settings.backend == Backend::OpenRouter {
                    read_key(Provider::Router).ok()
                } else {
                    None
                };
                let result = (|| -> anyhow::Result<String> {
                    let selected = job.recover()?;
                    let raw = pipeline::transcribe(
                        &selected,
                        &job.settings,
                        &models,
                        router.as_deref().map(String::as_str),
                    )?;
                    let (output, note, _) = polish(&raw, &job.settings);
                    if !note.is_empty() {
                        eprintln!("{note}")
                    }
                    job.finish(&output)?;
                    Ok(output)
                })();
                match result {
                    Ok(t) => println!("{t}"),
                    Err(_) => {
                        failed += 1;
                        eprintln!("Не удалось повторить запись. Аудио сохранено.")
                    }
                }
            }
            if failed > 0 {
                anyhow::bail!("Не удалось повторить записей: {failed}")
            }
        }
        Mode::Serve => nata_windows::server::serve(&models, s.threads, &s.language)?,
        _ => unreachable!(),
    }
    Ok(())
}

#[cfg(not(windows))]
fn run_cli(mode: Mode) -> anyhow::Result<()> {
    match mode {
        Mode::Serve => {
            let (config, state) = app_dirs()?;
            let s = nata_windows::core::Settings::load(&config.join("config.json"))?;
            nata_windows::server::serve(&state.join("models"), s.threads, &s.language)
        }
        _ => anyhow::bail!("Данный режим доступен только на Windows."),
    }
}

fn main() {
    #[cfg(windows)]
    if let Some(code) = nata_windows::update_apply::maybe_run_helper() {
        std::process::exit(code);
    }
    let mode = cli::parse(std::env::args_os().skip(1));
    if matches!(mode, Ok(Mode::Gui | Mode::Tray)) {
        #[cfg(windows)]
        if let Err(e) = desktop::run() {
            platform::alert(&format!("{e:#}"));
            std::process::exit(1);
        }
        #[cfg(not(windows))]
        {
            eprintln!("Графическое приложение доступно только на Windows.");
            std::process::exit(1);
        }
        #[cfg(windows)]
        return;
    }
    #[cfg(windows)]
    attach_cli();
    let result = mode.and_then(|m| match m {
        Mode::Help => {
            print!("{}", cli::HELP);
            Ok(())
        }
        Mode::Version => {
            println!("DiktoClick {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        m => run_cli(m),
    });
    if let Err(e) = result {
        eprintln!("Ошибка: {e}");
        std::process::exit(1);
    }
}
