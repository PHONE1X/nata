use crate::{
    core::{self, Backend, Settings},
    disk_audio::WavChunks,
    engine::Engine,
    service,
};
use anyhow::{Context, Result, bail};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub const WHISPER_FILTER: &str = "highpass=f=100,afftdn=nf=-25,dynaudnorm=f=200:g=12:p=0.9:m=20:s=8,alimiter=limit=0.95,apad=pad_dur=0.6";
const MAX_TEXT: usize = 8 * 1024 * 1024;

fn checked_file(path: &str, description: &str) -> Result<std::path::PathBuf> {
    if path.trim().is_empty() {
        bail!("Укажите {description} в настройках")
    }
    let p =
        fs::canonicalize(Path::new(path)).with_context(|| format!("Не найден {description}"))?;
    if !p.is_file() {
        bail!("{description}: нужен файл")
    }
    Ok(p)
}

/// Run only a user-selected binary; no shell, output, network keys or audio text in logs.
fn run(mut cmd: Command, timeout: Duration, label: &str) -> Result<()> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Avoid console flashes when Nata is started from the tray.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd
        .spawn()
        .with_context(|| format!("{label}: запуск не удался"))?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    bail!("{label}: ненулевой код завершения {status}")
                }
                return Ok(());
            }
            Ok(None) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(100)),
            other => {
                let _ = child.kill();
                let _ = child.wait();
                match other {
                    Err(_) => bail!("{label}: не удалось дождаться процесса"),
                    _ => bail!("{label}: превышено время ожидания"),
                }
            }
        }
    }
}

fn whisper(pcm: &[f32], s: &Settings) -> Result<String> {
    let bin = checked_file(&s.whisper_cli, "whisper-cli.exe")?;
    let model = checked_file(&s.whisper_model, "модель whisper GGML")?;
    let dir = tempfile::tempdir()?;
    let wav = dir.path().join("input.wav");
    let mut f = fs::File::create(&wav)?;
    f.write_all(&core::wav(pcm))?;
    drop(f);
    let mut input = wav.clone();
    if s.whisper_filter && !s.ffmpeg.trim().is_empty() {
        let ffmpeg = checked_file(&s.ffmpeg, "ffmpeg.exe")?;
        let normalized = dir.path().join("filtered.wav");
        let mut cmd = Command::new(ffmpeg);
        cmd.args(["-nostdin", "-v", "error", "-y", "-i"])
            .arg(&wav)
            .args([
                "-af",
                WHISPER_FILTER,
                "-ar",
                "16000",
                "-ac",
                "1",
                "-c:a",
                "pcm_s16le",
            ])
            .arg(&normalized);
        // Fail transparently rather than claim filtering that was never done.
        run(cmd, Duration::from_secs(120), "FFmpeg")?;
        input = normalized;
    }
    let output = dir.path().join("transcript");
    let mut cmd = Command::new(bin);
    cmd.arg("-m")
        .arg(model)
        .arg("-f")
        .arg(input)
        .arg("-l")
        .arg(&s.language)
        .args(["-nt", "-otxt", "-of"])
        .arg(&output)
        .arg("-t")
        .arg(s.threads.to_string());
    run(cmd, Duration::from_secs(600), "whisper.cpp")?;
    let mut text = String::new();
    fs::File::open(output.with_extension("txt"))
        .context("whisper.cpp не создал файл результата")?
        .take((MAX_TEXT + 1) as u64)
        .read_to_string(&mut text)?;
    if text.len() > MAX_TEXT {
        bail!("Слишком большой текст whisper.cpp")
    }
    Ok(text.trim().to_owned())
}

