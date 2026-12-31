//! Read-only probes, deterministic setup plan, and a bounded private last-run summary.
use crate::{
    core::{self, Backend, Polish, Settings},
    engine, learn, punct, service,
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Read,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Default, Debug, Clone, Copy)]
pub struct Availability {
    pub tiny: bool,
    pub giga: bool,
    pub router: bool,
    pub whisper: bool,
    pub small: bool,
    pub rules: bool,
}
/// Only backend and polish change; probing does not launch a recorder or contact the cloud.
pub fn choose(current: &Settings, a: Availability) -> Result<Settings> {
    let mut next = current.clone();
    next.backend = if a.tiny {
        Backend::TinyAsr
    } else if a.giga {
        Backend::GigaAm
    } else if a.router {
        Backend::OpenRouter
    } else if a.whisper {
        Backend::Whisper
    } else {
        bail!(
            "Нет готового STT. Установите TinyASR или настройте один из бэкендов. Конфигурация не изменена."
        )
    };
    next.polish = if a.small {
        Polish::Small
    } else if a.rules {
        Polish::Rules
    } else {
        Polish::Off
    };
    next.validate()?;
    Ok(next)
}
fn local_file(path: &str) -> bool {
    !path.trim().is_empty()
        && Path::new(path).is_absolute()
        && fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() > 0)
}
pub fn probe(
    current: &Settings,
    models: &Path,
    config_dir: &Path,
    router_key_exists: bool,
) -> Availability {
    let tiny = engine::verified(models);
    let giga = !tiny && service::health().is_ok();
    let whisper = local_file(&current.whisper_cli)
        && local_file(&current.whisper_model)
        && (!current.whisper_filter
            || current.ffmpeg.trim().is_empty()
            || local_file(&current.ffmpeg));
    let small = punct::verified(&models.join("rupunct"));
    let rules = learn::read_combined(config_dir).is_ok_and(|tsv| {
        core::rules("Проверка", &tsv, current).is_ok()
            && (current.fillers
                || current.repeats
                || tsv
                    .lines()
                    .any(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#')))
    });
    Availability {
        tiny,
        giga,
        router: router_key_exists,
        whisper,
        small,
        rules,
    }
}

/// The persisted summary intentionally contains neither dictated text nor errors/paths/keys.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Outcome {
    Inserted,
    Retained,
    Failed,
    Microphone,
    MissingModels,
    Audio,
    Silence,
    NoSpeech,
    Recognition,
    Storage,
}
impl std::fmt::Display for Outcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}
impl std::error::Error for Outcome {}
impl Outcome {
    pub fn label(self) -> &'static str {
        match self {
            Self::Inserted => "Текст введён",
            Self::Retained => "Текст можно скопировать",
            Self::Failed => "Прошлая попытка не удалась. Запустите проверку.",
            Self::Microphone => {
                "Нет доступа к микрофону. Проверьте устройство и разрешения Windows."
            }
            Self::MissingModels => "Нет файлов TinyASR. Нажмите «Настроить автоматически».",
            Self::Audio => "Не удалось прочитать запись. Проверьте микрофон и длину записи.",
            Self::Silence => "В записи тишина. Выберите работающий микрофон в разделе «Звук».",
            Self::NoSpeech => "Звук есть, речь не распознана. Проверьте язык и громкость.",
            Self::Recognition => "Сбой распознавания. Проверьте выбранный движок.",
            Self::Storage => {
                "Не удалось сохранить запись. Проверьте свободное место и доступ к папке."
            }
        }
    }
}
pub fn route(b: Backend, p: Polish) -> String {
    let backend = match b {
        Backend::TinyAsr => "TinyASR",
        Backend::GigaAm => "GigaAM",
        Backend::OpenRouter => "OpenRouter",
        Backend::Whisper => "whisper.cpp",
    };
    let polish = match p {
        Polish::Off => "без чистки",
        Polish::Rules => "локальные правила",
        Polish::Small => "RUPunct Small",
        Polish::Gemini => "Gemini",
    };
    format!("Распознавание: {backend}  ·  Текст: {polish}")
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Summary {
    pub unix_seconds: u64,
    pub duration_ms: u64,
    pub backend: Backend,
    pub polish: Polish,
    pub outcome: Outcome,
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
impl Summary {
    pub fn new(s: &Settings, duration_ms: u64, outcome: Outcome) -> Self {
        Self {
            unix_seconds: now(),
            duration_ms,
            backend: s.backend,
            polish: s.polish,
            outcome,
        }
    }
    pub fn text(&self) -> String {
        let elapsed = now().saturating_sub(self.unix_seconds);
        let age = match elapsed {
            0..=59 => "только что".into(),
            60..=3599 => format!("{} мин назад", elapsed / 60),
            3600..=86399 => format!("{} ч назад", elapsed / 3600),
            _ => format!("{} дн назад", elapsed / 86400),
        };
        format!(
            "{}  ·  {age}  ·  {:.1} с\n{}",
            self.outcome.label(),
            self.duration_ms as f64 / 1000.,
            route(self.backend, self.polish)
        )
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        core::atomic(path, &serde_json::to_vec(self)?)
    }
    pub fn load(path: &Path) -> Result<Option<Self>> {
        let f = match fs::File::open(path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let mut b = Vec::new();
        f.take(4097).read_to_end(&mut b)?;
        if b.len() > 4096 {
            bail!("Сводка слишком велика");
        }
        Ok(Some(
            serde_json::from_slice(&b).context("Не удалось прочитать сводку")?,
        ))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mouse_options_do_not_commit_other_edits() {
        let mut s: Settings = serde_json::from_str(
            r#"{"schema":1,"tray_click_dictates":false,"floating_position":[-1200,5]}"#,
        )
        .unwrap();
        assert!(!s.tray_click_dictates);
        let draft = Settings {
            hotkey: "invalid".into(),
            widget_pinned: true,
            widget_enabled: true,
            ..Default::default()
        };
        s.apply_mouse(&draft, false);
        assert!(s.tray_click_dictates && s.widget_pinned && s.widget_enabled);
        assert_eq!(s.floating_position, Some([-1200, 5]));
        s.validate().unwrap();
        s.apply_mouse(&draft, true);
        assert!(s.floating_mic && s.floating_position.is_none());
    }
    #[test]
    fn deterministic_selection_preserves_other_settings() {
        let s = Settings {
            threads: 7,
            hotkey: "Ctrl+U".into(),
            ..Settings::default()
        };
        for (a, backend, polish) in [
            (
                Availability {
                    tiny: true,
                    giga: true,
                    router: true,
                    whisper: true,
                    small: true,
                    rules: true,
                },
                Backend::TinyAsr,
                Polish::Small,
            ),
            (
                Availability {
                    giga: true,
                    router: true,
                    whisper: true,
                    rules: true,
                    ..Availability::default()
                },
                Backend::GigaAm,
                Polish::Rules,
            ),
            (
                Availability {
                    router: true,
                    whisper: true,
                    ..Availability::default()
                },
                Backend::OpenRouter,
                Polish::Off,
            ),
            (
                Availability {
                    whisper: true,
                    ..Availability::default()
                },
                Backend::Whisper,
                Polish::Off,
            ),
        ] {
            let mut n = choose(&s, a).unwrap();
            assert_eq!((n.backend, n.polish), (backend, polish));
            n.backend = s.backend;
            n.polish = s.polish;
            assert_eq!(n, s);
        }
        assert!(choose(&s, Availability::default()).is_err());
    }
    #[test]
    fn summary_bounded_metadata_only_roundtrip() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("last.json");
        assert!(Summary::load(&p).unwrap().is_none());
        let summary = Summary::new(&Settings::default(), 1234, Outcome::Retained);
        summary.save(&p).unwrap();
        assert_eq!(Summary::load(&p).unwrap(), Some(summary));
        fs::write(&p, vec![0; 4097]).unwrap();
        assert!(Summary::load(&p).is_err());
    }
}

/// The exact files Nata owns. Other model-directory contents are never moved.
fn model_manifest() -> Vec<(std::path::PathBuf, u64, &'static str)> {
    engine::FILES
        .into_iter()
        .map(|(n, s, h)| (n.into(), s, h))
        .chain(punct::manifest().map(|(n, s, h)| (Path::new("rupunct").join(n), s, h)))
        .collect()
}
fn regular_or_missing(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() && !m.file_type().is_symlink() => Ok(true),
        Ok(_) => bail!("Файл модели не является обычным файлом: {}", path.display()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}
fn dir_or_missing(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() && !m.file_type().is_symlink() => Ok(true),
        Ok(_) => bail!(
            "Папка моделей не является обычной папкой: {}",
            path.display()
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}
#[derive(Debug)]
struct Installed {
    dest: std::path::PathBuf,
    backup: Option<std::path::PathBuf>,
    new_installed: bool,
}
fn rollback(changes: &[Installed]) -> Result<()> {
    let mut failures = Vec::new();
    for c in changes.iter().rev() {
        if c.new_installed {
            if let Err(e) = fs::remove_file(&c.dest) {
                failures.push(format!("{}: {e}", c.dest.display()));
                // Do not overwrite the new file or lose the backup.
                continue;
            }
        }
        if let Some(b) = &c.backup {
            if let Err(e) = fs::rename(b, &c.dest) {
                failures.push(format!("{}: {e}", c.dest.display()));
            }
        }
    }
    anyhow::ensure!(
        failures.is_empty(),
        "Откат не завершён: {}",
        failures.join("; ")
    );
    Ok(())
}
/// Stage every required digest before touching destination. On any commit/config error,
/// restore previous files. If OS prevents rollback, preserve the recovery directory.
fn commit_models(
    models: &Path,
    stage: tempfile::TempDir,
    manifest: &[(std::path::PathBuf, u64, &str)],
    save_config: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let source = stage.path().join("files");
    let backup = stage.path().join("backup");
    let mut changes = Vec::new();
    let mut created = Vec::new();
    let result = (|| -> Result<()> {
        for (rel, size, hash) in manifest {
            engine::verify(&source.join(rel), *size, hash)
                .with_context(|| format!("Проверка staging: {}", rel.display()))?;
        }
        for dir in [models.to_owned(), models.join("rupunct")] {
            if !dir_or_missing(&dir)? {
                fs::create_dir(&dir)?;
                created.push(dir);
            }
        }
        fs::create_dir_all(&backup)?;
        for (rel, size, hash) in manifest {
            let dest = models.join(rel);
            let exists = regular_or_missing(&dest)?;
            if exists && engine::verify(&dest, *size, hash).is_ok() {
                continue;
            }
            let old = if exists {
                let old = backup.join(rel);
                fs::create_dir_all(old.parent().context("Нет папки резервной копии")?)?;
                fs::rename(&dest, &old)
                    .with_context(|| format!("Резервирование {}", rel.display()))?;
                Some(old)
            } else {
                None
            };
            changes.push(Installed {
                dest: dest.clone(),
                backup: old,
                new_installed: false,
            });
            fs::rename(source.join(rel), &dest)
                .with_context(|| format!("Установка {}", rel.display()))?;
            changes.last_mut().unwrap().new_installed = true;
        }
        save_config().context("Сохранение конфигурации")?;
        Ok(())
    })();
    if let Err(cause) = result {
        if let Err(error) = rollback(&changes) {
            let retained = stage.keep();
            bail!(
                "{cause:#}; {error:#}. Резервные копии сохранены здесь: {}",
                retained.display()
            );
        }
        for dir in created.into_iter().rev() {
            let _ = fs::remove_dir(dir);
        }
        return Err(cause.context("Прежние файлы и конфигурация сохранены"));
    }
    Ok(())
}

/// Public package installation: all downloads occur in a fresh private staging
/// directory on the destination volume. Locked destination DLLs are not touched
/// unless their verified content needs replacing. No external process is started.
pub fn install_local(
    models: &Path,
    progress: impl Fn(&str),
    save_config: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let root = models.parent().context("Нет папки данных")?;
    let had_root = dir_or_missing(root)?;
    if !had_root {
        fs::create_dir_all(root)?;
    }
    let result = (|| -> Result<()> {
        dir_or_missing(models)?;
        dir_or_missing(&models.join("rupunct"))?;
        let manifest = model_manifest();
        let stage = tempfile::Builder::new()
            .prefix(".nata-models-")
            .tempdir_in(root)?;
        let source = stage.path().join("files");
        fs::create_dir_all(source.join("rupunct"))?;
        // Copy verified files into staging (never hard-link them); installer skips those.
        for (rel, size, hash) in &manifest {
            let current = models.join(rel);
            if regular_or_missing(&current)? && engine::verify(&current, *size, hash).is_ok() {
                fs::copy(&current, source.join(rel))
                    .with_context(|| format!("Копия {}", rel.display()))?;
            }
        }
        progress("Проверка и загрузка TinyASR во временную папку");
        engine::install(&source, &progress).context("TinyASR")?;
        progress("Проверка и загрузка RUPunct + ONNX Runtime во временную папку");
        punct::install(&source.join("rupunct"), &progress).context("RUPunct/ONNX Runtime")?;
        progress("Фиксация моделей и настроек (с откатом при ошибке)…");
        commit_models(models, stage, &manifest, save_config)
    })();
    if result.is_err() && !had_root {
        let _ = fs::remove_dir(root);
    }
    result
}

#[cfg(test)]
mod install_tests {
    use super::*;
    use sha2::{Digest, Sha256};
    // Use real filesystem commit and simulated configuration failure; no downloads.
    #[test]
    fn failed_commit_restores_original_files_and_preserves_valid_assets() {
        let root = tempfile::tempdir().unwrap();
        let models = root.path().join("models");
        fs::create_dir(&models).unwrap();
        fs::write(models.join("repair"), b"broken").unwrap();
        fs::write(models.join("keep"), b"new").unwrap();
        fs::write(models.join("unrelated"), b"user").unwrap();
        let stage = tempfile::tempdir_in(root.path()).unwrap();
        fs::create_dir(stage.path().join("files")).unwrap();
        for f in ["repair", "keep", "added"] {
            fs::write(stage.path().join("files").join(f), b"new").unwrap();
        }
        let hash = format!("{:x}", Sha256::digest(b"new"));
        let manifest: Vec<_> = ["repair", "keep", "added"]
            .into_iter()
            .map(|n| (n.into(), 3, hash.as_str()))
            .collect();
        let r = commit_models(&models, stage, &manifest, || bail!("mock save failure"));
        assert!(r.is_err());
        assert_eq!(fs::read(models.join("repair")).unwrap(), b"broken");
        assert_eq!(fs::read(models.join("keep")).unwrap(), b"new");
        assert_eq!(fs::read(models.join("unrelated")).unwrap(), b"user");
        assert!(!models.join("added").exists());
        assert!(!models.join("rupunct").exists());
    }
}
