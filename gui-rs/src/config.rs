//! Layered, non-executable configuration compatible with lib/common.fish.
use fs2::FileExt;
use std::{
    collections::{BTreeMap, HashMap},
    env,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};
use tempfile::NamedTempFile;

fn home() -> PathBuf {
    env::var_os("HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_default()
}
fn env_path(name: &str, default: PathBuf) -> PathBuf {
    env::var_os(name)
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or(default)
}
pub fn user_conf() -> PathBuf {
    env_path("XDG_CONFIG_HOME", home().join(".config")).join("whisper-dictate/dictate.conf")
}
fn sys_conf() -> PathBuf {
    env_path(
        "WHISPER_DICTATE_SYSCONFDIR",
        PathBuf::from("/etc/whisper-dictate"),
    )
    .join("dictate.conf")
}
fn state_path(home: &Path, xdg: Option<PathBuf>) -> PathBuf {
    xdg.filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| home.join(".local/state"))
        .join("dictate")
}
pub fn state_dir() -> PathBuf {
    state_path(&home(), env::var_os("XDG_STATE_HOME").map(PathBuf::from))
}

/// Returns the exact RHS (excluding line terminator) of a matching assignment.
fn assignment<'a>(line: &'a str, key: &str) -> Option<(&'a str, &'a str)> {
    let (lhs, rhs) = line.split_once('=')?;
    if lhs.trim() == key {
        Some((&line[..lhs.len() + 1], rhs))
    } else {
        None
    }
}
fn raw_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines()
        .filter_map(|line| assignment(line, key).map(|(_, rhs)| rhs))
        .last()
}
fn unquote_expand(raw: &str, home: &str) -> String {
    let mut value = raw.trim();
    for q in ['"', '\''] {
        if value.len() >= 2 && value.starts_with(q) && value.ends_with(q) {
            value = &value[1..value.len() - 1];
        }
    }
    let expanded = if value == "~" {
        home.to_owned()
    } else if let Some(tail) = value.strip_prefix("~/") {
        format!("{home}/{tail}")
    } else {
        value.to_owned()
    };
    expanded.replace("$HOME", home)
}
fn file_get(text: &str, key: &str, home: &str) -> Option<String> {
    raw_value(text, key)
        .map(|v| unquote_expand(v, home))
        .filter(|v| !v.is_empty())
}

// Track only user-config keys actually observed by this GUI. Saving a field must
// not silently replace a new value set by another editor since it was loaded.
// Keys not involved in a save are always merged from the latest disk contents.
type Baselines = HashMap<(PathBuf, String), Option<String>>;
fn baselines() -> &'static Mutex<Baselines> {
    static BASELINES: OnceLock<Mutex<Baselines>> = OnceLock::new();
    BASELINES.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn get(key: &str, fallback: &str) -> String {
    if !valid_key(key) {
        return fallback.to_owned();
    }
    let path = user_conf();
    // Never use a key as a path. Reject relative environment roots, symlinks,
    // and special files (FIFOs/devices) when reading the known configuration.
    let user = if path.is_absolute() {
        snapshot(&path).ok().map(|s| s.content)
    } else {
        None
    };
    if let Some(ref data) = user {
        if let Ok(mut seen) = baselines().lock() {
            seen.insert(
                (path, key.to_owned()),
                raw_value(data, key).map(str::to_owned),
            );
        }
    }
    if let Ok(v) = env::var(format!("DICTATE_{key}")) {
        if !v.is_empty() {
            return v;
        }
    }
    let home = home().to_string_lossy().into_owned();
    if let Some(v) = user.as_deref().and_then(|v| file_get(v, key, &home)) {
        return v;
    }
    let system = sys_conf();
    if system.is_absolute() {
        if let Ok(data) = snapshot(&system) {
            if let Some(v) = file_get(&data.content, key, &home) {
                return v;
            }
        }
    }
    fallback.to_owned()
}

