use anyhow::{Context, Result, bail};
use cpal::{
    Device, SampleFormat, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
pub const SECS: u64 = 120;
fn host() -> Result<cpal::Host> {
    Ok(cpal::host_from_id(cpal::HostId::Wasapi)?)
}
pub fn devices() -> Result<Vec<String>> {
    Ok(host()?
        .input_devices()?
        .filter_map(|d| d.name().ok())
        .collect())
}
pub struct Recorder {
    stream: Stream,
    rate: u32,
    data: Arc<Mutex<Vec<f32>>>,
    bad: Arc<AtomicBool>,
    sent: usize,
}
impl Recorder {
    pub fn start(name: &str) -> Result<Self> {
        let h = host()?;
        let d = if name.is_empty() {
            h.default_input_device()
                .context("Нет микрофона по умолчанию")?
        } else {
            h.input_devices()?
                .find(|d| d.name().ok().as_deref() == Some(name))
                .context("Выбранный микрофон отключён")?
        };
        let c = d.default_input_config()?;
        let fmt = c.sample_format();
        let c: StreamConfig = c.into();
        let rate = c.sample_rate.0;
        if !(8000..=192000).contains(&rate) || c.channels == 0 {
            bail!("Неподдерживаемый режим WASAPI")
        }
        let data = Arc::new(Mutex::new(Vec::new()));
        let bad = Arc::new(AtomicBool::new(false));
        let stream = match fmt {
            SampleFormat::F32 => open::<f32>(&d, &c, &data, &bad, |x| x)?,
            SampleFormat::I16 => open::<i16>(&d, &c, &data, &bad, |x| x as f32 / 32768.)?,
            SampleFormat::I32 => open::<i32>(&d, &c, &data, &bad, |x| x as f32 / 2147483648.)?,
            SampleFormat::U16 => {
                open::<u16>(&d, &c, &data, &bad, |x| (x as f32 - 32768.) / 32768.)?
            }
            SampleFormat::F64 => open::<f64>(&d, &c, &data, &bad, |x| x as f32)?,
            SampleFormat::I8 => open::<i8>(&d, &c, &data, &bad, |x| x as f32 / 128.)?,
            SampleFormat::U8 => open::<u8>(&d, &c, &data, &bad, |x| (x as f32 - 128.) / 128.)?,
            _ => bail!("Формат микрофона {fmt} пока не поддержан"),
        };
        stream.play()?;
        Ok(Self {
            stream,
            rate,
            data,
            bad,
            sent: 0,
        })
    }
    /// Порция новых сэмплов для живого предпросмотра (16 кГц моно f32).
    /// Накапливаемые данные не удаляются — итоговое распознавание берёт всё.
    pub fn drain_live(&mut self, min_raw: usize) -> Vec<f32> {
        let a = self.data.lock().unwrap_or_else(|e| e.into_inner());
        if a.len() < self.sent.saturating_add(min_raw) {
            return Vec::new();
        }
        let chunk = a[self.sent..].to_vec();
        let new_len = a.len();
        drop(a);
        self.sent = new_len;
        nata_windows::core::pcm16k(&chunk, self.rate).unwrap_or_default()
    }
    pub fn finish(self) -> Result<Vec<f32>> {
        drop(self.stream);
        if self.bad.load(Ordering::Relaxed) {
            bail!("WASAPI: устройство перестало отвечать. Аудио не отправлено.")
        }
        let mut a = self.data.lock().unwrap_or_else(|e| e.into_inner());
        if a.len() < self.rate as usize / 5 {
            bail!("Запись короче 0,2 с")
        }
        nata_windows::core::pcm16k(&std::mem::take(&mut *a), self.rate)
    }
}
fn open<T: cpal::SizedSample + Copy + 'static>(
    d: &Device,
    c: &StreamConfig,
    a: &Arc<Mutex<Vec<f32>>>,
    bad: &Arc<AtomicBool>,
    f: fn(T) -> f32,
) -> Result<Stream> {
    let a = a.clone();
    let bad = bad.clone();
    let ch = c.channels as usize;
    let max = c.sample_rate.0 as usize * SECS as usize;
    Ok(d.build_input_stream(
        c,
        move |s: &[T], _| {
            let mut b = a.lock().unwrap_or_else(|e| e.into_inner());
            let room = max.saturating_sub(b.len());
            b.extend(
                s.chunks_exact(ch)
                    .take(room)
                    .map(|p| p.iter().map(|x| f(*x)).sum::<f32>() / ch as f32),
            );
        },
        move |_| bad.store(true, Ordering::Relaxed),
        None,
    )?)
}
