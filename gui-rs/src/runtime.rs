//! Bounded Linux subprocess and local-only service adapters. Call from worker threads.
use std::{
    collections::BTreeSet,
    fs::OpenOptions,
    io::{self, Read, Seek, SeekFrom, Write},
    net::{SocketAddr, TcpStream},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{MetadataExt, OpenOptionsExt},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const TEXT_LIMIT: usize = 256 * 1024;
const DUMP_LIMIT: usize = 8 * 1024 * 1024;
const KEY_SLOTS: [&str; 2] = ["openrouter", "gemini"];

struct Output {
    status: ExitStatus,
    stdout: Zeroizing<Vec<u8>>,
    stderr: Zeroizing<Vec<u8>>,
}

fn nonblocking(fd: &impl AsRawFd) -> io::Result<()> {
    // SAFETY: fd is borrowed from a live owned pipe; fcntl changes its flags only.
    let fd = fd.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
fn read_pipe(r: &mut impl Read, out: &mut Vec<u8>, limit: usize) -> io::Result<()> {
    let mut buffer = Zeroizing::new([0u8; 8192]);
    // Cap each iteration to guarantee progress of the time and exit checks.
    for _ in 0..16 {
        match r.read(&mut *buffer) {
            Ok(0) => break,
            Ok(n) if out.len() + n <= limit => out.extend_from_slice(&buffer[..n]),
            Ok(_) => return Err(io::Error::new(io::ErrorKind::InvalidData, "output limit")),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
fn run(
    cmd: &str,
    args: &[&str],
    input: Option<&[u8]>,
    timeout: Duration,
    limit: usize,
) -> Result<Output, String> {
    let mut child = Command::new(cmd)
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("SYSTEMD_PAGER", "cat")
        .env("SYSTEMD_COLORS", "0")
        .process_group(0)
        .spawn()
        .map_err(|e| format!("Не удалось запустить {cmd}: {e}"))?;
    let pid = child.id();
    let mut stdout = child.stdout.take().expect("stdout pipe");
    let mut stderr = child.stderr.take().expect("stderr pipe");
    let mut stdin = child.stdin.take();
    let result = (|| {
        nonblocking(&stdout).map_err(|_| "Ошибка stdout".to_string())?;
        nonblocking(&stderr).map_err(|_| "Ошибка stderr".to_string())?;
        if let Some(ref pipe) = stdin {
            nonblocking(pipe).map_err(|_| "Ошибка stdin".to_string())?;
        }
        let deadline = Instant::now() + timeout;
        let mut out = Zeroizing::new(Vec::new());
        let mut err = Zeroizing::new(Vec::new());
        let mut sent = 0;
        loop {
            if Instant::now() >= deadline {
                return Err("Превышено время ожидания команды".into());
            }
            if let Some(ref mut pipe) = stdin {
                let bytes = input.unwrap_or_default();
                if sent < bytes.len() {
                    match pipe.write(&bytes[sent..]) {
                        Ok(n) => sent += n,
                        Err(e)
                            if matches!(
                                e.kind(),
                                io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                            ) => {}
                        Err(_) => return Err("Команда не приняла данные через stdin".into()),
                    }
                }
                if sent == bytes.len() {
                    stdin.take();
                }
            }
            read_pipe(&mut stdout, &mut out, limit)
                .map_err(|_| "Ошибка чтения или превышен лимит stdout".to_string())?;
            read_pipe(&mut stderr, &mut err, limit)
                .map_err(|_| "Ошибка чтения или превышен лимит stderr".to_string())?;
            if let Some(status) = child
                .try_wait()
                .map_err(|_| "Ошибка ожидания команды".to_string())?
            {
                read_pipe(&mut stdout, &mut out, limit)
                    .map_err(|_| "Ошибка чтения или превышен лимит stdout".to_string())?;
                read_pipe(&mut stderr, &mut err, limit)
                    .map_err(|_| "Ошибка чтения или превышен лимит stderr".to_string())?;
                if input.is_some_and(|bytes| sent != bytes.len()) {
                    return Err("Команда завершилась до приёма данных".into());
                }
                return Ok(Output {
                    status,
                    stdout: out,
                    stderr: err,
                });
            }
            thread::sleep(Duration::from_millis(10));
        }
    })();
    if result.is_err() {
        // SAFETY: a new process group was assigned at spawn; kill its members on timeout/error.
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
        }
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

/// Avoid exposing credentials in diagnostics; intentionally redact complete sensitive lines.
fn screened(s: &str) -> String {
    s.lines()
        .map(|line| {
            let lower = line.to_ascii_lowercase();
            let marked = [
                "authorization:",
                "bearer ",
                "api_key",
                "api-key",
                "apikey",
                "token=",
                "token:",
                "secret=",
                "password=",
                "password:",
                "sk-or-",
                "sk-proj-",
                "aiza",
                ":fx",
                "ghp_",
                "github_pat_",
            ]
            .iter()
            .any(|m| lower.contains(*m));
            let suspicious = line
                .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_' | '+'))
                .any(|part| {
                    part.len() >= 30
                        && part.bytes().any(|b| b.is_ascii_digit())
                        && part.bytes().any(|b| b.is_ascii_alphabetic())
                });
            if marked || suspicious {
                "[скрыта потенциально секретная строка]".to_owned()
            } else {
                line.chars()
                    .filter(|c| !c.is_control() || *c == '\t')
                    .collect()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}
fn display(out: Output) -> Result<String, String> {
    let mut text = screened(&String::from_utf8_lossy(&out.stdout));
    let err = screened(&String::from_utf8_lossy(&out.stderr));
    if !err.is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&err);
    }
    if out.status.success() {
        Ok(text)
    } else if text.is_empty() {
        Err(format!("Команда завершилась: {}", out.status))
    } else {
        Err(text)
    }
}

fn safe_setup(args: &[&str]) -> bool {
    match args {
        ["status"] | ["test"] | ["last"] | ["gpu"] | ["plan"] | ["stt-models"] => true,
        ["accel" | "ollama" | "mt" | "whisper-models", "status"] => true,
        ["bind", "status"] | ["bind", "remove"] => true,
        ["auto", "local" | "cloud"] | ["stt-models", "--refresh"] => true,
        ["whisper-models", "download", "ggml-large-v3-turbo.bin"
        | "ggml-large-v3-turbo-q5_0.bin"
        | "ggml-large-v3.bin"
        | "ggml-medium.bin"
        | "ggml-small.bin"
        | "ggml-base.bin"
        | "ggml-tiny.bin"
        | "ggml-silero-v5.1.2.bin"] => true,
        ["bind", "apply", "--key", key] | ["bind", "apply", "--key", key, "--dry-run"] => {
            key.len() <= 128
                && !key.is_empty()
                && key
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b' ' | b'+' | b'_' | b'-'))
                && !key.starts_with('-')
        }
        ["qs", "ii" | "standalone", "status" | "install" | "remove"] => true,
        ["tinyasr", "install" | "status" | "uninstall"] => true,
        ["rupunct", "install" | "status" | "uninstall"] => true,
        _ => false,
    }
}
pub fn setup(args: &[&str]) -> Result<String, String> {
    if matches!(args, ["keys", "status" | "--list"]) {
        return key_status();
    }
    if !safe_setup(args) {
        return Err("Эта команда настройки не разрешена адаптером GUI".into());
    }
    if matches!(args, ["last"]) {
        if let Some(path) = configured_log_path() {
            if !valid_log_path(&path) || (path.exists() && open_log(&path).is_err()) {
                return Err("Небезопасный путь к журналу; чтение не выполнено".into());
            }
        }
    }
    let seconds = if matches!(args, ["auto", _] | ["whisper-models", "download", _] | ["tinyasr", "install"] | ["rupunct", "install"]) {
        1800
    } else if matches!(args, ["tinyasr", _] | ["rupunct", _]) {
        120
    } else {
        30
    };
    display(run(
        "whisper-dictate-setup",
        args,
        None,
        Duration::from_secs(seconds),
        TEXT_LIMIT,
    )?)
}
/// Ручной запуск сборки правил: whisper-dictate --learn-rules (обращается к Gemini).
pub fn learn_rules() -> Result<String, String> {
    let local = std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|h| h.join(".local/bin/whisper-dictate"))
        .filter(|p| p.is_file());
    let out = if let Some(p) = local {
        let ps = p.to_string_lossy().into_owned();
        run(&ps, &["--learn-rules"], None, Duration::from_secs(90), TEXT_LIMIT)?
    } else {
        run("whisper-dictate", &["--learn-rules"], None, Duration::from_secs(90), TEXT_LIMIT)?
    };
    display(out)
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct DictationState {
    pub active: bool,
    pub processing: bool,
    pub pending: u64,
    pub ready: u64,
    pub started_at: u64,
    pub target: String,
}

fn parse_nonneg(value: Option<&serde_json::Value>) -> u64 {
    value.and_then(|v| v.as_u64()).unwrap_or(0)
}

/// Чистый разбор states.json (общего файла с Quickshell). Битый/отсутствующий
/// файл означает «готова» и не должен ломать кнопку микрофона.
pub fn parse_dictation_state(raw: &str) -> DictationState {
    let Ok(root) = serde_json::from_str::<serde_json::Value>(raw) else {
        return DictationState::default();
    };
    let Some(d) = root.get("dictation").and_then(|v| v.as_object()) else {
        return DictationState::default();
    };
    let pending = parse_nonneg(d.get("pending"));
    let ready = parse_nonneg(d.get("ready"));
    DictationState {
        active: d.get("active").and_then(|v| v.as_bool()).unwrap_or(false),
        processing: d.get("processing").and_then(|v| v.as_bool()).unwrap_or(false)
            || pending > 0
            || ready > 0,
        pending,
        ready,
        started_at: parse_nonneg(d.get("startedAt")),
        target: d
            .get("target")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .chars()
            .take(200)
            .collect(),
    }
}

fn state_file_path() -> PathBuf {
    let raw = crate::config::get("STATE_FILE", "~/.local/state/quickshell/states.json");
    if let Some(tail) = raw.strip_prefix("~/") {
        std::env::var_os("HOME")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .map(|h| h.join(tail))
            .unwrap_or_else(|| PathBuf::from(raw))
    } else {
        PathBuf::from(raw)
    }
}

pub fn dictation_state() -> DictationState {
    let path = state_file_path();
    let Ok(meta) = std::fs::metadata(&path) else {
        return DictationState::default();
    };
    if !meta.is_file() || meta.len() > 512 * 1024 {
        return DictationState::default();
    }
    match std::fs::read_to_string(&path) {
        Ok(raw) => parse_dictation_state(&raw),
        Err(_) => DictationState::default(),
    }
}

/// Запускает `whisper-dictate --ui-toggle` отдельным процессом: кнопка мыши
/// должна работать и тогда, когда настройки закрыты/свёрнуты, а тяжёлая
/// обработка не блокирует интерфейс GTK.
pub fn toggle_dictation() -> Result<String, String> {
    let local = std::env::var_os("HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .map(|h| h.join(".local/bin/whisper-dictate"))
        .filter(|p| p.is_file());
    let prog = local
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "whisper-dictate".into());
    let mut child = Command::new(prog)
        .arg("--ui-toggle")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|e| format!("Не удалось запустить whisper-dictate: {e}"))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok("Команда диктовки запущена".into())
}

pub fn set_key(name: &str, value: String) -> Result<String, String> {
    set_key_with("whisper-dictate-setup", name, value)
}
fn set_key_with(command: &str, name: &str, value: String) -> Result<String, String> {
    let value = Zeroizing::new(value);
    if !KEY_SLOTS.contains(&name) {
        return Err("Неизвестный провайдер ключа".into());
    }
    if value.is_empty()
        || value.len() > 4096
        || value.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("Ключ должен состоять из одной непустой строки без пробелов".into());
    }
    // Never return child diagnostics for the secret-bearing operation.
    match run(
        command,
        &["key", name],
        Some(value.as_bytes()),
        Duration::from_secs(20),
        TEXT_LIMIT,
    ) {
        Ok(out) if out.status.success() => Ok(format!("{name}: ключ сохранён")),
        Ok(_) | Err(_) => Err(format!("{name}: не удалось сохранить ключ (вывод скрыт)")),
    }
}
fn key_status_text(out: &str) -> String {
    KEY_SLOTS
        .iter()
        .map(|slot| {
            format!(
                "{slot}: {}",
                if out.lines().any(|l| l.trim() == *slot) {
                    "сохранён (значение скрыто)"
                } else {
                    "не указан в списке"
                }
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}
pub fn key_status() -> Result<String, String> {
    let out = run(
        "whisper-dictate-setup",
        &["keys", "--list"],
        None,
        Duration::from_secs(15),
        TEXT_LIMIT,
    )
    .map_err(|_| "Не удалось получить список ключей (вывод скрыт)".to_string())?;
    if !out.status.success() {
        return Err("Не удалось получить список ключей (вывод скрыт)".into());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    // Exact slot names alone can reach the UI; never reproduce arbitrary names/values.
    if !text.lines().any(|line| {
        line.trim() == "Сохранённые имена ключей:"
            || line.trim() == "В кейринге пока ничего не сохранено."
    }) {
        return Err("Формат списка ключей не распознан (вывод скрыт)".into());
    }
    Ok(key_status_text(&text))
}
fn service(port: u16) -> Result<&'static str, String> {
    match port {
        19001 => Ok("gigaam-stt.service"),
        19002 => Ok("tinyasr-stt.service"),
        _ => Err("Неизвестный локальный STT-порт".into()),
    }
}
pub fn unit(port: u16, verb: &str) -> Result<String, String> {
    let service = service(port)?;
    if !matches!(verb, "start" | "stop" | "status") {
        return Err("Не разрешённая операция с юнитом".into());
    }
    // --lines=0 avoids showing the service's potentially sensitive journal.
    let out = run(
        "systemctl",
        &["--user", "--no-pager", "--lines=0", verb, service],
        None,
        Duration::from_secs(20),
        TEXT_LIMIT,
    )?;
    if verb == "status" && matches!(out.status.code(), Some(3 | 4)) {
        let msg = if out.status.code() == Some(3) {
            "неактивен"
        } else {
            "не найден"
        };
        return Ok(format!("{service}: {msg}"));
    }
    // Status shows command lines for arbitrary processes; return only curated state lines.
    if verb == "status" && out.status.success() {
        let text = String::from_utf8_lossy(&out.stdout);
        let state = text
            .lines()
            .find(|line| line.trim_start().starts_with("Active:"));
        return Ok(state.map_or_else(
            || format!("{service}: status успешно"),
            |line| format!("{service}\n{}", screened(line)),
        ));
    }
    if out.status.success() {
        Ok(format!("{service}: команда {verb} выполнена"))
    } else {
        Err(format!(
            "{service}: команда {verb} завершилась с ошибкой ({})",
            out.status
        ))
    }
}
fn http_status(data: &[u8]) -> Option<u16> {
    if !data.windows(4).any(|w| w == b"\r\n\r\n") {
        return None;
    }
    let first = data.split(|b| *b == b'\n').next()?;
    if !first.ends_with(b"\r") {
        return None;
    }
    let line = std::str::from_utf8(first).ok()?;
    let mut fields = line.split_ascii_whitespace();
    if !matches!(fields.next(), Some("HTTP/1.0" | "HTTP/1.1")) {
        return None;
    }
    fields
        .next()
        .filter(|s| s.len() == 3 && s.bytes().all(|b| b.is_ascii_digit()))?
        .parse()
        .ok()
}
fn valid_health_body(port: u16, bytes: &[u8]) -> bool {
    let Ok(data) = serde_json::from_slice::<serde_json::Value>(bytes) else { return false; };
    let ready = matches!(data.get("status").and_then(|s| s.as_str()), Some("ok" | "ready" | "healthy"))
        || data.get("ready").and_then(|v| v.as_bool()) == Some(true);
    ready && (port != 19002 || data.get("model").and_then(|v| v.as_str()) == Some("tinyasr-ru"))
}
fn health_check(addr: SocketAddr) -> Result<String, String> {
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(800))
        .map_err(|_| format!("{}: TCP недоступен", addr.port()))?;
    let tcp = |reason: &str| {
        Err(format!(
            "{}: TCP доступен; HTTP /health не подтверждён ({reason})",
            addr.port()
        ))
    };
    let deadline = Instant::now() + Duration::from_secs(2);
    stream
        .set_write_timeout(Some(Duration::from_millis(500)))
        .map_err(|_| "Не удалось установить таймаут HTTP".to_string())?;
    if stream.write_all(format!("GET /health HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nAccept: application/json\r\n\r\n").as_bytes()).is_err() { return tcp("ошибка запроса"); }
    let mut data = Vec::new();
    let mut buf = [0; 1024];
    while data.len() < 8192 {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return tcp("таймаут");
        }
        if stream.set_read_timeout(Some(remaining)).is_err() {
            return tcp("ошибка таймаута");
        }
        let n = match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => return tcp("нет HTTP-ответа"),
        };
        data.extend_from_slice(&buf[..n]);
        // Connection: close; a complete header is not a service identity.
    }
    if !data.windows(4).any(|w| w == b"\r\n\r\n") {
        return tcp("нет полных HTTP-заголовков");
    }
    let Some(status) = http_status(&data) else {
        return tcp("неверный HTTP-ответ");
    };
    if (200..300).contains(&status) {
        if data.len() >= 8192 { return tcp("слишком большой ответ /health"); }
        let offset = data.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        if !valid_health_body(addr.port(), &data[offset..]) {
            return tcp("нет подтверждения ожидаемой модели или готовности в JSON");
        }
        Ok(format!(
            "{}: HTTP /health подтвердился ({status}); тест распознавания не выполнялся",
            addr.port()
        ))
    } else {
        tcp(&format!("HTTP {status}"))
    }
}
pub fn health(port: u16) -> Result<String, String> {
    service(port)?;
    health_check(SocketAddr::from(([127, 0, 0, 1], port)))
}
fn parse_sources(raw: &[u8]) -> Result<Vec<String>, String> {
    let json: serde_json::Value =
        serde_json::from_slice(raw).map_err(|_| "Некорректный JSON от pw-dump".to_string())?;
    let nodes = json
        .as_array()
        .ok_or_else(|| "Неизвестный формат pw-dump".to_string())?;
    let mut names = BTreeSet::new();
    for node in nodes {
        if node["type"].as_str() != Some("PipeWire:Interface:Node") {
            continue;
        }
        let props = &node["info"]["props"];
        if !matches!(
            props["media.class"].as_str(),
            Some("Audio/Source" | "Audio/Source/Virtual")
        ) {
            continue;
        }
        if let Some(name) = props["node.name"].as_str() {
            if !name.is_empty() && name.len() <= 512 && !name.chars().any(|c| c.is_control()) {
                names.insert(name.to_owned());
            }
        }
    }
    Ok(names.into_iter().collect())
}
pub fn sources() -> Result<Vec<String>, String> {
    let out = run("pw-dump", &[], None, Duration::from_secs(5), DUMP_LIMIT)?;
    if !out.status.success() {
        return Err("Не удалось получить список аудиоисточников PipeWire".into());
    }
    parse_sources(&out.stdout)
}
fn valid_log_path(path: &Path) -> bool {
    path.is_absolute()
        && path.extension().and_then(|v| v.to_str()) == Some("log")
        && path.components().all(|c| match c {
            std::path::Component::RootDir => true,
            std::path::Component::Normal(part) => {
                let lower = part.to_string_lossy().to_ascii_lowercase();
                ![
                    "secret",
                    "credential",
                    "keyring",
                    "api-key",
                    "api_key",
                    "apikey",
                    "token",
                    "password",
                    ".ssh",
                    ".gnupg",
                    "keyfile",
                    "keys",
                ]
                .iter()
                .any(|marker| lower.contains(*marker))
            }
            _ => false,
        })
}
fn open_log(path: &Path) -> Result<std::fs::File, String> {
    if !valid_log_path(path) {
        return Err(
            "Путь к журналу должен быть абсолютным .log и не указывать на хранилище ключей".into(),
        );
    }
    let canonical = path
        .canonicalize()
        .map_err(|e| format!("Не удалось найти журнал диктовки: {e}"))?;
    if canonical != path || !valid_log_path(&canonical) {
        return Err("Символические ссылки в пути журнала не поддерживаются".into());
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)
        .map_err(|e| format!("Не удалось открыть журнал диктовки: {e}"))?;
    let meta = file
        .metadata()
        .map_err(|_| "Не удалось определить свойства журнала".to_string())?;
    // SAFETY: geteuid has no memory preconditions. Reject other owners and hard links.
    if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } || meta.nlink() != 1 {
        return Err("Журнал должен быть обычным файлом текущего пользователя без дополнительных жёстких ссылок".into());
    }
    Ok(file)
}
fn configured_log_path() -> Option<PathBuf> {
    let configured = crate::config::get("LOG_FILE", "");
    if configured.is_empty() {
        return None;
    }
    if let Some(tail) = configured.strip_prefix("~/") {
        return std::env::var_os("HOME")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .map(|p| p.join(tail));
    }
    Some(PathBuf::from(configured))
}
fn log_path() -> PathBuf {
    if let Some(path) = configured_log_path() {
        return path;
    }
    // Current GUI's XDG state directory, then upstream's historical fallback.
    let state = crate::config::state_dir().join("dictate.log");
    if state.exists() {
        return state;
    }
    std::env::var_os("HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .map(|home| home.join(".local/state/dictate/dictate.log"))
        .unwrap_or(state)
}
fn timestamped(line: &str) -> bool {
    let b = line.as_bytes();
    if b.len() < 20 {
        return false;
    }
    b[..20].iter().enumerate().all(|(i, v)| match i {
        4 | 7 => *v == b'-',
        10 | 19 => *v == b' ',
        13 | 16 => *v == b':',
        _ => v.is_ascii_digit(),
    })
}
pub fn log_tail() -> Result<String, String> {
    let mut file = open_log(&log_path())?;
    let len = file
        .metadata()
        .map_err(|_| "Не удалось определить размер журнала".to_string())?
        .len();
    let offset = len.saturating_sub(64 * 1024);
    file.seek(SeekFrom::Start(offset))
        .map_err(|_| "Ошибка чтения журнала".to_string())?;
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(64 * 1024)
        .read_to_end(&mut bytes)
        .map_err(|_| "Ошибка чтения журнала".to_string())?;
    let text = String::from_utf8_lossy(&bytes);
    let text = if offset > 0 {
        text.split_once('\n')
            .map(|(_, rest)| rest)
            .unwrap_or_default()
    } else {
        &text
    };
    let tail: Vec<_> = text
        .lines()
        .rev()
        .filter(|line| timestamped(line))
        .take(200)
        .collect();
    if tail.is_empty() {
        return Ok("Нет строк журнала ДиктоКлик в распознанном формате".into());
    }
    Ok(screened(
        &tail.into_iter().rev().collect::<Vec<_>>().join("\n"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dictation_state_parses_and_defaults() {
        let s = super::parse_dictation_state(r#"{"dictation":{"active":true,"processing":false,"pending":2,"ready":1,"startedAt":176,"target":"Kitty"}}"#);
        assert!(s.active && s.processing);
        assert_eq!(s.pending, 2);
        assert_eq!(s.ready, 1);
        assert_eq!(s.started_at, 176);
        assert_eq!(s.target, "Kitty");
        let idle = super::parse_dictation_state(r#"{"dictation":{}}"#);
        assert!(!idle.active && !idle.processing);
        assert_eq!(idle.started_at, 0);
        assert_eq!(super::parse_dictation_state("not json"), super::DictationState::default());
        assert_eq!(super::parse_dictation_state("{}"), super::DictationState::default());
    }
    #[test]
    fn exact_key_names_only() {
        let result = key_status_text(concat!("Сохранённые имена ключей:\nopenrouter\nsk-or-", "v1-hidden\nAIzaSecret\ngemini=raw\ndeepl\n"));
        assert!(result.contains("openrouter: сохранён"));
        assert!(result.contains("gemini: не указан"));
        assert!(!result.contains("deepl"));
        assert!(
            !result.contains("hidden") && !result.contains("Secret") && !result.contains("raw")
        );
    }
    #[test]
    fn redacts_sensitive_diagnostics() {
        let result = screened("all good\nAuthorization: Bearer abc\nerror AIza-secret\nsecret=abc\nabcdefgh-1234567-abcdef0123456789\n");
        assert!(result.contains("all good"));
        assert!(!result.contains("abc") && !result.contains("secret"));
    }
    #[test]
    fn blocks_secret_commands_and_unknown_port() {
        assert!(!safe_setup(&["keys", "--get", "openrouter"]));
        assert!(!safe_setup(&["status", "--full"]));
        assert!(!safe_setup(&["conf"]));
        assert!(unit(22, "stop").is_err());
        assert!(unit(19001, "enable").is_err());
    }
    #[test]
    fn pipewire_uses_node_name_not_description() {
        let raw = br#"[{"type":"PipeWire:Interface:Node","info":{"props":{"media.class":"Audio/Source","node.name":"alsa_input.usb-X","node.description":"Microphone"}}},{"type":"PipeWire:Interface:Node","info":{"props":{"media.class":"Audio/Sink","node.name":"speakers"}}}]"#;
        assert_eq!(parse_sources(raw).unwrap(), ["alsa_input.usb-X"]);
    }
    #[test]
    fn key_helper_gets_only_slot_in_argv_and_value_on_stdin() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fake-setup");
        fs::write(&path, "#!/usr/bin/python3\nimport sys\nassert sys.argv[1:] == ['key', 'gemini']\nassert sys.stdin.read() == 'fake-key-only-through-stdin-123'\nprint('fatal fake-key-only-through-stdin-123')\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let result = set_key_with(
            path.to_str().unwrap(),
            "gemini",
            "fake-key-only-through-stdin-123".into(),
        )
        .unwrap();
        assert_eq!(result, "gemini: ключ сохранён");
    }
    #[test]
    fn log_rejects_secret_paths_and_non_timestamped_lines() {
        assert!(valid_log_path(Path::new("/tmp/nata/dictate.log")));
        assert!(!valid_log_path(Path::new("/tmp/nata/secrets.log")));
        assert!(!valid_log_path(Path::new("/tmp/nata/keyring/foo.log")));
        assert!(!valid_log_path(Path::new("/tmp/foo/../credentials.log")));
        assert!(!valid_log_path(Path::new("/tmp/nata/secrets.env")));
        assert!(timestamped("2026-12-27 21:00:00 JOB 1 done"));
        assert!(!timestamped("OPENROUTER_API_KEY=raw"));
    }
    #[test]
    fn health_checks_json_and_expected_tinyasr() {
        assert!(valid_health_body(19002, br#"{"status":"ok","model":"tinyasr-ru"}"#));
        assert!(!valid_health_body(19002, br#"{"status":"ok"}"#));
        assert!(!valid_health_body(19002, br#"{"status":"starting","model":"tinyasr-ru"}"#));
        assert!(!valid_health_body(19001, b"<html>not STT</html>"));
        assert!(valid_health_body(19001, br#"{"ready":true}"#));
    }

    #[test]
    fn health_reply_requires_complete_http_response() {
        assert_eq!(
            http_status(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n"),
            Some(200)
        );
        assert_eq!(http_status(b"HTTP/1.1 404 Not Found\r\n\r\n"), Some(404));
        assert_eq!(http_status(b"HTTP/1.1 200 OK"), None);
        assert_eq!(http_status(b"200 OK\r\n\r\n"), None);
    }
    #[test]
    fn bounded_child_output_and_timeout() {
        assert!(run("/usr/bin/yes", &[], None, Duration::from_secs(1), 1024).is_err());
        assert!(run(
            "/usr/bin/sleep",
            &["3"],
            None,
            Duration::from_millis(50),
            1024
        )
        .is_err());
    }
}