fn valid_key(key: &str) -> bool {
    let mut bytes = key.bytes();
    matches!(bytes.next(), Some(b'a'..=b'z' | b'A'..=b'Z' | b'_'))
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}
fn validate(changes: &[(String, String)]) -> Result<BTreeMap<&str, &str>, String> {
    let mut valid = BTreeMap::new();
    for (key, value) in changes {
        if !valid_key(key) {
            return Err("Недопустимый ключ конфигурации".into());
        }
        if value.chars().any(char::is_control) {
            return Err(format!(
                "{key}: переносы строк и управляющие символы запрещены"
            ));
        }
        valid.insert(key.as_str(), value.as_str());
    }
    Ok(valid)
}
fn encode(value: &str) -> String {
    // Fish removes an outer pair of double quotes, then an outer pair of
    // single quotes. Its parser is not shell syntax; a single-quoted wrapper
    // safely preserves leading/trailing whitespace and literal outer quotes.
    if value.trim() != value
        || (value.len() >= 2
            && ((value.starts_with('\'') && value.ends_with('\''))
                || (value.starts_with('"') && value.ends_with('"'))))
    {
        format!("'{value}'")
    } else {
        value.to_owned()
    }
}
fn replace_rhs(prefix: &str, rhs: &str, value: &str) -> String {
    let left = rhs.len() - rhs.trim_start().len();
    let right = if left == rhs.len() {
        0
    } else {
        rhs.len() - rhs.trim_end().len()
    };
    format!(
        "{prefix}{}{value}{}",
        &rhs[..left],
        &rhs[rhs.len() - right..]
    )
}
fn merge(old: &str, changes: &BTreeMap<&str, &str>) -> String {
    let mut lines: Vec<String> = old.split_inclusive('\n').map(str::to_owned).collect();
    let newline = if old.lines().next().is_some()
        && old
            .split_once('\n')
            .map_or(false, |(line, _)| line.ends_with('\r'))
    {
        "\r\n"
    } else {
        "\n"
    };
    for (&key, &value) in changes {
        let encoded = encode(value);
        let found = lines
            .iter()
            .rposition(|line| assignment(line.trim_end_matches(['\r', '\n']), key).is_some());
        if let Some(i) = found {
            let line = &lines[i];
            let body = line.trim_end_matches(['\r', '\n']);
            let (prefix, rhs) = assignment(body, key).expect("located assignment");
            lines[i] = format!(
                "{}{}",
                replace_rhs(prefix, rhs, &encoded),
                &line[body.len()..]
            );
        } else {
            if let Some(last) = lines.last_mut() {
                if !last.ends_with('\n') {
                    last.push_str(newline);
                }
            }
            lines.push(format!("{key}={encoded}{newline}"));
        }
    }
    lines.concat()
}

