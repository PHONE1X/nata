//! Explicit, bounded download of releases from the project repository. Never executes assets.
use reqwest::{
    Url,
    blocking::{Client, Response},
    header::LOCATION,
    redirect::Policy,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    cmp::Ordering,
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::Duration,
};

const API: &str = "https://api.github.com/repos/PHONE1X/voxline/releases/latest";
const MAX_EXE: u64 = 256 * 1024 * 1024;
const MAX_JSON: u64 = 1024 * 1024;
const MAX_SUMS: u64 = 64 * 1024;

#[derive(Debug, Clone, Eq, PartialEq)]
struct Version {
    nums: [u64; 3],
    pre: Vec<String>,
}
impl Version {
    fn parse(s: &str) -> Option<Self> {
        let s = s.strip_prefix('v').unwrap_or(s);
        if s.len() > 80 {
            return None;
        }
        let (base, pre) = s.split_once('-').map_or((s, None), |(a, b)| (a, Some(b)));
        let parts: Vec<_> = base.split('.').collect();
        if parts.len() != 3 {
            return None;
        }
        let mut nums = [0; 3];
        for (i, p) in parts.iter().enumerate() {
            if !p.bytes().all(|b| b.is_ascii_digit()) || (p.len() > 1 && p.starts_with('0')) {
                return None;
            }
            nums[i] = p.parse().ok()?;
        }
        let pre = match pre {
            None => Vec::new(),
            Some(p) => {
                let parts: Vec<String> = p.split('.').map(str::to_string).collect();
                if parts.iter().any(|x| {
                    x.is_empty()
                        || !x.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                        || (x.bytes().all(|b| b.is_ascii_digit())
                            && ((x.len() > 1 && x.starts_with('0')) || x.parse::<u64>().is_err()))
                }) {
                    return None;
                }
                parts
            }
        };
        Some(Self { nums, pre })
    }
    fn label(&self) -> String {
        let s = format!("{}.{}.{}", self.nums[0], self.nums[1], self.nums[2]);
        if self.pre.is_empty() {
            s
        } else {
            format!("{}-{}", s, self.pre.join("."))
        }
    }
}
impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let c = self.nums.cmp(&other.nums);
        if !c.is_eq() {
            return c;
        }
        match (self.pre.is_empty(), other.pre.is_empty()) {
            (true, false) => return Ordering::Greater,
            (false, true) => return Ordering::Less,
            _ => {}
        }
        for (x, y) in self.pre.iter().zip(&other.pre) {
            let c = match (x.parse::<u64>(), y.parse::<u64>()) {
                (Ok(a), Ok(b)) => a.cmp(&b),
                (Ok(_), Err(_)) => Ordering::Less,
                (Err(_), Ok(_)) => Ordering::Greater,
                _ => x.cmp(y),
            };
            if !c.is_eq() {
                return c;
            }
        }
        self.pre.len().cmp(&other.pre.len())
    }
}
impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Asset {
    pub name: String,
    pub size: u64,
    pub browser_download_url: String,
    #[serde(default)]
    pub digest: Option<String>,
}
#[derive(Deserialize)]
struct WireRelease {
    tag_name: String,
    published_at: Option<String>,
    body: Option<String>,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}
#[derive(Debug, Clone)]
pub struct Release {
    pub tag: String,
    pub version: String,
    pub date: String,
    pub notes: String,
    pub assets: Vec<Asset>,
    pub selected: Option<Asset>,
    pub newer: bool,
}
impl Release {
    /// Only advertise actionable stable releases from the current repository.
    pub fn available(&self) -> bool {
        self.newer
            && Version::parse(&self.tag).is_some_and(|v| v.pre.is_empty())
            && self.selected.as_ref().is_some_and(|a| {
                (512..=MAX_EXE).contains(&a.size) && initial_asset_url(&self.tag, a).is_ok()
            })
    }
    pub fn notify_once(&self, marker: &Path, notify: impl FnOnce(&str) -> bool) -> bool {
        if !self.available() || fs::read_to_string(marker).is_ok_and(|s| s == self.tag) {
            return false;
        }
        if !notify(&self.version) {
            return false;
        }
        if crate::core::atomic(marker, self.tag.as_bytes()).is_err() {
            eprintln!(
                "Не удалось запомнить уведомление Voxline. После перезапуска оно может повториться."
            );
        }
        true
    }
}
#[derive(Debug, Clone)]
pub struct Downloaded {
    pub path: PathBuf,
    pub sha256: String,
    pub verified: bool,
    pub installer: bool,
}

