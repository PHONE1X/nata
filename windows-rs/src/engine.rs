use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
    sync::mpsc,
};
use tempfile::NamedTempFile;
pub const REV: &str = "39021c5372df3d311c9968583c60331e03ab097b";
pub const FILES: [(&str, u64, &str); 3] = [
    (
        "en-ru-uk.tzf",
        38257705,
        "78ab8bfdf294829dcc804ec9403283bb9ce4e69483ea59812c49ea5934b7ee69",
    ),
    (
        "silero_vad.onnx",
        2204103,
        "f6f4407b41e05e277e7f5cfd9b9ae957b1dfe763c6076a934734c0b448e09b31",
    ),
    (
        "tinypar.tpar",
        809036,
        "0a1d94dd4580a67ba3a38946ff66681e2640bf02e411604410a12b6103896ac9",
    ),
];
pub fn verify(path: &Path, len: u64, hash: &str) -> Result<()> {
    let mut f = fs::File::open(path)?;
    if f.metadata()?.len() != len {
        bail!("Неверная длина файла модели")
    }
    let mut h = Sha256::new();
    std::io::copy(&mut f, &mut h)?;
    if format!("{:x}", h.finalize()) != hash {
        bail!("Не совпадает SHA-256 файла модели")
    }
    Ok(())
}
pub fn ready(dir: &Path) -> bool {
    FILES
        .iter()
        .all(|(n, l, _)| fs::metadata(dir.join(n)).is_ok_and(|m| m.is_file() && m.len() == *l))
}
fn unpack(reader: impl Read, dir: &Path, name: &str, len: u64, hash: &str) -> Result<()> {
    let mut gz = flate2::read::GzDecoder::new(reader.take(42_000_000)).take(len + 1);
    let mut f = NamedTempFile::new_in(dir)?;
    if std::io::copy(&mut gz, &mut f)? != len {
        bail!("Неверная длина распакованного {name}")
    }
    f.flush()?;
    f.as_file().sync_all()?;
    verify(f.path(), len, hash)?;
    f.persist(dir.join(name)).map_err(|e| e.error)?;
    Ok(())
}
pub fn install(dir: &Path, progress: impl Fn(&str)) -> Result<()> {
    fs::create_dir_all(dir)?;
    let c = crate::service::client(false, 180)?;
    for (name, len, hash) in FILES {
        if verify(&dir.join(name), len, hash).is_ok() {
            continue;
        }
        progress(name);
        let r = c
            .get(format!(
                "https://raw.githubusercontent.com/dkaraush/tinyasr/{REV}/models/{name}.gz"
            ))
            .send()?
            .error_for_status()?;
        unpack(r, dir, name, len, hash)?;
    }
    Ok(())
}
pub struct Engine(tinyasr::Models);
impl Engine {
    pub fn load(dir: &Path, threads: usize) -> Result<Self> {
        for (name, len, hash) in FILES {
            verify(&dir.join(name), len, hash)
                .with_context(|| format!("Проверьте установку TinyASR: {name}"))?
        }
        let mut m = tinyasr::Models::load_file(dir.join(FILES[0].0), dir.join(FILES[1].0))
            .map_err(anyhow::Error::msg)?;
        m.set_para_file(Some(&dir.join(FILES[2].0)))
            .map_err(anyhow::Error::msg)?;
        m.set_threads(threads.clamp(1, 16));
        Ok(Self(m))
    }
    pub fn recognize(&self, pcm: &[f32], lang: &str) -> Result<String> {
        let mut f = tinyasr::Transcription::new(&self.0, lang, 4).map_err(anyhow::Error::msg)?;
        f.push(&[0.0; 9600]);
        for part in pcm.chunks(16000) {
            f.push(part);
        }
        f.finish();
        let mut words = String::new();
        for group in f {
            for w in group {
                if !words.is_empty() && !w.join {
                    words.push(' ')
                }
                words.push_str(&w.text);
            }
        }
        Ok(words.trim().to_owned())
    }
}

/// Сообщения потоку живого предпросмотра (TinyASR streaming Session).
pub enum StreamMsg {
    Audio(Vec<f32>),
    Stop,
}

fn stream_words(ws: &[tinyasr::Word]) -> String {
    let mut out = String::new();
    for w in ws {
        if !out.is_empty() && !w.join {
            out.push(' ');
        }
        out.push_str(&w.text);
    }
    out
}

