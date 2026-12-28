use crate::{
    core::{self, Settings},
    disk_audio::{self, Recording},
};
use anyhow::{Context, Result, bail};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// All sessions start inside failed/. Closing/crashing cannot lose a completed
/// WAV before the user has received a result. No API credentials in metadata.
#[derive(Debug)]
pub struct Job {
    pub dir: PathBuf,
    pub settings: Settings,
    lock: Option<fs::File>,
}
const META: &str = "settings.json";
const RESULT: &str = "result.txt";
const LOCK: &str = "session.lock";

fn lock_file(dir: &Path) -> Result<Option<fs::File>> {
    let p = dir.join(LOCK);
    if p.exists() && !real_file(&p) {
        bail!("Некорректный lock-файл")
    }
    let f = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(p)?;
    match f.try_lock() {
        Ok(()) => Ok(Some(f)),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(e)) => Err(e.into()),
    }
}

fn real_dir(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| {
        m.is_dir() && !m.file_type().is_symlink() && {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                m.file_attributes() & 0x400 == 0
            }
            #[cfg(not(windows))]
            {
                true
            }
        }
    })
}
fn real_file(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| {
        m.is_file() && !m.file_type().is_symlink() && {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                m.file_attributes() & 0x400 == 0
            }
            #[cfg(not(windows))]
            {
                true
            }
        }
    })
}
fn own_dir(p: &Path) -> bool {
    p.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("session-"))
        && p.parent()
            .and_then(|p| p.file_name())
            .is_some_and(|n| n == "failed")
        && p.parent().is_some_and(real_dir)
        && real_dir(p)
}

pub fn begin(root: &Path, s: &Settings) -> Result<Job> {
    s.validate()?;
    let failed = root.join("failed");
    fs::create_dir_all(&failed)?;
    if !real_dir(&failed) {
        bail!("Каталог failed не является обычным каталогом")
    }
    let d = tempfile::Builder::new()
        .prefix("session-")
        .tempdir_in(&failed)?;
    let lock = lock_file(d.path())?.context("Новый каталог уже занят")?;
    s.save(&d.path().join(META))?;
    Ok(Job {
        dir: d.keep(),
        settings: s.clone(),
        lock: Some(lock),
    })
}

pub fn from_dir(dir: &Path) -> Result<Job> {
    if !own_dir(dir) || !real_file(&dir.join(META)) {
        bail!("Неизвестный каталог записи Nata")
    }
    Ok(Job {
        dir: dir.to_path_buf(),
        settings: Settings::load(&dir.join(META))?,
        lock: None,
    })
}

/// Return all recoverable/unfinished sessions; malformed metadata is surfaced
/// instead of silently discarded.
pub fn list(root: &Path) -> Result<Vec<Job>> {
    collect(root, false)
}

pub fn all(root: &Path) -> Result<Vec<Job>> {
    collect(root, true)
}

fn collect(root: &Path, completed: bool) -> Result<Vec<Job>> {
    let d = root.join("failed");
    if !d.exists() {
        return Ok(Vec::new());
    }
    if !real_dir(&d) {
        bail!("Некорректный каталог failed")
    }
    let mut jobs = Vec::new();
    for entry in fs::read_dir(d)? {
        let p = entry?.path();
        if own_dir(&p) && (completed || !real_file(&p.join(RESULT))) {
            if let Some(lock) = lock_file(&p)? {
                let job = from_dir(&p)?;
                drop(lock);
                jobs.push(job);
            }
        }
    }
    jobs.sort_by(|a, b| a.dir.cmp(&b.dir));
    Ok(jobs)
}

pub fn claim(dir: &Path) -> Result<Job> {
    if !own_dir(dir) {
        bail!("Некорректный каталог записи")
    }
    let lock = lock_file(dir)?.context("Запись уже используется")?;
    let mut job = from_dir(dir)?;
    job.lock = Some(lock);
    Ok(job)
}