fn choose_asset(assets: &[Asset], version: &str) -> Option<Asset> {
    assets
        .iter()
        .find(|a| a.name == "nata-windows.exe")
        .or_else(|| {
            let target = format!("Nata-Windows-Setup-{version}.exe");
            assets
                .iter()
                .find(|a| a.name == target || a.name == format!("Voxline-Setup-{version}.exe"))
        })
        .cloned()
}
fn parse_release(data: &[u8], current: &str) -> Result<Release, String> {
    let r: WireRelease = serde_json::from_slice(data)
        .map_err(|_| "Недопустимый ответ GitHub Releases".to_string())?;
    if r.draft || r.prerelease {
        return Err("GitHub вернул не опубликованный стабильный релиз".into());
    }
    let v = Version::parse(&r.tag_name).ok_or("Тег релиза не соответствует версии Voxline")?;
    let cur = Version::parse(current).ok_or("Не удалось определить текущую версию Voxline")?;
    let version = v.label();
    let mut names = std::collections::HashSet::new();
    if r.assets
        .iter()
        .any(|a| !names.insert(a.name.to_ascii_lowercase()))
    {
        return Err("Повторяющиеся имена файлов релиза".into());
    }
    let selected = choose_asset(&r.assets, &version);
    let notes = r.body.unwrap_or_default().chars().take(12_000).collect();
    Ok(Release {
        tag: r.tag_name,
        version,
        date: r.published_at.unwrap_or_else(|| "не указана".into()),
        notes,
        assets: r.assets,
        selected,
        newer: v > cur,
    })
}
fn strict_https(u: &Url) -> bool {
    u.scheme() == "https"
        && u.port().is_none_or(|p| p == 443)
        && u.username().is_empty()
        && u.password().is_none()
        && u.fragment().is_none()
}
fn initial_asset_url(tag: &str, a: &Asset) -> Result<Url, String> {
    // Only expected filenames, immediately under this repo's release tag (no escapes).
    if Version::parse(tag).is_none()
        || a.name.is_empty()
        || !a
            .name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    {
        return Err("Недопустимое имя файла релиза".into());
    }
    let u = Url::parse(&a.browser_download_url).map_err(|_| "Недопустимый URL файла релиза")?;
    let expected = format!("/PHONE1X/voxline/releases/download/{}/{}", tag, a.name);
    if !strict_https(&u)
        || u.host_str() != Some("github.com")
        || u.path() != expected
        || u.query().is_some()
    {
        return Err("Файл релиза не принадлежит PHONE1X/voxline".into());
    }
    Ok(u)
}
fn redirect_allowed(initial: &Url, u: &Url) -> bool {
    if !strict_https(u) {
        return false;
    }
    if u == initial {
        return true;
    }
    initial.host_str() == Some("github.com")
        && matches!(
            u.host_str(),
            Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com")
        )
        && u.path().starts_with("/github-production-release-asset")
}
fn client() -> Result<Client, String> {
    Client::builder()
        .user_agent(concat!("Voxline/", env!("CARGO_PKG_VERSION")))
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(150))
        .build()
        .map_err(|_| "Не удалось создать HTTPS-клиент обновлений".into())
}
fn get(client: &Client, initial: Url, cap: u64) -> Result<Response, String> {
    let mut url = initial.clone();
    for _ in 0..=4 {
        if !redirect_allowed(&initial, &url) {
            return Err("Заблокирован переход за пределы GitHub Releases".into());
        }
        let response = client
            .get(url.clone())
            .send()
            .map_err(|_| "Не удалось связаться с GitHub (сеть или таймаут)".to_string())?;
        if response.status().is_redirection() {
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or("Редирект без допустимого адреса")?;
            url = url
                .join(location)
                .map_err(|_| "Недопустимый адрес редиректа")?;
            continue;
        }
        if !response.status().is_success() {
            return Err(match response.status().as_u16() {
                403 | 429 => "GitHub ограничил запросы; повторите позже".into(),
                404 => "Релиз или файл не найден".into(),
                s => format!("GitHub вернул HTTP {s}"),
            });
        }
        if response.content_length().is_some_and(|len| len > cap) {
            return Err("Размер ответа превышает безопасный предел".into());
        }
        return Ok(response);
    }
    Err("Слишком много перенаправлений GitHub".into())
}
fn read_limited(response: Response, limit: u64) -> Result<Vec<u8>, String> {
    let mut data = Vec::new();
    response
        .take(limit + 1)
        .read_to_end(&mut data)
        .map_err(|_| "Не удалось прочитать ответ GitHub")?;
    if data.len() as u64 > limit {
        return Err("Ответ GitHub превышает допустимый размер".into());
    }
    Ok(data)
}
pub fn check_latest(current: &str) -> Result<Release, String> {
    let client = client()?;
    let response = get(
        &client,
        Url::parse(API).map_err(|_| "Некорректный URL API")?,
        MAX_JSON,
    )?;
    parse_release(&read_limited(response, MAX_JSON)?, current)
}
fn hash(s: &str) -> Result<String, String> {
    if s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Некорректный SHA-256 релиза".into());
    }
    Ok(s.to_ascii_lowercase())
}
fn parse_checksum(data: &[u8], name: &str, single: bool) -> Result<String, String> {
    let text = std::str::from_utf8(data).map_err(|_| "Некорректная кодировка файла SHA-256")?;
    let mut found: Option<String> = None;
    for line in text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let (file, value) = if let Some(tag) = line.strip_prefix("SHA256 (") {
            tag.split_once(") = ")
                .ok_or("Некорректная BSD-строка SHA-256")?
        } else {
            let mut parts = line.splitn(2, char::is_whitespace);
            let value = parts.next().unwrap_or_default();
            (
                parts
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .trim_start_matches('*'),
                value,
            )
        };
        let file = file.strip_prefix("./").unwrap_or(file);
        if file == name || (single && file.is_empty()) {
            let digest = hash(value)?;
            if found.as_ref().is_some_and(|f| f != &digest) {
                return Err("Противоречащие контрольные суммы файла".into());
            }
            found = Some(digest);
        }
    }
    found.ok_or("В файле SHA-256 не найдена сумма нужного ассета".into())
}
fn merge_hash(acc: &mut Option<String>, expected: String) -> Result<(), String> {
    if acc.as_ref().is_some_and(|v| v != &expected) {
        return Err("Опубликованные контрольные суммы расходятся".into());
    }
    *acc = Some(expected);
    Ok(())
}
fn expected_hash(client: &Client, r: &Release, a: &Asset) -> Result<Option<String>, String> {
    let mut expected = None;
    if let Some(d) = &a.digest {
        merge_hash(
            &mut expected,
            hash(
                d.strip_prefix("sha256:")
                    .ok_or("Неизвестный тип контрольной суммы GitHub")?,
            )?,
        )?;
    }
    let specific = format!("{}.sha256", a.name);
    for checksum in r
        .assets
        .iter()
        .filter(|x| x.name == specific || x.name == "SHA256SUMS.txt")
    {
        if checksum.size == 0 || checksum.size > MAX_SUMS {
            return Err("Недопустимый размер файла SHA-256".into());
        }
        let data = read_limited(
            get(client, initial_asset_url(&r.tag, checksum)?, MAX_SUMS)?,
            MAX_SUMS,
        )?;
        if data.len() as u64 != checksum.size {
            return Err("Размер файла SHA-256 не совпадает с релизом".into());
        }
        merge_hash(
            &mut expected,
            parse_checksum(&data, &a.name, checksum.name == specific)?,
        )?;
    }
    Ok(expected)
}
fn symlinkish(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    false
}
fn safe_directory(path: &Path) -> Result<(), String> {
    match fs::create_dir(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(format!("Не удалось создать каталог обновления: {e}")),
    }
    let m = fs::symlink_metadata(path).map_err(|_| "Недоступен каталог обновления")?;
    if symlinkish(&m) || !m.is_dir() {
        return Err("Каталог обновления является ссылкой или не каталогом".into());
    }
    Ok(())
}
/// Check a bounded real x86-64 PE executable and compute hash for helper's re-verification.
pub fn verify_exe(path: &Path) -> Result<String, String> {
    verify_exe_kind(path, false)
}
fn verify_exe_kind(path: &Path, allow_i386: bool) -> Result<String, String> {
    let m = fs::symlink_metadata(path).map_err(|_| "Файл обновления недоступен")?;
    if symlinkish(&m) || !m.is_file() || m.len() < 512 || m.len() > MAX_EXE {
        return Err("Недопустимый файл или размер EXE".into());
    }
    let mut f = fs::File::open(path).map_err(|_| "Не удалось открыть EXE")?;
    let mut dos = [0; 64];
    f.read_exact(&mut dos)
        .map_err(|_| "Повреждён заголовок EXE")?;
    if &dos[..2] != b"MZ" {
        return Err("Файл не является Windows EXE (MZ)".into());
    }
    let off = u32::from_le_bytes(dos[60..64].try_into().unwrap()) as u64;
    if off < 64 || off > m.len().saturating_sub(26) {
        return Err("Некорректный PE-заголовок".into());
    }
    f.seek(SeekFrom::Start(off))
        .map_err(|_| "Ошибка чтения PE")?;
    let mut pe = [0; 26];
    f.read_exact(&mut pe)
        .map_err(|_| "Повреждён PE-заголовок")?;
    let machine = u16::from_le_bytes([pe[4], pe[5]]);
    let characteristics = u16::from_le_bytes([pe[22], pe[23]]);
    // Portable Nata is x64; some installers are 32-bit bootstrap executables.
    let magic = u16::from_le_bytes([pe[24], pe[25]]);
    let x64 = machine == 0x8664 && magic == 0x20b;
    let i386 = machine == 0x14c && magic == 0x10b;
    let sections = u16::from_le_bytes([pe[6], pe[7]]) as u64;
    let opt_size = u16::from_le_bytes([pe[20], pe[21]]) as u64;
    if &pe[..4] != b"PE\0\0"
        || !(x64 || (allow_i386 && i386))
        || characteristics & 0x0002 == 0
        || characteristics & 0x2000 != 0
        || !(1..=96).contains(&sections)
        || opt_size < if x64 { 112 } else { 96 }
        || off + 24 + opt_size + sections * 40 > m.len()
    {
        return Err("Файл не является поддерживаемым PE EXE".into());
    }
    f.seek(SeekFrom::Start(off + 24 + opt_size))
        .map_err(|_| "Ошибка чтения PE-секций")?;
    for _ in 0..sections {
        let mut sec = [0u8; 40];
        f.read_exact(&mut sec).map_err(|_| "Повреждены PE-секции")?;
        let raw_len = u32::from_le_bytes(sec[16..20].try_into().unwrap()) as u64;
        let raw_off = u32::from_le_bytes(sec[20..24].try_into().unwrap()) as u64;
        if raw_len > 0
            && (raw_off < off + 24 + opt_size + sections * 40 || raw_off + raw_len > m.len())
        {
            return Err("PE-секция выходит за границы файла".into());
        }
    }
    f.seek(SeekFrom::Start(0))
        .map_err(|_| "Ошибка чтения EXE")?;
    let mut digest = Sha256::new();
    let mut buf = [0u8; 65536];
    let mut total = 0u64;
    loop {
        let n = f.read(&mut buf).map_err(|_| "Ошибка чтения EXE")?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > MAX_EXE {
            return Err("Превышен допустимый размер EXE".into());
        }
        digest.update(&buf[..n]);
    }
    if total != m.len() {
        return Err("Размер EXE изменился при проверке".into());
    }
    Ok(format!("{:x}", digest.finalize()))
}
/// Downloads and verifies only; a caller must explicitly confirm an unverified asset before any apply.
/// `allow_unsigned` is retained for UI API compatibility; never authorizes application here.
pub fn download(r: &Release, root: &Path, _allow_unsigned: bool) -> Result<Downloaded, String> {
    if !r.newer {
        return Err("Нет более новой версии".into());
    }
    let a = r
        .selected
        .as_ref()
        .ok_or("В релизе нет переносимого EXE или подходящего установщика")?;
    let v = Version::parse(&r.tag).ok_or("Недопустимая версия релиза")?;
    if v.label() != r.version {
        return Err("Несогласованная версия релиза".into());
    }
    let installer = a.name == format!("Nata-Windows-Setup-{}.exe", r.version)
        || a.name == format!("Voxline-Setup-{}.exe", r.version);
    if a.name != "nata-windows.exe" && !installer {
        return Err("Неподдерживаемый тип файла обновления".into());
    }
    if a.size < 512 || a.size > MAX_EXE {
        return Err("Недопустимый размер обновления".into());
    }
    let client = client()?;
    let initial = initial_asset_url(&r.tag, a)?;
    let expected = expected_hash(&client, r, a)?;
    // The app owns root. Refuse links/reparse points in update subdirs and never overwrite an unexpected file.
    safe_directory(root)?;
    let updates = root.join("updates");
    safe_directory(&updates)?;
    let dir = updates.join(&r.version);
    safe_directory(&dir)?;
    let dest = dir.join(&a.name);
    let mut temp = tempfile::NamedTempFile::new_in(&dir)
        .map_err(|_| "Не удалось создать временный файл обновления")?;
    let mut response = get(&client, initial, MAX_EXE)?.take(a.size + 1);
    let n = std::io::copy(&mut response, &mut temp)
        .map_err(|_| "Скачивание прервано или не удалось записать файл")?;
    if n != a.size {
        return Err("Размер скачанного EXE не совпал с объявленным".into());
    }
    temp.flush()
        .map_err(|_| "Не удалось сохранить обновление")?;
    temp.as_file()
        .sync_all()
        .map_err(|_| "Не удалось записать обновление на диск")?;
    let digest = verify_exe_kind(temp.path(), installer)?;
    if expected.as_ref().is_some_and(|s| s != &digest) {
        return Err("SHA-256 не совпал! Файл обновления отклонён".into());
    }
    match temp.persist_noclobber(&dest) {
        Ok(_) => {}
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {
            if verify_exe_kind(&dest, installer)? != digest {
                return Err("В каталоге релиза уже есть другой EXE; он не был заменён".into());
            }
        }
        Err(_) => return Err("Не удалось сохранить файл обновления".into()),
    }
    Ok(Downloaded {
        path: dest,
        sha256: digest,
        verified: expected.is_some(),
        installer,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn asset(name: &str, url: &str) -> Asset {
        Asset {
            name: name.into(),
            size: 1024,
            browser_download_url: url.into(),
            digest: None,
        }
    }
    #[test]
    fn versions() {
        let v = |s| Version::parse(s).unwrap();
        assert!(v("v0.2.0") > v("0.1.11"));
        assert!(v("0.2.0") > v("0.2.0-rc.3"));
        assert!(v("0.2.0-rc.10") > v("0.2.0-rc.2"));
        assert!(Version::parse("../../x").is_none());
        assert!(Version::parse("0.02.0").is_none());
    }
    #[test]
    fn notice_requires_newer_stable_asset_and_is_remembered_after_delivery() {
        let tmp = tempfile::tempdir().unwrap();
        let marker = tmp.path().join("last");
        let data=br#"{"tag_name":"v0.4.0","draft":false,"prerelease":false,"assets":[{"name":"nata-windows.exe","size":4096,"browser_download_url":"https://github.com/PHONE1X/voxline/releases/download/v0.4.0/nata-windows.exe"}]}"#;
        assert!(!parse_release(data, "0.4.0").unwrap().available());
        let mut r = parse_release(data, "0.3.1").unwrap();
        assert!(!r.notify_once(&marker, |_| false));
        assert!(!marker.exists());
        assert!(r.notify_once(&marker, |version| version == "0.4.0"));
        assert!(!r.notify_once(&marker, |_| panic!("duplicate notification")));
        assert!(r.available()); // independent in-app banner persists
        r.selected.as_mut().unwrap().browser_download_url =
            "https://github.com/PHONE1X/nata/releases/download/v0.4.0/nata-windows.exe".into();
        assert!(!r.available());
        r.selected = None;
        assert!(!r.available());
    }
    #[test]
    fn renamed_setup_is_a_fallback() {
        let installer = asset("Voxline-Setup-0.3.0.exe", "a");
        assert_eq!(
            choose_asset(std::slice::from_ref(&installer), "0.3.0")
                .unwrap()
                .name,
            installer.name
        );
        assert!(choose_asset(&[installer], "0.3.1").is_none());
    }
    #[test]
    fn assets_and_release() {
        let data=br#"{"tag_name":"v0.2.0","published_at":"2026-12-29","body":"notes","draft":false,"prerelease":false,"assets":[{"name":"Nata-Windows-Setup-0.2.0.exe","size":3,"browser_download_url":"a"},{"name":"nata-windows.exe","size":4,"browser_download_url":"b"}]}"#;
        let r = parse_release(data, "0.1.1").unwrap();
        assert!(r.newer);
        assert_eq!(r.selected.unwrap().name, "nata-windows.exe");
        assert_eq!(
            choose_asset(&r.assets[..1], "0.2.0").unwrap().name,
            "Nata-Windows-Setup-0.2.0.exe"
        );
        assert!(choose_asset(&r.assets[..1], "0.3.0").is_none());
        let mut d: serde_json::Value = serde_json::from_slice(data).unwrap();
        let dup = d["assets"][0].clone();
        d["assets"].as_array_mut().unwrap().push(dup);
        assert!(parse_release(&serde_json::to_vec(&d).unwrap(), "0.1.0").is_err());
    }
    #[test]
    fn urls() {
        let ok = asset(
            "nata-windows.exe",
            "https://github.com/PHONE1X/voxline/releases/download/v0.2.0/nata-windows.exe",
        );
        let initial = initial_asset_url("v0.2.0", &ok).unwrap();
        for bad in [
            "https://evil.github.com/PHONE1X/voxline/releases/download/v0.2.0/nata-windows.exe",
            "http://github.com/PHONE1X/voxline/releases/download/v0.2.0/nata-windows.exe",
            "https://github.com/OTHER/voxline/releases/download/v0.2.0/nata-windows.exe",
            "https://foo@github.com/PHONE1X/voxline/releases/download/v0.2.0/nata-windows.exe",
        ] {
            assert!(initial_asset_url("v0.2.0", &asset("nata-windows.exe", bad)).is_err());
        }
        assert!(redirect_allowed(&initial,&Url::parse("https://release-assets.githubusercontent.com/github-production-release-asset/1/x?q=1").unwrap()));
        assert!(!redirect_allowed(&initial,&Url::parse("https://release-assets.githubusercontent.com.ev.il/github-production-release-asset/1/x").unwrap()));
    }
    #[test]
    fn checksum() {
        let a = "A".repeat(64);
        let lower = a.to_lowercase();
        assert_eq!(
            parse_checksum(
                format!("{a} *nata-windows.exe\r\n").as_bytes(),
                "nata-windows.exe",
                false
            )
            .unwrap(),
            lower
        );
        assert_eq!(
            parse_checksum(a.as_bytes(), "nata-windows.exe", true).unwrap(),
            lower
        );
        assert_eq!(
            parse_checksum(
                format!("# sha256\nSHA256 (./nata-windows.exe) = {a}").as_bytes(),
                "nata-windows.exe",
                false
            )
            .unwrap(),
            lower
        );
        assert!(parse_checksum(a.as_bytes(), "nata-windows.exe", false).is_err());
        assert!(
            parse_checksum(
                format!("{a} other.exe").as_bytes(),
                "nata-windows.exe",
                true
            )
            .is_err()
        );
        assert!(
            parse_checksum(
                format!("{a} nata-windows.exe\n{} nata-windows.exe", "b".repeat(64)).as_bytes(),
                "nata-windows.exe",
                false
            )
            .is_err()
        );
    }
    #[test]
    fn exe() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("file.exe");
        let mut x = vec![0u8; 512];
        x[..2].copy_from_slice(b"MZ");
        x[60] = 64;
        x[64..68].copy_from_slice(b"PE\0\0");
        x[68..70].copy_from_slice(&0x8664u16.to_le_bytes());
        x[70..72].copy_from_slice(&1u16.to_le_bytes());
        x[84..86].copy_from_slice(&112u16.to_le_bytes());
        x[86..88].copy_from_slice(&2u16.to_le_bytes());
        x[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
        fs::write(&p, &x).unwrap();
        assert_eq!(verify_exe(&p).unwrap(), format!("{:x}", Sha256::digest(&x)));
        x[68..70].copy_from_slice(&0x14cu16.to_le_bytes());
        x[88..90].copy_from_slice(&0x10bu16.to_le_bytes());
        fs::write(&p, &x).unwrap();
        assert!(verify_exe(&p).is_err());
        assert!(verify_exe_kind(&p, true).is_ok());
        x[60] = 0;
        fs::write(&p, x).unwrap();
        assert!(verify_exe(&p).is_err());
    }
}
