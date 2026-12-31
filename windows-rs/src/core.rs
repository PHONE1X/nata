use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{fs, io::Write, path::Path};
use tempfile::NamedTempFile;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Backend {
    TinyAsr,
    GigaAm,
    OpenRouter,
    Whisper,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Polish {
    Off,
    Rules,
    Small,
    Gemini,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub schema: u8,
    pub backend: Backend,
    pub polish: Polish,
    pub language: String,
    pub openrouter_model: String,
    pub gemini_model: String,
    pub device: String,
    pub boost: bool,
    pub threshold_db: f32,
    pub target_db: f32,
    pub max_gain_db: f32,
    pub hotkey: String,
    pub threads: usize,
    pub fillers: bool,
    pub repeats: bool,
    /// Живой предпросмотр (TinyASR streaming) — отдельная опция, выше CPU.
    pub streaming: bool,
    pub widget_enabled: bool,
    pub widget_pinned: bool,
    /// Old profiles with an explicit false keep their choice.
    pub tray_click_dictates: bool,
    pub floating_mic: bool,
    /// Screen coordinates in virtual-desktop pixels; negative monitors are valid.
    pub floating_position: Option<[i32; 2]>,
    pub fallback_device: String,
    pub chunk_seconds: u32,
    pub whisper_cli: String,
    pub whisper_model: String,
    pub ffmpeg: String,
    pub whisper_filter: bool,
    pub whisper_fallback: bool,
    pub learn: crate::learn::LearnSettings,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            schema: 1,
            backend: Backend::TinyAsr,
            polish: Polish::Off,
            language: "ru".into(),
            openrouter_model: "assemblyai/universal-3-6-pro".into(),
            gemini_model: "gemini-3.1-flash-lite".into(),
            device: String::new(),
            boost: true,
            threshold_db: -34.,
            target_db: -12.,
            max_gain_db: 24.,
            hotkey: "Ctrl+Alt+U".into(),
            threads: 4,
            fillers: true,
            repeats: true,
            streaming: false,
            widget_enabled: false,
            widget_pinned: false,
            tray_click_dictates: true,
            floating_mic: false,
            floating_position: None,
            fallback_device: String::new(),
            chunk_seconds: 30,
            whisper_cli: String::new(),
            whisper_model: String::new(),
            ffmpeg: String::new(),
            whisper_filter: true,
            whisper_fallback: false,
            learn: Default::default(),
        }
    }
}
impl Settings {
    /// Overlay switches apply immediately without committing unrelated form edits.
    pub fn apply_mouse(&mut self, draft: &Self, reset: bool) {
        self.tray_click_dictates = draft.tray_click_dictates;
        self.floating_mic = draft.floating_mic || reset;
        self.widget_enabled = draft.widget_enabled;
        self.widget_pinned = draft.widget_pinned;
        if reset {
            self.floating_position = None;
        }
    }
    pub fn validate(&self) -> Result<()> {
        if self.schema != 1 {
            bail!("Неизвестная версия конфига: {}", self.schema)
        }
        parse_hotkey(&self.hotkey)?;
        self.learn.validate()?;
        anyhow::ensure!(
            (5..=120).contains(&self.chunk_seconds),
            "Длина куска 5–120 с"
        );
        if !(1..=16).contains(&self.threads)
            || !(-80.0..=-5.).contains(&self.threshold_db)
            || !(-35.0..=-2.).contains(&self.target_db)
            || !(0.0..=30.).contains(&self.max_gain_db)
        {
            bail!("Неверные параметры звука/потоков")
        }
        if !["ru", "en", "uk"].contains(&self.language.as_str()) {
            bail!("Язык: ru/en/uk")
        }
        for m in [&self.openrouter_model, &self.gemini_model] {
            if m.trim().is_empty() || m.len() > 200 || m.chars().any(|c| c.is_control()) {
                bail!("Некорректное имя модели")
            }
        }
        Ok(())
    }
    pub fn load(path: &Path) -> Result<Self> {
        match fs::read(path) {
            Ok(x) => {
                let s: Self =
                    serde_json::from_slice(&x).context("config.json повреждён; файл не изменён")?;
                s.validate()?;
                Ok(s)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        atomic(path, &serde_json::to_vec_pretty(self)?)
    }
}
pub fn atomic(p: &Path, b: &[u8]) -> Result<()> {
    let d = p.parent().context("Нет родительской папки")?;
    fs::create_dir_all(d)?;
    let mut f = NamedTempFile::new_in(d)?;
    f.write_all(b)?;
    f.as_file().sync_all()?;
    f.persist(p).map_err(|e| e.error)?;
    Ok(())
}
// Win32 constants: ALT=1, CONTROL=2, SHIFT=4, WIN=8.
pub fn parse_hotkey(s: &str) -> Result<(u32, u32)> {
    let mut mods = 0;
    let mut vk = None;
    for part in s.split('+').map(str::trim) {
        let k = part.to_ascii_uppercase();
        let bit = match k.as_str() {
            "CTRL" => 2,
            "ALT" => 1,
            "SHIFT" => 4,
            "WIN" => 8,
            _ => 0,
        };
        if bit != 0 {
            if mods & bit != 0 {
                bail!("Повтор модификатора")
            }
            mods |= bit;
            continue;
        }
        if vk.is_some() {
            bail!("Нужна ровно одна клавиша с модификаторами")
        }
        vk = Some(if k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric() {
            k.as_bytes()[0] as u32
        } else if let Some(n) = k
            .strip_prefix('F')
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|v| (1..=24).contains(v))
        {
            0x70 + n - 1
        } else {
            bail!("Используйте букву A–Z, цифру или F1–F24")
        });
    }
    if mods == 0 {
        bail!("Добавьте Ctrl/Alt/Shift/Win")
    }
    Ok((mods, vk.context("Нет клавиши")?))
}
/// Exact area averaging when downsampling, linear when upsampling.
pub fn pcm16k(input: &[f32], rate: u32) -> Result<Vec<f32>> {
    if !(8000..=384000).contains(&rate) {
        bail!("Неожиданная частота: {rate}")
    }
    if input.is_empty() {
        bail!("Нет звука")
    }
    let n = input.len() as u64 * 16000 / rate as u64;
    let x = |i: usize| {
        let a = input[i.min(input.len() - 1)];
        if a.is_finite() { a.clamp(-1., 1.) } else { 0. }
    };
    let mut y = Vec::with_capacity(n as usize);
    let step = rate as f64 / 16000.;
    for i in 0..n {
        let l = i as f64 * step;
        let a = l.floor() as usize;
        if step <= 1. {
            let f = (l - a as f64) as f32;
            y.push(x(a) * (1. - f) + x(a + 1) * f);
        } else {
            let r = (l + step).min(input.len() as f64);
            let mut sum = 0.;
            for j in a..r.ceil() as usize {
                sum += x(j) as f64 * (r.min((j + 1) as f64) - l.max(j as f64)).max(0.);
            }
            y.push((sum / (r - l)) as f32);
        }
    }
    Ok(y)
}
pub fn boost(data: &mut [f32], s: &Settings) {
    if !s.boost || data.is_empty() {
        return;
    }
    let sum = data.iter().map(|x| (*x as f64).powi(2)).sum::<f64>();
    let rms = (sum / data.len() as f64).sqrt() as f32;
    if rms < 1e-6 {
        return;
    }
    let db = 20. * rms.log10();
    if db >= s.threshold_db {
        return;
    }
    let pk = data.iter().map(|x| x.abs()).fold(0., f32::max);
    let gain = 10f32
        .powf((s.target_db - db).clamp(0., s.max_gain_db) / 20.)
        .min(0.98 / pk)
        .max(1.);
    for x in data {
        *x = (*x * gain).clamp(-1., 1.);
    }
}
pub fn wav(input: &[f32]) -> Vec<u8> {
    let n = (input.len() * 2) as u32;
    let mut v = Vec::with_capacity(44 + n as usize);
    v.extend(b"RIFF");
    v.extend((36 + n).to_le_bytes());
    v.extend(b"WAVEfmt ");
    v.extend(16u32.to_le_bytes());
    v.extend(1u16.to_le_bytes());
    v.extend(1u16.to_le_bytes());
    v.extend(16000u32.to_le_bytes());
    v.extend(32000u32.to_le_bytes());
    v.extend(2u16.to_le_bytes());
    v.extend(16u16.to_le_bytes());
    v.extend(b"data");
    v.extend(n.to_le_bytes());
    for x in input {
        v.extend(((x.clamp(-1., 1.) * 32767.).round() as i16).to_le_bytes());
    }
    v
}
pub fn rules(raw: &str, tsv: &str, s: &Settings) -> Result<String> {
    if tsv.len() > 128 * 1024 || raw.len() > 262144 {
        bail!("Слишком большой текст/TSV")
    }
    let mut text = raw.trim().to_owned();
    for (i, line) in tsv.lines().enumerate() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let (a, b) = line
            .split_once('\t')
            .with_context(|| format!("TSV, строка {}: нужен Tab", i + 1))?;
        if a.is_empty() || a.len() > 512 || b.len() > 1024 {
            bail!("TSV: недопустимое правило {}", i + 1)
        }
        if a.starts_with('/') && a.ends_with('/') && a.len() > 1 {
            let re = regex::RegexBuilder::new(&a[1..a.len() - 1])
                .size_limit(1024 * 1024)
                .build()
                .with_context(|| format!("TSV: регулярное выражение {}", i + 1))?;
            if re.is_match("") {
                bail!("TSV: правило {} подходит пустой строке", i + 1)
            }
            let mut out = String::new();
            let mut end = 0;
            for m in re.find_iter(&text) {
                out.push_str(&text[end..m.start()]);
                out.push_str(b);
                if out.len() > 262144 {
                    bail!("Результат TSV слишком большой")
                }
                end = m.end();
            }
            out.push_str(&text[end..]);
            text = out;
        } else {
            let count = text.matches(a).count();
            if b.len() > a.len() && text.len() + count * (b.len() - a.len()) > 262144 {
                bail!("Результат TSV слишком большой")
            }
            text = text.replace(a, b);
        }
        if text.len() > 262144 {
            bail!("Результат TSV слишком большой")
        }
    }
    if s.fillers {
        let f = regex::Regex::new(r"(?iu)\b(?:ну|короче|как бы|типа|ээ+|эм+|мм+)\b\s*,?")?;
        text = f.replace_all(&text, " ").into_owned();
    }
    let mut words = Vec::new();
    let mut prev = String::new();
    for w in text.split_whitespace() {
        let lower = w.to_lowercase();
        if s.repeats && lower == prev && w.chars().all(char::is_alphabetic) {
            continue;
        }
        words.push(w);
        prev = lower;
    }
    text = words.join(" ");
    let p = regex::Regex::new(r"\s+([,.;:!?…])")?;
    text = p.replace_all(&text, "$1").into_owned();
    let mut cap = true;
    let mut out = String::new();
    for c in text.chars() {
        if cap && c.is_alphabetic() {
            out.extend(c.to_uppercase());
            cap = false
        } else {
            out.push(c);
            if !c.is_whitespace() && !['«', '"', '('].contains(&c) {
                cap = false
            }
        }
        if ".!?…".contains(c) {
            cap = true
        }
    }
    Ok(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_roundtrip() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a/a.json");
        let mut s = Settings::default();
        s.save(&p).unwrap();
        s.language = "uk".into();
        s.save(&p).unwrap();
        assert_eq!(s, Settings::load(&p).unwrap());
        fs::write(&p, "{").unwrap();
        assert!(Settings::load(&p).is_err());
    }
    #[test]
    fn legacy_config_defaults() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        // Pre-streaming/widget v1 profile: omitted optional fields must keep
        // their local, opt-in defaults, without altering the existing file.
        let legacy = br#"{"schema":1,"backend":"TinyAsr","polish":"Off","device":"legacy-mic","hotkey":"Ctrl+Shift+F8"}"#;
        fs::write(&p, legacy).unwrap();
        let s = Settings::load(&p).unwrap();
        assert_eq!(s.device, "legacy-mic");
        assert_eq!(s.hotkey, "Ctrl+Shift+F8");
        assert!(!s.streaming && !s.widget_enabled && !s.widget_pinned);
        assert!(!s.floating_mic && s.tray_click_dictates && s.floating_position.is_none());
        assert!(!s.learn.enabled && !s.learn.auto_switch && !s.whisper_fallback);
        assert_eq!(s.backend, Backend::TinyAsr);
        assert_eq!(fs::read(&p).unwrap(), legacy);
        s.save(&p).unwrap();
        assert_eq!(Settings::load(&p).unwrap(), s);
    }
    #[test]
    fn reject_unknown_schema_and_secrets_without_overwrite() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        for invalid in [
            br#"{"schema":2}"#.as_slice(),
            br#"{"schema":1,"openrouter_api_key":"fake-test-value"}"#.as_slice(),
            br#"{"schema":1,"widget_enabled":"false"}"#.as_slice(),
        ] {
            fs::write(&p, invalid).unwrap();
            assert!(Settings::load(&p).is_err());
            assert_eq!(fs::read(&p).unwrap(), invalid);
        }
        let json = serde_json::to_value(Settings::default()).unwrap();
        for key in [
            "openrouter_api_key",
            "gemini_api_key",
            "api_key",
            "token",
            "password",
        ] {
            assert!(json.get(key).is_none());
        }
    }
    #[test]
    fn usage_position_roundtrip_on_negative_monitor() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        let s = Settings {
            floating_position: Some([-1800, 152]),
            floating_mic: true,
            tray_click_dictates: true,
            hotkey: "Ctrl+U".into(),
            ..Settings::default()
        };
        s.save(&p).unwrap();
        assert_eq!(Settings::load(&p).unwrap(), s);
    }
    #[test]
    fn keys() {
        assert_eq!(parse_hotkey("Ctrl+Alt+u").unwrap(), (3, 85));
        for s in ["Alt", "A", "Ctrl+Ctrl+U", "Ctrl+U+X", "Alt+!", "Win+F25"] {
            assert!(parse_hotkey(s).is_err())
        }
    }
    #[test]
    fn samples() {
        let x = pcm16k(&[1., 0., -1., 1., 0., -1.], 48000).unwrap();
        assert_eq!(x, [0., 0.]);
        assert_eq!(pcm16k(&[1., 0.], 8000).unwrap().len(), 4);
        assert_eq!(&wav(&[0., 1.])[40..44], &4u32.to_le_bytes());
    }
    #[test]
    fn gain() {
        let mut x = [0.0001; 100];
        boost(&mut x, &Settings::default());
        assert!(x[0] > 0.0001 && x[0] < 0.002);
        let mut z = [0., 0.];
        boost(&mut z, &Settings::default());
        assert_eq!(z, [0., 0.]);
    }
    #[test]
    fn polish() {
        let s = Settings::default();
        assert_eq!(
            rules("ну, я я не ел . потом спал", "спал\tлёг", &s).unwrap(),
            "Я не ел. Потом лёг"
        );
        assert!(rules("abc", "/(/ \tx\nbad", &s).is_err());
        assert!(rules("ab", "/a*/\tx", &s).is_err());
    }
}
