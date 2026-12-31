use anyhow::{Result, bail};
use std::{ffi::OsString, path::PathBuf};

pub const HELP: &str = "ДиктоКлик — голосовая диктовка\n\nБез аргументов: GUI. --tray: запуск в трее.\n--help, -h       эта справка\n--version, -V    версия\n--transcribe FILE  распознать WAV (PCM16 mono 16 кГц), вывести текст; используется выбранный STT\n--retry-failed   повторить незавершённые записи с сохранёнными параметрами\n--serve          локальный TinyASR HTTP 127.0.0.1:19002, без облака\nТекст печатается в stdout, ошибки — в stderr. CLI не вставляет текст в чужие окна.\n\nHTTP: POST /v1/audio/transcriptions; multipart file (WAV), language=ru/en/uk, model=tinyasr; ответ {\"text\":\"...\"}. Только IPv4 loopback, до 8 МиБ запроса.\n";
#[derive(Debug, PartialEq, Eq)]
pub enum Mode {
    Gui,
    Tray,
    Help,
    Version,
    Transcribe(PathBuf),
    RetryFailed,
    Serve,
}
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Mode> {
    let v: Vec<_> = args.into_iter().collect();
    if v.is_empty() {
        return Ok(Mode::Gui);
    }
    match (v.first().and_then(|s| s.to_str()), v.len()) {
        (Some("--tray"), 1) => Ok(Mode::Tray),
        (Some("--help" | "-h"), 1) => Ok(Mode::Help),
        (Some("--version" | "-V"), 1) => Ok(Mode::Version),
        (Some("--transcribe"), 2) if !v[1].is_empty() => Ok(Mode::Transcribe(PathBuf::from(&v[1]))),
        (Some("--retry-failed"), 1) => Ok(Mode::RetryFailed),
        (Some("--serve"), 1) => Ok(Mode::Serve),
        _ => bail!("Неизвестные/лишние аргументы. См. --help."),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn p(args: &[&str]) -> Result<Mode> {
        parse(args.iter().map(OsString::from))
    }
    #[test]
    fn arguments() {
        assert_eq!(p(&[]).unwrap(), Mode::Gui);
        assert_eq!(p(&["--tray"]).unwrap(), Mode::Tray);
        assert_eq!(
            p(&["--transcribe", "Файл с пробелами.wav"]).unwrap(),
            Mode::Transcribe("Файл с пробелами.wav".into())
        );
        assert_eq!(p(&["--serve"]).unwrap(), Mode::Serve);
        assert!(p(&["--transcribe"]).is_err());
        assert!(p(&["--serve", "--tray"]).is_err());
        assert!(p(&["--retry-failed", "x"]).is_err());
    }
}
