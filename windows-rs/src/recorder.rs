use anyhow::{Context, Result, bail};
use cpal::{
    Device, SampleFormat, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use nata_windows::disk_audio::{self, Recording, Resampler, WavSink};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{RecvTimeoutError, SyncSender, sync_channel},
    },
    thread::{self, JoinHandle},
    time::Duration,
};
fn host() -> Result<cpal::Host> {
    Ok(cpal::host_from_id(cpal::HostId::Wasapi)?)
}
pub fn devices() -> Result<Vec<String>> {
    let h = host()?;
    let mut names = h
        .input_devices()?
        .filter_map(|d| d.name().ok())
        .collect::<Vec<_>>();
    if let Ok(outputs) = h.output_devices() {
        names.extend(
            outputs
                .filter_map(|d| d.name().ok())
                .map(|n| format!("loopback:{n}")),
        );
    }
    Ok(names)
}
fn resolve(h: &cpal::Host, name: &str) -> Result<(Device, bool)> {
    if let Some(output) = name.strip_prefix("loopback:") {
        return Ok((
            h.output_devices()?
                .find(|d| d.name().ok().as_deref() == Some(output))
                .context("Выбранное устройство loopback отключено")?,
            true,
        ));
    }
    let d = if name.is_empty() || name == "auto" {
        h.default_input_device()
            .context("Нет микрофона по умолчанию")?
    } else {
        h.input_devices()?
            .find(|d| d.name().ok().as_deref() == Some(name))
            .context("Выбранный микрофон отключён")?
    };
    Ok((d, false))
}
pub fn describe(name: &str) -> Result<String> {
    let (d, loopback) = resolve(&host()?, name)?;
    let cfg = if loopback {
        d.default_output_config()?
    } else {
        d.default_input_config()?
    };
    Ok(format!(
        "{}: {} · {} Гц, {} канал(а)",
        if loopback {
            "Звук компьютера"
        } else {
            "Микрофон"
        },
        d.name()?,
        cfg.sample_rate().0,
        cfg.channels()
    ))
}
struct Track {
    stream: Option<Stream>,
    writer: Option<JoinHandle<Result<()>>>,
    path: PathBuf,
    bad: Arc<AtomicBool>,
    frames: Arc<AtomicU64>,
    peak: Arc<AtomicU64>,
    rate: u32,
}
impl Track {
    fn start(d: &Device, loopback: bool, path: PathBuf) -> Result<Self> {
        let c = if loopback {
            d.default_output_config()?
        } else {
            d.default_input_config()?
        };
        let fmt = c.sample_format();
        let c: StreamConfig = c.into();
        let rate = c.sample_rate.0;
        if !(8000..=192000).contains(&rate) || c.channels == 0 {
            bail!("Неподдерживаемый режим WASAPI")
        }
        // Bounded queue. If disk cannot keep up, signal a failed track; never silently drop audio.
        let (tx, rx) = sync_channel::<Vec<f32>>(32);
        let bad = Arc::new(AtomicBool::new(false));
        let frames = Arc::new(AtomicU64::new(0));
        let sink = WavSink::create(&path)?;
        let running = bad.clone();
        let counter = frames.clone();
        let peak = Arc::new(AtomicU64::new(0));
        let meter = peak.clone();
        let marker = path.with_extension("error");
        let writer = thread::Builder::new()
            .name("nata-wav-writer".into())
            .spawn(move || {
                let mut sink = sink;
                let result = (|| {
                    let mut resampler = Resampler::new(rate)?;
                    loop {
                        if running.load(Ordering::Acquire) {
                            let _ = mark_error(&marker);
                        }
                        match rx.recv_timeout(Duration::from_millis(250)) {
                            Ok(block) => {
                                let mut pcm =
                                    Vec::with_capacity(block.len() * 16000 / rate as usize + 2);
                                let max = block.iter().map(|x| x.abs()).fold(0., f32::max);
                                meter.fetch_max((max * 65536.) as u64, Ordering::Relaxed);
                                resampler.append(&block, &mut pcm);
                                counter.store(sink.append(&pcm)?, Ordering::Release);
                            }
                            Err(RecvTimeoutError::Disconnected) => break,
                            Err(RecvTimeoutError::Timeout) => {}
                        }
                    }
                    sink.finish()
                })();
                if result.is_err() {
                    running.store(true, Ordering::Release)
                };
                if running.load(Ordering::Acquire) {
                    let _ = mark_error(&marker);
                }
                result
            })?;
        let mut t = Self {
            stream: None,
            writer: Some(writer),
            path,
            bad,
            frames,
            peak,
            rate,
        };
        let stream = match fmt {
            SampleFormat::F32 => open::<f32>(d, &c, tx, &t.bad, |x| x),
            SampleFormat::I16 => open::<i16>(d, &c, tx, &t.bad, |x| x as f32 / 32768.),
            SampleFormat::I32 => open::<i32>(d, &c, tx, &t.bad, |x| x as f32 / 2147483648.),
            SampleFormat::U16 => open::<u16>(d, &c, tx, &t.bad, |x| (x as f32 - 32768.) / 32768.),
            SampleFormat::F64 => open::<f64>(d, &c, tx, &t.bad, |x| x as f32),
            SampleFormat::I8 => open::<i8>(d, &c, tx, &t.bad, |x| x as f32 / 128.),
            SampleFormat::U8 => open::<u8>(d, &c, tx, &t.bad, |x| (x as f32 - 128.) / 128.),
            _ => {
                drop(tx);
                bail!("Формат микрофона {fmt} пока не поддержан")
            }
        }?;
        t.stream = Some(stream);
        t.stream.as_ref().unwrap().play()?;
        Ok(t)
    }
    fn stop(&mut self) {
        drop(self.stream.take());
    }
    fn join(&mut self) {
        if let Some(w) = self.writer.take() {
            if !matches!(w.join(), Ok(Ok(()))) {
                self.bad.store(true, Ordering::Release);
            }
        }
        if self.failed() {
            let _ = mark_error(&self.path.with_extension("error"));
        }
    }
    fn failed(&self) -> bool {
        self.bad.load(Ordering::Acquire)
    }
}
impl Drop for Track {
    fn drop(&mut self) {
        self.stop();
        self.join();
    }
}
pub struct Recorder {
    primary: Track,
    fallback: Option<Track>,
    sent: u64,
    warning: Option<String>,
}
impl Recorder {
    /// A blank fallback disables the second track; `auto` is the current default capture endpoint.
    /// Explicitly prefixed `loopback:` selects the WASAPI render endpoint for loopback capture.
    pub fn start(name: &str, fallback: &str, session_dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(session_dir)?;
        let h = host()?;
        let p = resolve(&h, name)?;
        let mut warning = None;
        let f = if fallback.trim().is_empty() {
            None
        } else {
            match resolve(&h, fallback) {
                Ok(d) => Some(d),
                Err(e) => {
                    warning = Some(format!(
                        "Резервный WASAPI недоступен: {e}; запись идёт только с основной дорожки."
                    ));
                    None
                }
            }
        };
        let f = f.filter(|(d, _)| !same_source(&p.0, d));
        let primary = Track::start(&p.0, p.1, session_dir.join("primary.wav"))?;
        let fallback = match f {
            Some((d, loopback)) => {
                match Track::start(&d, loopback, session_dir.join("fallback.wav")) {
                    Ok(t) => Some(t),
                    Err(e) => {
                        warning = Some(format!(
                            "Резервная запись не запустилась: {e}; основная продолжается."
                        ));
                        None
                    }
                }
            }
            None => None,
        };
        Ok(Self {
            primary,
            fallback,
            sent: 0,
            warning,
        })
    }
    pub fn level(&self) -> f32 {
        let peak = self.primary.peak.swap(0, Ordering::Relaxed) as f32 / 65536.;
        (1. + peak.log10() / 3.).clamp(0., 1.)
    }
    pub fn warning(&self) -> Option<&str> {
        self.warning.as_deref()
    }
    pub fn drain_live(&mut self, min_raw: usize) -> Vec<f32> {
        // Preview reads only already written PCM and skips stale backlog, independent of recording length.
        let last = self.primary.frames.load(Ordering::Acquire);
        let min = (min_raw as u64 * 16000 / self.primary.rate as u64).max(1);
        if last < self.sent.saturating_add(min) {
            return Vec::new();
        }
        let first = self.sent.max(last.saturating_sub(32000));
        match disk_audio::live(&self.primary.path, first, last) {
            Ok(x) => {
                self.sent = last;
                x
            }
            Err(_) => Vec::new(),
        }
    }
    pub fn finish(mut self) -> Result<Recording> {
        self.primary.stop();
        if let Some(f) = &mut self.fallback {
            f.stop()
        }
        self.primary.join();
        if let Some(f) = &mut self.fallback {
            f.join()
        }
        Ok(Recording {
            primary: self.primary.path.clone(),
            fallback: self.fallback.as_ref().map(|x| x.path.clone()),
            primary_error: self.primary.failed(),
            fallback_error: self.fallback.as_ref().is_some_and(Track::failed),
        })
    }
}
impl Drop for Recorder {
    fn drop(&mut self) {
        self.primary.stop();
        if let Some(f) = &mut self.fallback {
            f.stop()
        }
        self.primary.join();
        if let Some(f) = &mut self.fallback {
            f.join()
        }
    }
}
fn mark_error(path: &Path) -> Result<()> {
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(f) => {
            f.sync_all()?;
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e.into()),
    }
}
fn same_source(a: &Device, b: &Device) -> bool {
    // CPAL WASAPI PartialEq compares IMMDevice::GetId, not friendly names or COM pointers.
    #[allow(unreachable_patterns)]
    match (a.as_inner(), b.as_inner()) {
        (cpal::platform::DeviceInner::Wasapi(a), cpal::platform::DeviceInner::Wasapi(b)) => a == b,
        _ => false,
    }
}
fn open<T: cpal::SizedSample + Copy + 'static>(
    d: &Device,
    c: &StreamConfig,
    tx: SyncSender<Vec<f32>>,
    bad: &Arc<AtomicBool>,
    f: fn(T) -> f32,
) -> Result<Stream> {
    let error = bad.clone();
    let bad = bad.clone();
    let ch = c.channels as usize;
    Ok(d.build_input_stream(
        c,
        move |s: &[T], _| {
            if bad.load(Ordering::Relaxed) {
                return;
            }
            // Limit individual messages so unusual driver callback sizes do not defeat the queue bound.
            for part in s.chunks(ch * 4096) {
                let b = part
                    .chunks_exact(ch)
                    .map(|p| p.iter().map(|x| f(*x)).sum::<f32>() / ch as f32)
                    .collect::<Vec<_>>();
                if tx.try_send(b).is_err() {
                    bad.store(true, Ordering::Release);
                    break;
                }
            }
        },
        move |_| error.store(true, Ordering::Release),
        None,
    )?)
}