fn err(action: &str, e: impl std::fmt::Display) -> String {
    format!("{action}: {e}")
}
fn same_file(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}
fn same_version(a: &Metadata, b: &Metadata) -> bool {
    same_file(a, b)
        && a.len() == b.len()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
}
fn regular(path: &Path) -> Result<Option<Metadata>, String> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => Ok(Some(m)),
        Ok(_) => Err("Ожидался обычный файл (символические ссылки запрещены)".into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(err("Не удалось проверить файл", e)),
    }
}
struct Snapshot {
    content: String,
    meta: Option<Metadata>,
}
fn snapshot(path: &Path) -> Result<Snapshot, String> {
    let Some(initial) = regular(path)? else {
        return Ok(Snapshot {
            content: String::new(),
            meta: None,
        });
    };
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| err("Не удалось открыть конфигурацию", e))?;
    let opened = file
        .metadata()
        .map_err(|e| err("Не удалось проверить конфигурацию", e))?;
    if !opened.is_file() || !same_version(&initial, &opened) {
        return Err("Конфигурация изменилась во время чтения".into());
    }
    let mut content = String::new();
    file.read_to_string(&mut content)
        .map_err(|e| err("Не удалось прочитать конфигурацию UTF-8", e))?;
    let current = regular(path)?.ok_or("Конфигурация исчезла во время чтения")?;
    if !same_version(&opened, &current) {
        return Err("Конфигурация изменилась во время чтения".into());
    }
    Ok(Snapshot {
        content,
        meta: Some(current),
    })
}
fn ensure_parent(path: &Path) -> Result<&Path, String> {
    let parent = path.parent().ok_or("Не указан каталог конфигурации")?;
    let mut builder = fs::DirBuilder::new();
    builder
        .recursive(true)
        .mode(0o700)
        .create(parent)
        .map_err(|e| err("Не удалось создать каталог конфигурации", e))?;
    let meta = fs::symlink_metadata(parent)
        .map_err(|e| err("Не удалось проверить каталог конфигурации", e))?;
    if !meta.is_dir() {
        return Err("Каталог конфигурации не должен быть символической ссылкой".into());
    }
    Ok(parent)
}
fn acquire_lock(path: &Path) -> Result<File, String> {
    let lock = path.with_extension("conf.lock");
    regular(&lock)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&lock)
        .map_err(|e| err("Не удалось открыть блокировку конфигурации", e))?;
    let opened = file
        .metadata()
        .map_err(|e| err("Не удалось проверить блокировку", e))?;
    let current = regular(&lock)?.ok_or("Файл блокировки исчез")?;
    if !same_file(&opened, &current) {
        return Err("Файл блокировки был заменён".into());
    }
    file.lock_exclusive()
        .map_err(|e| err("Не удалось заблокировать конфигурацию", e))?;
    let current = regular(&lock)?.ok_or("Файл блокировки исчез")?;
    if !same_file(&opened, &current) {
        return Err("Файл блокировки был заменён".into());
    }
    Ok(file)
}
fn save_at(path: &Path, changes: &[(String, String)], check_baseline: bool) -> Result<(), String> {
    let valid = validate(changes)?;
    if valid.is_empty() {
        return Ok(());
    }
    if !path.is_absolute() {
        return Err(
            "Нужен абсолютный путь к пользовательскому конфигу (HOME/XDG_CONFIG_HOME)".into(),
        );
    }
    let parent = ensure_parent(path)?;
    let _lock = acquire_lock(path)?;
    let old = snapshot(path)?;
    let mut seen = if check_baseline {
        Some(
            baselines()
                .lock()
                .map_err(|_| "Не удалось проверить изменения конфигурации")?,
        )
    } else {
        None
    };
    if let Some(ref seen) = seen {
        for &key in valid.keys() {
            if let Some(previous) = seen.get(&(path.to_path_buf(), key.to_owned())) {
                if previous.as_deref() != raw_value(&old.content, key) {
                    return Err(format!(
                        "{key} изменён извне. Обновите настройки перед сохранением."
                    ));
                }
            }
        }
    }
    let merged = merge(&old.content, &valid);
    let mut tmp =
        NamedTempFile::new_in(parent).map_err(|e| err("Не удалось создать временный файл", e))?;
    tmp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))
        .map_err(|e| err("Не удалось установить права 0600", e))?;
    tmp.write_all(merged.as_bytes())
        .map_err(|e| err("Не удалось записать конфигурацию", e))?;
    tmp.as_file()
        .sync_all()
        .map_err(|e| err("Не удалось синхронизировать временный файл", e))?;
    let latest = snapshot(path)?;
    let same_meta = match (&old.meta, &latest.meta) {
        (None, None) => true,
        (Some(a), Some(b)) => same_version(a, b),
        _ => false,
    };
    if !same_meta || old.content != latest.content {
        return Err("Конфигурация изменена извне; повторите после обновления настроек".into());
    }
    // Atomic replacement, never opening/truncating the target for writing. The
    // lock coordinates cooperating GUI processes; external editors have a tiny
    // unavoidable race between this last consistency check and rename.
    if old.meta.is_none() {
        tmp.persist_noclobber(path)
            .map_err(|e| err("Не удалось создать конфигурацию", e.error))?;
    } else {
        tmp.persist(path)
            .map_err(|e| err("Не удалось заменить конфигурацию", e.error))?;
    }
    if let Some(ref mut seen) = seen {
        for &key in valid.keys() {
            seen.insert(
                (path.to_path_buf(), key.to_owned()),
                raw_value(&merged, key).map(str::to_owned),
            );
        }
    }
    File::open(parent)
        .and_then(|dir| dir.sync_all())
        .map_err(|e| err("Файл сохранён, но каталог не синхронизирован", e))?;
    Ok(())
}

