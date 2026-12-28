//! Heuristic only. Local Nata backends are user-modified; never execute them to detect support.
use std::{
    collections::BTreeSet,
    env, fs,
    path::{Path, PathBuf},
    sync::OnceLock,
};
const FIELDS: &[&str] = &[
    "CLOUD_URL",
    "POLISH",
    "POLISH_MODEL",
    "POLISH_TIMEOUT",
    "POLISH_KEY_FILE",
    "POLISH_RULES_FILE",
    "POLISH_RULES_AUTO_FILE",
    "POLISH_LEARN",
    "POLISH_LEARN_EVERY",
    "POLISH_LEARN_TARGET",
    "POLISH_AUTO_SWITCH",
    "POLISH_MIN_WORDS",
    "POLISH_MIN_CHARS",
    "POLISH_LEARN_MAX_PAIRS",
    "STT_QUIET_MEAN",
    "STT_QUIET_TARGET",
    "STT_QUIET_MAX_GAIN",
    "WHISPER_FILTER",
    "RECORD_TARGET",
    "RECORD_FALLBACK_TARGET",
    "STREAMING",
];
fn read_code(p: &Path) -> Option<String> {
    let m = fs::metadata(p).ok()?;
    if !m.is_file() || m.len() > 2 * 1024 * 1024 {
        return None;
    }
    fs::read_to_string(p).ok()
}
fn detect() -> BTreeSet<&'static str> {
    let mut keys = BTreeSet::new();
    let dirs = env::var_os("PATH").unwrap_or_default();
    let Some(exe) = env::split_paths(&dirs)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("whisper-dictate"))
        .find(|p| p.is_file())
    else {
        return keys;
    };
    let real = fs::canonicalize(&exe).unwrap_or(exe);
    let mut candidates = vec![real.clone()];
    let mut libs: Vec<PathBuf> = Vec::new();
    if let Some(p) = env::var_os("WHISPER_DICTATE_LIBDIR") {
        libs.push(p.into());
    }
    if let Some(base) = real.parent().and_then(Path::parent) {
        libs.push(base.join("lib"));
        libs.push(base.join("lib/whisper-dictate"));
    }
    libs.push("/usr/lib/whisper-dictate".into());
    for d in libs {
        for f in ["stt.fish", "polish.fish", "audio.fish", "dictate.fish"] {
            candidates.push(d.join(f));
        }
    }
    for p in candidates {
        if let Some(src) = read_code(&p) {
            for line in src.lines().map(str::trim).filter(|s| !s.starts_with('#')) {
                for word in line.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
                    if let Some(&key) = FIELDS.iter().find(|k| **k == word) {
                        keys.insert(key);
                    }
                }
            }
        }
    }
    keys
}
pub fn has(key: &str) -> bool {
    static CACHE: OnceLock<BTreeSet<&'static str>> = OnceLock::new();
    CACHE.get_or_init(detect).contains(key)
}