fn apply_stream(
    events: &[tinyasr::Event],
    committed: &mut Vec<tinyasr::Word>,
    visible: &mut Vec<tinyasr::Word>,
) -> String {
    for ev in events {
        match ev {
            tinyasr::Event::Commit(ws) => {
                committed.extend(ws.iter().cloned());
                *visible = committed.clone();
            }
            tinyasr::Event::Replace(ws) => {
                *committed = ws.clone();
                *visible = ws.clone();
            }
            tinyasr::Event::Partial { open, tail } => {
                let mut v = committed.clone();
                v.extend(open.iter().cloned());
                v.extend(tail.iter().cloned());
                *visible = v;
            }
            tinyasr::Event::Eou { .. } => {}
        }
    }
    let text = if visible.is_empty() {
        stream_words(committed)
    } else {
        stream_words(visible)
    };
    text.trim().to_owned()
}

#[derive(Debug)]
pub enum PreviewEvent {
    Partial(String),
    End,
    Failed(String),
}

/// Запускает потоковый TinyASR (Session) в отдельном потоке. Callback получает
/// типизированные события: служебные ошибки никогда не попадают в поле ввода.
pub fn spawn_stream(
    dir: &Path,
    lang: String,
    threads: usize,
    status: impl Fn(PreviewEvent) + Send + 'static,
) -> Result<mpsc::SyncSender<StreamMsg>> {
    for (name, len, hash) in FILES {
        verify(&dir.join(name), len, hash)
            .with_context(|| format!("Проверьте установку TinyASR: {name}"))?;
    }
    let (asr, vad) = (dir.join(FILES[0].0), dir.join(FILES[1].0));
    let (tx, rx) = mpsc::sync_channel::<StreamMsg>(8);
    std::thread::spawn(move || {
        let r = (|| -> Result<()> {
            let mut m = tinyasr::Models::load_file(asr, vad).map_err(anyhow::Error::msg)?;
            m.set_threads(threads.clamp(1, 16));
            let opt = || {
                let mut opt = tinyasr::Options::default();
                opt.beam = 4;
                opt.low_cpu = true;
                opt
            };
            let mut s = tinyasr::Session::new(&m, &lang, opt()).map_err(anyhow::Error::msg)?;
            let (mut committed, mut visible) = (Vec::new(), Vec::new());
            // лёгкий паддинг в начале, чтобы не срезалось первое слово
            let mut frames = 0usize;
            let _ = apply_stream(&s.push(&[0.0; 6400]), &mut committed, &mut visible);
            while let Ok(msg) = rx.recv() {
                match msg {
                    StreamMsg::Audio(pcm) => {
                        if pcm.is_empty() {
                            continue;
                        }
                        // Bound upstream preview state as well as the channel. Final STT always reads disk.
                        if frames >= 16000 * 60 {
                            s = tinyasr::Session::new(&m, &lang, opt())
                                .map_err(anyhow::Error::msg)?;
                            committed.clear();
                            visible.clear();
                            frames = 0;
                        }
                        frames += pcm.len();
                        let text = apply_stream(&s.push(&pcm), &mut committed, &mut visible);
                        status(PreviewEvent::Partial(text));
                    }
                    StreamMsg::Stop => {
                        // Final STT reads disk; stale preview is never sent after stop.
                        status(PreviewEvent::End);
                        break;
                    }
                }
            }
            Ok(())
        })();
        if let Err(e) = r {
            status(PreviewEvent::Failed(format!("{e:#}")));
        }
    });
    Ok(tx)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stream_words_joins_and_marks() {
        let w = |t: &str, join: bool| tinyasr::Word {
            text: t.into(),
            start: 0.,
            end: 0.,
            join,
        };
        assert_eq!(
            stream_words(&[w("Привет", false), w(",", true), w("мир", false)]),
            "Привет, мир"
        );
        let mut c = vec![w("Раз", false)];
        let mut v = vec![];
        let ev = [tinyasr::Event::Partial {
            open: vec![w("два", false)],
            tail: vec![],
        }];
        assert_eq!(apply_stream(&ev, &mut c, &mut v), "Раз два");
        let ev = [tinyasr::Event::Commit(vec![w("три", false)])];
        assert_eq!(apply_stream(&ev, &mut c, &mut v), "Раз три");
    }
    #[test]
    fn refuses_bad_download() {
        use flate2::{Compression, write::GzEncoder};
        let d = tempfile::tempdir().unwrap();
        let mut g = GzEncoder::new(vec![], Compression::fast());
        g.write_all(b"abc").unwrap();
        let b = g.finish().unwrap();
        assert!(unpack(&b[..], d.path(), "model", 3, "bad").is_err());
        assert!(!d.path().join("model").exists());
        assert!(unpack(&b[..], d.path(), "model", 2, "bad").is_err());
    }
}
