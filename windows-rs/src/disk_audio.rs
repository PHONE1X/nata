//! Bounded-memory PCM16/16 kHz WAV recording, recovery and reading.
use anyhow::{Context, Result, bail};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};
const RATE: u32 = 16000;
const HEADER: u64 = 44;
const MAX_BYTES: u64 = (u32::MAX as u64 - 36) & !1;

fn header(n: u32) -> [u8; 44] {
    let mut h = [0; 44];
    h[..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(36 + n).to_le_bytes());
    h[8..16].copy_from_slice(b"WAVEfmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&1u16.to_le_bytes());
    h[22..24].copy_from_slice(&1u16.to_le_bytes());
    h[24..28].copy_from_slice(&16000u32.to_le_bytes());
    h[28..32].copy_from_slice(&32000u32.to_le_bytes());
    h[32..34].copy_from_slice(&2u16.to_le_bytes());
    h[34..36].copy_from_slice(&16u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&n.to_le_bytes());
    h
}
fn u32le(x: &[u8]) -> u32 {
    u32::from_le_bytes(x.try_into().expect("4 bytes"))
}
fn u16le(x: &[u8]) -> u16 {
    u16::from_le_bytes(x.try_into().expect("2 bytes"))
}
/// A resampling area integral with integer-phase continuity across arbitrary input blocks.
/// Upsampling holds each input sample over its time interval; rate conversion never restarts at a callback boundary.
pub struct Resampler {
    rate: u32,
    used: u32,
    sum: f64,
}
impl Resampler {
    pub fn new(rate: u32) -> Result<Self> {
        if !(8000..=192000).contains(&rate) {
            bail!("Некорректная частота записи")
        };
        Ok(Self {
            rate,
            used: 0,
            sum: 0.,
        })
    }
    pub fn append(&mut self, data: &[f32], out: &mut Vec<i16>) {
        for &v in data {
            let x = if v.is_finite() {
                v.clamp(-1., 1.) as f64
            } else {
                0.
            };
            let mut left = RATE;
            while left > 0 {
                let n = left.min(self.rate - self.used);
                self.sum += x * n as f64;
                self.used += n;
                left -= n;
                if self.used == self.rate {
                    out.push((self.sum / self.rate as f64 * 32767.).round() as i16);
                    self.sum = 0.;
                    self.used = 0;
                }
            }
        }
    }
}
/// Writes a canonical WAV with a periodically refreshed header. Never stores the entire recording in RAM.
/// On abnormal exit, recover() uses intact PCM after the header, including the last uncommitted block.
pub struct WavSink {
    file: File,
    bytes: u64,
    since_header: u64,
}
impl WavSink {
    pub fn create(path: &Path) -> Result<Self> {
        let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
        file.write_all(&header(0))?;
        file.sync_data()?;
        Ok(Self {
            file,
            bytes: 0,
            since_header: 0,
        })
    }
    pub fn append(&mut self, pcm: &[i16]) -> Result<u64> {
        let n = (pcm.len() as u64)
            .checked_mul(2)
            .context("Слишком большой блок")?;
        if self.bytes.saturating_add(n) > MAX_BYTES {
            bail!("Достигнут предел размера WAV (~37 часов при 16 кГц)")
        }
        let mut bytes = Vec::with_capacity(n as usize);
        for sample in pcm {
            bytes.extend(sample.to_le_bytes());
        }
        self.file.write_all(&bytes)?;
        self.bytes += n;
        self.since_header += n;
        if self.since_header >= 32000 {
            self.checkpoint()?;
        }
        Ok(self.bytes / 2)
    }
    pub fn checkpoint(&mut self) -> Result<()> {
        // Rewrite only lengths: a process crash mid-write cannot damage the format identifiers.
        self.file.seek(SeekFrom::Start(4))?;
        self.file
            .write_all(&(36 + self.bytes as u32).to_le_bytes())?;
        self.file.seek(SeekFrom::Start(40))?;
        self.file.write_all(&(self.bytes as u32).to_le_bytes())?;
        self.file.seek(SeekFrom::Start(44 + self.bytes))?;
        self.file.sync_data()?;
        self.since_header = 0;
        Ok(())
    }
    pub fn finish(mut self) -> Result<()> {
        self.checkpoint()
    }
}
/// Only for our own recorded canonical WAV files, not arbitrary imported audio.
pub fn recover(path: &Path) -> Result<()> {
    let mut f = OpenOptions::new().read(true).write(true).open(path)?;
    let size = f.metadata()?.len();
    if size < HEADER {
        bail!("Неполный WAV-заголовок")
    }
    let mut h = [0; 44];
    f.read_exact(&mut h)?;
    let expected = header(0);
    if h[..4] != expected[..4] || h[8..40] != expected[8..40] {
        bail!("Не наш формат WAV")
    }
    let n = (size - HEADER) & !1;
    if n > MAX_BYTES {
        bail!("WAV слишком велик")
    }
    f.set_len(HEADER + n)?;
    f.seek(SeekFrom::Start(4))?;
    f.write_all(&(36 + n as u32).to_le_bytes())?;
    f.seek(SeekFrom::Start(40))?;
    f.write_all(&(n as u32).to_le_bytes())?;
    f.sync_data()?;
    Ok(())
}
#[derive(Debug, Clone)]
pub struct Recording {
    pub primary: PathBuf,
    pub fallback: Option<PathBuf>,
    pub primary_error: bool,
    pub fallback_error: bool,
}
impl Recording {
    /// Choose a decodable/long enough track. Silence is <= -80 dBFS peak.
    /// A failed primary is replaced by a complete fallback; otherwise fail explicitly, preserving partial audio.
    pub fn select(&self) -> Result<PathBuf> {
        let p = peak(&self.primary).ok();
        let f = self.fallback.as_ref().and_then(|x| peak(x).ok());
        let live = |x: Option<f32>| x.is_some_and(|db| db > -80.);
        if f.is_some()
            && !self.fallback_error
            && (p.is_none() || self.primary_error || (live(f) && !live(p)))
        {
            return Ok(self.fallback.as_ref().unwrap().clone());
        }
        if p.is_some() && !self.primary_error {
            return Ok(self.primary.clone());
        }
        bail!("Нет полной пригодной дорожки; WAV сохранены для восстановления")
    }
}
/// WAV importer supports PCM16 or IEEE float32, mono or multiple channels; unknown chunks skipped.
/// Each iterator item is independently converted to 16 kHz mono. Uses bounded chunks, not read_to_end.
pub struct WavChunks {
    file: File,
    rate: u32,
    channels: usize,
    bits: usize,
    format: u16,
    frames: u64,
    chunk_frames: usize,
}
impl WavChunks {
    pub fn open(path: &Path, seconds: u32) -> Result<Self> {
        if !(1..=120).contains(&seconds) {
            bail!("Чанк должен быть 1–120 с")
        }
        let mut file = File::open(path)?;
        let length = file.metadata()?.len();
        let mut root = [0; 12];
        file.read_exact(&mut root)?;
        if &root[..4] != b"RIFF" || &root[8..] != b"WAVE" {
            bail!("Ожидается RIFF WAV")
        }
        let end = 8 + u32le(&root[4..8]) as u64;
        if end > length {
            bail!("WAV обрезан")
        };
        let mut fmt = None;
        let mut data = None;
        while file.stream_position()?.saturating_add(8) <= end {
            let mut tag = [0; 8];
            file.read_exact(&mut tag)?;
            let n = u32le(&tag[4..]) as u64;
            let pos = file.stream_position()?;
            if pos.saturating_add(n) > end {
                bail!("WAV обрезан")
            }
            if &tag[..4] == b"fmt " && n >= 16 {
                let mut x = [0; 16];
                file.read_exact(&mut x)?;
                fmt = Some((
                    u16le(&x[..2]),
                    u16le(&x[2..4]) as usize,
                    u32le(&x[4..8]),
                    u16le(&x[14..]) as usize,
                    u16le(&x[12..14]) as usize,
                ));
            } else if &tag[..4] == b"data" {
                data = Some((pos, n));
            }
            if fmt.is_some() && data.is_some() {
                break;
            }
            file.seek(SeekFrom::Start(pos + n + (n & 1)))?;
        }
        let (format, channels, rate, bits, align) = fmt.context("Нет WAV fmt")?;
        let (start, n) = data.context("Нет WAV data")?;
        if !matches!((format, bits), (1, 16) | (3, 32))
            || !(1..=8).contains(&channels)
            || !(8000..=192000).contains(&rate)
            || align != channels * bits / 8
            || n % align as u64 != 0
        {
            bail!("Поддерживается PCM16/float32 WAV, 8–192 кГц, до 8 каналов")
        }
        file.seek(SeekFrom::Start(start))?;
        Ok(Self {
            file,
            rate,
            channels,
            bits,
            format,
            frames: n / align as u64,
            chunk_frames: (rate * seconds) as usize,
        })
    }
    pub fn duration(&self) -> f64 {
        self.frames as f64 / self.rate as f64
    }
}
impl Iterator for WavChunks {
    type Item = Result<Vec<f32>>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.frames == 0 {
            return None;
        }
        let count = self.frames.min(self.chunk_frames as u64) as usize;
        self.frames -= count as u64;
        let r = (|| {
            if self.rate == RATE && self.channels == 1 && self.format == 1 && self.bits == 16 {
                let mut b = vec![0; count * 2];
                self.file.read_exact(&mut b)?;
                return Ok(b
                    .chunks_exact(2)
                    .map(|p| i16::from_le_bytes([p[0], p[1]]) as f32 / 32768.)
                    .collect());
            }
            let stride = self.channels * self.bits / 8;
            let width = self.bits / 8;
            // Decode in small blocks even if input is multi-channel at high sample rate.
            let mut resampler = Resampler::new(self.rate)?;
            let mut result = Vec::with_capacity(count * 16000 / self.rate as usize);
            let mut remain = count;
            while remain != 0 {
                let frames = remain.min(4096);
                let mut b = vec![0; frames * stride];
                self.file.read_exact(&mut b)?;
                let mono = b
                    .chunks_exact(stride)
                    .map(|p| {
                        p.chunks_exact(width)
                            .map(|x| {
                                if self.format == 1 {
                                    i16::from_le_bytes(x.try_into().unwrap()) as f32 / 32768.
                                } else {
                                    let v = f32::from_le_bytes(x.try_into().unwrap());
                                    if v.is_finite() { v.clamp(-1., 1.) } else { 0. }
                                }
                            })
                            .sum::<f32>()
                            / self.channels as f32
                    })
                    .collect::<Vec<_>>();
                resampler.append(&mono, &mut result);
                remain -= frames;
            }
            Ok(result.into_iter().map(|x| x as f32 / 32768.).collect())
        })();
        if r.is_err() {
            self.frames = 0;
        }
        Some(r)
    }
}
pub fn peak(path: &Path) -> Result<f32> {
    let reader = WavChunks::open(path, 10)?;
    if reader.duration() < 0.2 {
        bail!("Запись короче 0,2 с")
    }
    let mut peak = 0f32;
    for c in reader {
        peak = c?.iter().map(|x| x.abs()).fold(peak, f32::max);
    }
    Ok(if peak == 0. {
        f32::NEG_INFINITY
    } else {
        20. * peak.log10()
    })
}
/// Read committed canonical 16 kHz samples for preview. Ignores checkpointed length deliberately.
pub fn live(path: &Path, first: u64, last: u64) -> Result<Vec<f32>> {
    if last < first || last - first > 32000 {
        bail!("Некорректный диапазон preview")
    }
    let mut f = File::open(path)?;
    f.seek(SeekFrom::Start(HEADER + first * 2))?;
    let mut b = vec![0; ((last - first) * 2) as usize];
    f.read_exact(&mut b)?;
    Ok(b.chunks_exact(2)
        .map(|p| i16::from_le_bytes([p[0], p[1]]) as f32 / 32768.)
        .collect())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn make(path: &Path, pcm: &[i16]) {
        let mut w = WavSink::create(path).unwrap();
        w.append(pcm).unwrap();
        w.finish().unwrap()
    }
    #[test]
    fn exact_chunks_and_recovery() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("x.wav");
        let total = 16000 * 3 + 9;
        let x = (0..total).map(|i| (i % 1000) as i16).collect::<Vec<_>>();
        let mut w = WavSink::create(&p).unwrap();
        w.append(&x[..16001]).unwrap();
        w.append(&x[16001..]).unwrap();
        drop(w);
        recover(&p).unwrap();
        let out = WavChunks::open(&p, 1)
            .unwrap()
            .collect::<Result<Vec<_>>>()
            .unwrap();
        assert_eq!(
            out.iter().map(Vec::len).collect::<Vec<_>>(),
            [16000, 16000, 16000, 9]
        );
        assert_eq!(
            out.concat(),
            x.iter().map(|&v| v as f32 / 32768.).collect::<Vec<_>>()
        );
    }
    #[test]
    fn resampling_phase() {
        for rate in [8000, 44100, 48000, 96000, 192000] {
            let input = (0..rate + 19)
                .map(|i| (i % 32) as f32 / 40.)
                .collect::<Vec<_>>();
            let mut a = vec![];
            Resampler::new(rate).unwrap().append(&input, &mut a);
            let mut b = vec![];
            let mut r = Resampler::new(rate).unwrap();
            for q in input.chunks(137) {
                r.append(q, &mut b)
            }
            assert_eq!(a, b);
            assert_eq!(a.len(), input.len() * 16000 / rate as usize);
        }
    }
    #[test]
    fn choose_and_preserve() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("p.wav");
        let q = d.path().join("q.wav");
        make(&p, &vec![0; 4000]);
        make(&q, &vec![100; 4000]);
        let r = Recording {
            primary: p.clone(),
            fallback: Some(q.clone()),
            primary_error: false,
            fallback_error: false,
        };
        assert_eq!(r.select().unwrap(), q);
        std::fs::write(&p, b"bad").unwrap();
        assert_eq!(r.select().unwrap(), q);
        assert!(p.exists());
        assert!(q.exists());
    }
    #[test]
    fn one_hour_sparse_dual_track() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("primary.wav");
        let f = dir.path().join("fallback.wav");
        let samples = 16000u64 * 3600;
        for path in [&p, &f] {
            drop(WavSink::create(path).unwrap());
            let mut w = OpenOptions::new().write(true).open(path).unwrap();
            w.set_len(44 + samples * 2).unwrap();
            if path == &f {
                w.seek(SeekFrom::Start(44 + (samples - 1) * 2)).unwrap();
                w.write_all(&327i16.to_le_bytes()).unwrap();
            }
            drop(w);
            recover(path).unwrap();
        }
        let rec = Recording {
            primary: p,
            fallback: Some(f.clone()),
            primary_error: false,
            fallback_error: false,
        };
        assert_eq!(rec.select().unwrap(), f);
        let chunks = WavChunks::open(&f, 15).unwrap();
        let mut total = 0;
        let mut max_count = 0;
        let mut blocks = 0;
        for c in chunks {
            let c = c.unwrap();
            max_count = max_count.max(c.len());
            total += c.len() as u64;
            blocks += 1;
        }
        assert_eq!(total, samples);
        assert_eq!(blocks, 240);
        assert_eq!(max_count, 240000);
    }
}
