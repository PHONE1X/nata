//! User-invoked, non-elevated native updater. No command shell or downloaded
//! installer is executed. Stages an EXE beside the running EXE before exit.
#[cfg(any(windows, test))]
use std::path::{Path, PathBuf};

#[cfg(any(windows, test))]
fn valid_sha(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(any(windows, test))]
fn backup_path(target: &Path, nonce: &str) -> PathBuf {
    let mut name = target.as_os_str().to_os_string();
    name.push(".old");
    let plain = PathBuf::from(&name);
    if !plain.exists() {
        return plain;
    }
    name.push("-");
    name.push(nonce);
    PathBuf::from(name)
}

#[cfg(windows)]
mod native {
    use super::*;
    use crate::updater::verify_exe;
    use serde::{Deserialize, Serialize};
    use std::{
        fs,
        io::{self, Write},
        os::windows::{ffi::OsStringExt, process::CommandExt},
        process::Command,
        thread,
        time::{Duration, Instant},
    };
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
        System::Threading::{
            CREATE_NO_WINDOW, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW, WaitForSingleObject,
        },
    };

    const FLAG: &str = "--internal-apply-update";
    const STATUS: &str = "apply-status.txt";
    const HELPER: &str = "nata-update-helper.exe";

    #[derive(Serialize, Deserialize)]
    struct Plan {
        pid: u32,
        target: PathBuf,
        staged: PathBuf,
        download: PathBuf,
        sha: String,
        old_sha: String,
    }

    fn fail(e: impl std::fmt::Display) -> String {
        e.to_string()
    }
    fn root() -> Result<PathBuf, String> {
        Ok(
            PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("Нет LOCALAPPDATA")?)
                .join("Nata")
                .join("updates"),
        )
    }
    fn check(path: &Path, sha: &str) -> Result<(), String> {
        if !valid_sha(sha) || !verify_exe(path)?.eq_ignore_ascii_case(sha) {
            return Err("SHA-256 EXE не совпадает".into());
        }
        Ok(())
    }
    fn status_at(root: &Path, msg: &str) -> Result<(), String> {
        let mut f = tempfile::NamedTempFile::new_in(root).map_err(fail)?;
        f.write_all(msg.as_bytes()).map_err(fail)?;
        f.as_file().sync_all().map_err(fail)?;
        f.persist(root.join(STATUS)).map_err(fail)?;
        Ok(())
    }
    pub fn status() -> Option<String> {
        let path = root().ok()?.join(STATUS);
        if fs::metadata(&path).ok()?.len() > 32768 {
            return None;
        }
        fs::read_to_string(path).ok()
    }
    // Read-only, returns a protected process handle and verifies the parent image.
    struct Parent(HANDLE);
    impl Drop for Parent {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
    fn parent_of(plan: &Plan) -> Result<Parent, String> {
        if plan.pid == std::process::id() || plan.pid == 0 {
            return Err("Неверный PID".into());
        }
        let h =
            unsafe { OpenProcess(0x0010_0000 | PROCESS_QUERY_LIMITED_INFORMATION, 0, plan.pid) };
        if h.is_null() {
            return Err("Не удалось открыть завершаемый Nata".into());
        }
        let parent = Parent(h);
        let mut path = vec![0u16; 32768];
        let mut len = path.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(h, 0, path.as_mut_ptr(), &mut len) };
        if ok == 0 {
            return Err(fail(io::Error::last_os_error()));
        }
        let path = PathBuf::from(std::ffi::OsString::from_wide(&path[..len as usize]));
        if fs::canonicalize(path).map_err(fail)? != fs::canonicalize(&plan.target).map_err(fail)? {
            return Err("PID не принадлежит указанному EXE".into());
        }
        Ok(parent)
    }

    // Only the GUI, after explicit user approval and while idle, calls this.
    // The returned success means the helper is holding the *live* parent handle
    // and is ready to wait; the caller must then exit normally, not spawn again.
    pub fn launch(downloaded_exe: &Path, expected_sha: &str) -> Result<(), String> {
        let updates = fs::canonicalize(root()?).map_err(fail)?;
        let download = fs::canonicalize(downloaded_exe).map_err(fail)?;
        if !download.starts_with(&updates)
            || download.file_name().and_then(|n| n.to_str()) != Some("nata-windows.exe")
        {
            return Err(
                "Автозамена допустима только для portable EXE из каталога обновлений".into(),
            );
        }
        check(&download, expected_sha)?;
        let target = fs::canonicalize(std::env::current_exe().map_err(fail)?).map_err(fail)?;
        let target_dir = target.parent().ok_or("Нет каталога приложения")?;
        if target == download || target.starts_with(&updates) {
            return Err("Запустите установленную/портативную Nata вне каталога обновлений".into());
        }
        let old_sha = verify_exe(&target)?;
        // Fail before quitting if the target directory is not writable.
        let mut staged = tempfile::Builder::new()
            .prefix("nata-new-")
            .suffix(".exe")
            .tempfile_in(target_dir)
            .map_err(|e| format!("Нет прав на замену EXE: {e}"))?;
        let mut src = fs::File::open(&download).map_err(fail)?;
        io::copy(&mut src, &mut staged).map_err(fail)?;
        staged.as_file().sync_all().map_err(fail)?;
        check(staged.path(), expected_sha)?;
        let stage = tempfile::Builder::new()
            .prefix("apply-")
            .tempdir_in(download.parent().unwrap())
            .map_err(fail)?;
        let helper = stage.path().join(HELPER);
        fs::copy(&target, &helper).map_err(fail)?;
        check(&helper, &old_sha)?;
        let (file, staged_path) = staged.keep().map_err(fail)?;
        drop(file);
        let plan = Plan {
            pid: std::process::id(),
            target,
            staged: staged_path.clone(),
            download,
            sha: expected_sha.to_ascii_lowercase(),
            old_sha,
        };
        let res = (|| {
            let bytes = serde_json::to_vec(&plan).map_err(fail)?;
            fs::write(stage.path().join("plan.json"), bytes).map_err(fail)?;
            status_at(&updates, "Ожидание завершения Nata…")?;
            let mut child = Command::new(&helper)
                .arg(FLAG)
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
                .map_err(fail)?;
            let start = Instant::now();
            while !stage.path().join("ready").is_file() {
                if child.try_wait().map_err(fail)?.is_some() {
                    return Err(status().unwrap_or("Помощник обновления не запустился".into()));
                }
                if start.elapsed() >= Duration::from_secs(8) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("Помощник обновления не подтвердил готовность".into());
                }
                thread::sleep(Duration::from_millis(50));
            }
            // Keep the copied helper and its plan until it finishes. Its own EXE
            // cannot be deleted while running on Windows.
            let _retained = stage.keep();
            Ok(())
        })();
        if res.is_err() {
            let _ = fs::remove_file(staged_path);
        }
        res
    }

    fn rename_retry(from: &Path, to: &Path) -> Result<(), String> {
        let t = Instant::now();
        loop {
            match fs::rename(from, to) {
                Ok(()) => return Ok(()),
                Err(e) if t.elapsed() < Duration::from_secs(6) => {
                    // Not elevated; tolerate a short-lived Defender or sharing lock.
                    let _ = e;
                    thread::sleep(Duration::from_millis(150));
                }
                Err(e) => return Err(format!("{} → {}: {e}", from.display(), to.display())),
            }
        }
    }

    fn run(stage: &Path, updates: &Path, helper: &Path) -> Result<(), String> {
        let plan_file = stage.join("plan.json");
        if fs::metadata(&plan_file).map_err(fail)?.len() > 65536 {
            return Err("Слишком большой план".into());
        }
        let p: Plan = serde_json::from_slice(&fs::read(plan_file).map_err(fail)?).map_err(fail)?;
        let parent = parent_of(&p)?;
        if !valid_sha(&p.old_sha)
            || !valid_sha(&p.sha)
            || !p.download.starts_with(updates)
            || p.download.file_name().and_then(|n| n.to_str()) != Some("nata-windows.exe")
            || p.staged.parent() != p.target.parent()
            || !p
                .staged
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("nata-new-") && n.ends_with(".exe"))
            || p.staged == p.target
            || p.target.starts_with(updates)
        {
            return Err("Некорректный план обновления".into());
        }
        check(helper, &p.old_sha)?;
        check(&p.target, &p.old_sha)?;
        check(&p.staged, &p.sha)?;
        fs::write(stage.join("ready"), b"ready").map_err(fail)?;
        if unsafe { WaitForSingleObject(parent.0, 45000) } != WAIT_OBJECT_0 {
            let _ = fs::remove_file(&p.staged);
            return Err("Nata не завершилась за 45 секунд, обновление отменено".into());
        }
        let nonce = stage
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("Неверный каталог")?;
        let old = backup_path(&p.target, nonce);
        let attempt = (|| {
            // Verify again after the wait; never replace a different original.
            check(&p.target, &p.old_sha)?;
            check(&p.staged, &p.sha)?;
            // Copy and verify the backup while the original is still at its
            // original path. Same-volume rename replaces it in one step; there
            // is no period in which the installed EXE has no path.
            let mut backup = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&old)
                .map_err(fail)?;
            let backed_up = (|| {
                io::copy(&mut fs::File::open(&p.target).map_err(fail)?, &mut backup)
                    .map_err(fail)?;
                backup.sync_all().map_err(fail)?;
                check(&old, &p.old_sha)
            })();
            drop(backup);
            if let Err(e) = backed_up {
                let _ = fs::remove_file(&old);
                return Err(e);
            }
            if let Err(e) = rename_retry(&p.staged, &p.target) {
                return Err(format!("Замена не удалась: {e}. Резерв: {}", old.display()));
            }
            // If CreateProcess itself fails, roll back. Successful spawn is not
            // proof of application startup, so retain backup for manual rollback.
            if let Err(e) = check(&p.target, &p.sha).and_then(|_| {
                status_at(
                    updates,
                    &format!(
                        "Запуск обновления. Резерв предыдущей версии: {}",
                        old.display()
                    ),
                )?;
                Command::new(&p.target).spawn().map(|_| ()).map_err(fail)
            }) {
                let recovered = rename_retry(&old, &p.target);
                return Err(format!(
                    "Новый EXE не запущен: {e}. Восстановление: {recovered:?}. Резерв: {}",
                    old.display()
                ));
            }
            Ok(())
        })();
        match attempt {
            Ok(()) => {
                let _ = status_at(
                    updates,
                    &format!(
                        "Обновление запущено. Резерв предыдущей версии: {}",
                        old.display()
                    ),
                );
                Ok(())
            }
            Err(err) => {
                let message = format!("{err}\nСкачанный EXE: {}", p.download.display());
                let _ = status_at(updates, &message);
                // Relaunch only if the old executable was actually restored or
                // original remained unchanged. Never launch an unknown binary.
                if check(&p.target, &p.old_sha).is_ok() {
                    let _ = Command::new(&p.target).spawn();
                }
                Err(message)
            }
        }
    }

    pub fn maybe_run_helper() -> Option<i32> {
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        if args.first().and_then(|a| a.to_str()) != Some(FLAG) {
            return None;
        }
        let result = (|| {
            if args.len() != 1 {
                return Err("Неверные аргументы помощника".into());
            }
            let updates = fs::canonicalize(root()?).map_err(fail)?;
            let helper = fs::canonicalize(std::env::current_exe().map_err(fail)?).map_err(fail)?;
            let stage = helper.parent().ok_or("Нет каталога помощника")?;
            if !helper.starts_with(&updates)
                || helper.file_name().and_then(|n| n.to_str()) != Some(HELPER)
                || !stage
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("apply-"))
            {
                return Err("Недопустимый путь помощника".into());
            }
            run(stage, &updates, &helper)
        })();
        Some(match result {
            Ok(()) => 0,
            Err(e) => {
                if let Ok(root) = root() {
                    let _ = status_at(&root, &e);
                }
                1
            }
        })
    }
}

#[cfg(windows)]
pub use native::{launch, maybe_run_helper, status};

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn digest_and_backup_paths() {
        assert!(valid_sha(&"ab".repeat(32)));
        assert!(!valid_sha(&"z".repeat(64)));
        assert!(!valid_sha("abc"));
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("Nata with spaces.exe");
        let p = backup_path(&target, "apply-fixture");
        assert_eq!(
            p.file_name().unwrap().to_str().unwrap(),
            "Nata with spaces.exe.old"
        );
        std::fs::write(&p, b"old").unwrap();
        assert_ne!(p, backup_path(&target, "apply-fixture"));
        assert_eq!(std::fs::read(p).unwrap(), b"old");
    }
}