/// Save the changed fields only; system configuration and secrets remain intact.
pub fn save(changes: &[(String, String)]) -> Result<(), String> {
    save_at(&user_conf(), changes, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::fs::symlink, sync::Arc, thread};
    fn edits(values: &[(&str, &str)]) -> Vec<(String, String)> {
        values
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }
    #[test]
    fn dictate_state_path_defaults_and_xdg_override() {
        let home = Path::new("/home/u");
        assert_eq!(
            state_path(home, None),
            PathBuf::from("/home/u/.local/state/dictate")
        );
        assert_eq!(
            state_path(home, Some(PathBuf::new())),
            PathBuf::from("/home/u/.local/state/dictate")
        );
        assert_eq!(
            state_path(home, Some(PathBuf::from("/run/user/state"))),
            PathBuf::from("/run/user/state/dictate")
        );
        assert_eq!(get("../../secrets.env", "fallback"), "fallback");
    }
    #[test]
    fn parses_fish_semantics() {
        let s = "# A=wrong\r\n A = first \r\nA='~/dir=$HOME'  \r\nB=ok\nB= '' \r\nC=\"'foo'\"\nD=a # comment";
        assert_eq!(
            file_get(s, "A", "/home/u").as_deref(),
            Some("/home/u/dir=/home/u")
        );
        assert_eq!(file_get(s, "B", "/home/u"), None);
        assert_eq!(file_get(s, "C", "/home/u").as_deref(), Some("foo"));
        assert_eq!(file_get(s, "D", "/home/u").as_deref(), Some("a # comment"));
    }
    #[test]
    fn preserves_duplicates_comments_spaces_and_crlf() {
        let old = "# header\r\nA=older\r\n A  =  old=one  \r\n# footer";
        let c = edits(&[("A", "new=two"), ("B", " x ")]);
        let result = merge(old, &validate(&c).unwrap());
        assert_eq!(
            result,
            "# header\r\nA=older\r\n A  =  new=two  \r\n# footer\r\nB=' x '\r\n"
        );
        assert_eq!(file_get(&result, "B", "/h").as_deref(), Some(" x "));
        for value in ["\"quoted\"", "'quoted'", "", "a=b", " # x "] {
            assert_eq!(unquote_expand(&encode(value), "/h"), value);
        }
    }
    #[test]
    fn creates_mode_600_and_rejects_bad_inputs() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("sub/dictate.conf");
        save_at(&p, &edits(&[("A", "b")]), false).unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "A=b\n");
        assert_eq!(
            fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(save_at(&p, &edits(&[("A", "b\nc")]), false).is_err());
        assert!(save_at(&p, &edits(&[("BAD=K", "x")]), false).is_err());
        assert_eq!(fs::read_to_string(&p).unwrap(), "A=b\n");
    }
    #[test]
    fn rejects_symlinks_and_non_files() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("dictate.conf");
        let target = d.path().join("target");
        fs::write(&target, "A=secret\n").unwrap();
        symlink(&target, &p).unwrap();
        assert!(save_at(&p, &edits(&[("A", "x")]), false).is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "A=secret\n");
        fs::remove_file(&p).unwrap();
        fs::remove_file(p.with_extension("conf.lock")).unwrap();
        symlink(&target, p.with_extension("conf.lock")).unwrap();
        assert!(save_at(&p, &edits(&[("A", "x")]), false).is_err());
    }
    #[test]
    fn detects_external_target_change() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("dictate.conf");
        fs::write(&p, "A=old\nB=other\n").unwrap();
        baselines()
            .lock()
            .unwrap()
            .insert((p.clone(), "A".into()), Some("old".into()));
        fs::write(&p, "A=external\nB=other\n").unwrap();
        assert!(save_at(&p, &edits(&[("A", "new")]), true).is_err());
        assert_eq!(fs::read_to_string(&p).unwrap(), "A=external\nB=other\n");
    }
    #[test]
    fn competing_writers_merge_disjoint_fields() {
        let d = tempfile::tempdir().unwrap();
        let p = Arc::new(d.path().join("dictate.conf"));
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let p = p.clone();
                thread::spawn(move || {
                    save_at(&p, &[(format!("K{i}"), i.to_string())], false).unwrap();
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let text = fs::read_to_string(p.as_ref()).unwrap();
        for i in 0..8 {
            assert_eq!(
                raw_value(&text, &format!("K{i}")),
                Some(i.to_string().as_str())
            );
        }
    }
}