impl Job {
    pub fn completed(&self) -> bool {
        real_file(&self.dir.join(RESULT))
    }
    pub fn read_result(&self) -> Result<String> {
        self.require_lock()?;
        if !self.completed() {
            bail!("Нет сохранённого результата")
        }
        Ok(fs::read_to_string(self.dir.join(RESULT))?)
    }
    fn require_lock(&self) -> Result<()> {
        if self.lock.is_none() || !own_dir(&self.dir) {
            bail!("Запись не заблокирована для обработки")
        }
        Ok(())
    }
    pub fn recording(&self) -> Recording {
        let fallback = self.dir.join("fallback.wav");
        Recording {
            primary: self.dir.join("primary.wav"),
            fallback: real_file(&fallback).then_some(fallback),
            primary_error: self.dir.join("primary.error").exists(),
            fallback_error: self.dir.join("fallback.error").exists(),
        }
    }
    /// Repair WAV headers after an interrupted capture. Never operate on symlinks.
    pub fn recover(&self) -> Result<PathBuf> {
        self.require_lock()?;
        let mut rec = self.recording();
        if real_file(&rec.primary) {
            rec.primary_error |= disk_audio::recover(&rec.primary).is_err();
        } else if rec.primary.exists() {
            bail!("Основной WAV не является обычным файлом")
        }
        if let Some(raw) = &rec.fallback {
            rec.fallback_error |= disk_audio::recover(raw).is_err();
        }
        rec.select().context("Нет пригодной дорожки записи")
    }
    /// Retain the completed text before exposing it to the desktop. On an
    /// insertion failure the original audio remains available until removal.
    pub fn finish(&self, text: &str) -> Result<()> {
        self.require_lock()?;
        if text.trim().is_empty() {
            bail!("Пустой результат не сохранён")
        }
        core::atomic(&self.dir.join(RESULT), text.as_bytes())
    }
    /// Delete only known files belonging to this session; unexpected files are
    /// never recursively removed.
    pub fn remove(mut self) -> Result<()> {
        self.require_lock()?;
        let names = [
            META,
            RESULT,
            LOCK,
            "primary.wav",
            "fallback.wav",
            "primary.error",
            "fallback.error",
        ];
        for entry in fs::read_dir(&self.dir)? {
            let p = entry?.path();
            if !names
                .iter()
                .any(|name| p.file_name().is_some_and(|v| v == *name))
                || !real_file(&p)
            {
                bail!("Неизвестный файл в каталоге записи; удалите вручную")
            }
        }
        // Keep metadata until after audio removal, so a partial failure remains visible.
        for n in [
            "primary.wav",
            "fallback.wav",
            "primary.error",
            "fallback.error",
            RESULT,
            META,
        ] {
            let f = self.dir.join(n);
            if f.exists() {
                fs::remove_file(f)?;
            }
        }
        drop(self.lock.take());
        fs::remove_file(self.dir.join(LOCK))?;
        fs::remove_dir(&self.dir)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recovery_queue_and_completion() {
        let root = tempfile::tempdir().unwrap();
        let job = begin(root.path(), &Settings::default()).unwrap();
        let dir = job.dir.clone();
        fs::write(dir.join("primary.wav"), core::wav(&[0.1; 16_000])).unwrap();
        assert!(list(root.path()).unwrap().is_empty());
        assert!(claim(&dir).is_err());
        drop(job);
        assert_eq!(list(root.path()).unwrap().len(), 1);
        let job = claim(&dir).unwrap();
        assert_eq!(job.recover().unwrap(), dir.join("primary.wav"));
        job.finish("тест").unwrap();
        assert_eq!(fs::read_to_string(dir.join(RESULT)).unwrap(), "тест");
        assert!(list(root.path()).unwrap().is_empty());
        assert!(all(root.path()).unwrap().is_empty()); // locked
        assert!(dir.join("primary.wav").exists());
        drop(job);
        assert!(all(root.path()).unwrap()[0].completed());
        let job = claim(&dir).unwrap();
        job.remove().unwrap();
        assert!(!dir.exists());
    }
    #[test]
    fn never_delete_unknown_files() {
        let root = tempfile::tempdir().unwrap();
        let job = begin(root.path(), &Settings::default()).unwrap();
        let file = job.dir.join("personal.txt");
        fs::write(&file, "keep").unwrap();
        assert!(job.remove().is_err());
        assert!(file.exists());
    }
}