/// Decode contiguous chunks without retaining all PCM. Explicit local Whisper
/// fallback never connects to a different cloud provider.
pub fn transcribe(
    path: &Path,
    s: &Settings,
    models: &Path,
    router_key: Option<&str>,
) -> Result<String> {
    s.validate()?;
    let chunks = WavChunks::open(path, s.chunk_seconds.clamp(5, 120))?;
    let mut tiny: Option<Engine> = None;
    let mut result = String::new();
    let mut used_whisper = s.backend == Backend::Whisper;
    let mut audible = false;
    for part in chunks {
        let mut pcm = part?;
        if pcm.is_empty() {
            continue;
        }
        // Silent chunks neither incur paid cloud calls nor create hallucinations.
        if pcm.iter().map(|x| x.abs()).fold(0., f32::max) <= 0.0001 {
            continue;
        }
        audible = true;
        core::boost(&mut pcm, s);
        let one = (|| -> Result<String> {
            if used_whisper {
                return whisper(&pcm, s);
            }
            match s.backend {
                Backend::TinyAsr => {
                    if tiny.is_none() {
                        tiny = Some(Engine::load(models, s.threads)?);
                    }
                    tiny.as_ref()
                        .context("TinyASR")?
                        .recognize(&pcm, &s.language)
                }
                Backend::GigaAm => service::giga(core::wav(&pcm), &s.language),
                Backend::OpenRouter => service::router(
                    router_key.context("Нет ключа OpenRouter")?,
                    core::wav(&pcm),
                    &s.openrouter_model,
                    &s.language,
                ),
                Backend::Whisper => whisper(&pcm, s),
            }
        })();
        let text = match one {
            Ok(text) => text,
            Err(e) if s.whisper_fallback && !used_whisper => {
                used_whisper = true;
                whisper(&pcm, s).with_context(|| {
                    format!(
                        "Основной STT завершился ошибкой ({e}); локальный резерв тоже не сработал"
                    )
                })?
            }
            Err(e) => return Err(e),
        };
        if !text.trim().is_empty() {
            if !result.is_empty() {
                result.push(' ');
            }
            if result.len().saturating_add(text.len()) > MAX_TEXT {
                bail!("Слишком длинная расшифровка; исходная запись сохранена");
            }
            result.push_str(text.trim());
        }
    }
    if result.is_empty() {
        bail!(if audible {
            crate::overview::Outcome::NoSpeech
        } else {
            crate::overview::Outcome::Silence
        })
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn silent_input_does_not_call_stt() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("silent.wav");
        fs::write(&p, core::wav(&[0.0; 16000])).unwrap();
        let s = Settings {
            backend: Backend::OpenRouter,
            ..Settings::default()
        };
        let e = transcribe(&p, &s, d.path(), None).unwrap_err().to_string();
        assert!(e.contains("тишина"));
    }
    #[test]
    fn explicit_whisper_missing_executable() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("voice.wav");
        fs::write(&p, core::wav(&[0.1; 16000])).unwrap();
        let s = Settings {
            backend: Backend::Whisper,
            whisper_cli: String::new(),
            ..Settings::default()
        };
        assert!(
            transcribe(&p, &s, d.path(), None)
                .unwrap_err()
                .to_string()
                .contains("whisper-cli.exe")
        );
    }
    #[test]
    fn no_external_fallback_without_opt_in() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("voice.wav");
        fs::write(&p, core::wav(&[0.1; 16000])).unwrap();
        let mut s = Settings {
            backend: Backend::OpenRouter,
            whisper_fallback: false,
            ..Settings::default()
        };
        assert!(
            transcribe(&p, &s, d.path(), None)
                .unwrap_err()
                .to_string()
                .contains("Нет ключа")
        );
        s.whisper_fallback = true;
        assert!(
            format!("{:#}", transcribe(&p, &s, d.path(), None).unwrap_err())
                .contains("whisper-cli.exe")
        );
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn whisper_two_chunks_real_ffmpeg_and_spaced_executable() {
        use std::os::unix::fs::PermissionsExt;
        // The helper deliberately uses file paths as argv fields. An accidental
        // shell split or wrong option order cannot satisfy these assertions.
        let d = tempfile::tempdir().unwrap();
        let executable = d.path().join("fake whisper-cli.exe");
        let model = d.path().join("fake model.ggml");
        fs::write(&model, b"fixture only").unwrap();
        fs::write(
            &executable,
            r#"#!/usr/bin/env python3
import sys, pathlib, wave
a = sys.argv[1:]
assert a[0] == '-m' and pathlib.Path(a[1]).name == 'fake model.ggml'
assert a[2] == '-f' and pathlib.Path(a[3]).name == 'filtered.wav'
assert a[4:9] == ['-l','ru','-nt','-otxt','-of']
assert a[10:] == ['-t','4']
with wave.open(a[3]) as wav:
    assert wav.getframerate() == 16000 and wav.getnchannels() == 1
    n = wav.getnframes()
    # FFmpeg filter's exact latency can vary by version; verify a tail and
    # discriminate the independently processed five-second and one-second parts.
    assert 20_000 <= n <= 96_000, n
    text = 'первый' if n > 65_000 else 'второй'
pathlib.Path(a[9] + '.txt').write_text(text, encoding='utf-8')
"#,
        )
        .unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        let ffmpeg = if Path::new("/usr/bin/ffmpeg").is_file() {
            "/usr/bin/ffmpeg"
        } else {
            eprintln!("Не найден /usr/bin/ffmpeg: пропуск интеграционного сценария");
            return;
        };
        let pcm: Vec<f32> = (0..96_000)
            .map(|n| ((n as f32) * 2.0 * std::f32::consts::PI * 440.0 / 16_000.0).sin() * 0.1)
            .collect();
        let wav = d.path().join("two chunks.wav");
        fs::write(&wav, core::wav(&pcm)).unwrap();
        let s = Settings {
            backend: Backend::Whisper,
            chunk_seconds: 5,
            whisper_cli: executable.to_str().unwrap().into(),
            whisper_model: model.to_str().unwrap().into(),
            ffmpeg: ffmpeg.into(),
            whisper_filter: true,
            ..Settings::default()
        };
        assert_eq!(
            transcribe(&wav, &s, d.path(), None).unwrap(),
            "первый второй"
        );
    }
}
