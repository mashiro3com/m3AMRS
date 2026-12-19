//! Shared playback state, the cpal output stream and the audio callback.
//!
//! The callback is lock-free: samples live in a `Loaded` snapshot reached through an
//! `AtomicPtr`. The wet buffer is a vector of `AtomicU32` (f32 bits), so the render
//! thread can write while the callback reads without any lock. A replaced snapshot is
//! kept alive in a "grave" for a few seconds, so a callback that still holds the old
//! pointer never touches freed memory.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, FromSample, SizedSample, Stream, StreamConfig};
use restore_core::AudioBuffer;
use std::sync::atomic::{
    AtomicBool, AtomicI64, AtomicPtr, AtomicU32, AtomicU64,
    Ordering::{AcqRel, Acquire, Relaxed},
};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const CHUNK_SECS: f64 = 10.0;
pub const PAD_SECS: f64 = 1.5;
pub const XFADE_SECS: f64 = 0.1;
pub const PEAK_COLS: usize = 2400;

/// Immutable dry audio plus the progressively rendered wet audio of one loaded file.
pub struct Loaded {
    pub dry: Arc<AudioBuffer>,
    pub wet: Vec<Vec<AtomicU32>>,
    /// Chunk has ever been rendered (usable for playback, possibly stale).
    pub has: Vec<AtomicBool>,
    pub chunk_len: usize,
}

impl Loaded {
    pub fn new(dry: Arc<AudioBuffer>) -> Self {
        let chunk_len = ((dry.sample_rate as f64 * CHUNK_SECS) as usize).max(1);
        let n = dry.frames().div_ceil(chunk_len);
        // Until rendered, wet == dry (flagged by `has`).
        let wet = dry.channels.iter().map(|c| c.iter().map(|v| AtomicU32::new(v.to_bits())).collect()).collect();
        Loaded { dry, wet, has: (0..n).map(|_| AtomicBool::new(false)).collect(), chunk_len }
    }

    #[inline]
    pub fn wet_get(&self, c: usize, i: usize) -> f32 {
        self.wet[c.min(self.wet.len() - 1)].get(i).map_or(0.0, |v| f32::from_bits(v.load(Relaxed)))
    }

    #[inline]
    pub fn wet_set(&self, c: usize, i: usize, v: f32) {
        self.wet[c][i].store(v.to_bits(), Relaxed);
    }

    pub fn has_chunk(&self, chunk: usize) -> bool {
        self.has.get(chunk).is_some_and(|h| h.load(Relaxed))
    }

    /// Copy `n` wet samples of channel `c` starting at `pos` (zero padded).
    pub fn wet_vec(&self, c: usize, pos: usize, n: usize) -> Vec<f32> {
        (0..n).map(|i| self.wet_get(c, pos + i)).collect()
    }

    pub fn wet_buffer(&self) -> AudioBuffer {
        let n = self.dry.frames();
        AudioBuffer::new(self.dry.sample_rate, (0..self.wet.len()).map(|c| self.wet_vec(c, 0, n)).collect())
    }
}

/// State only touched by non-realtime threads.
pub struct Meta {
    /// Chunk matches the latest parameter revision.
    pub fresh: Vec<bool>,
    pub wet_peaks: Vec<(f32, f32)>,
}

pub struct Shared {
    loaded: AtomicPtr<Loaded>,
    grave: Mutex<Vec<(Instant, Arc<Loaded>)>>,
    pub meta: Mutex<Meta>,
    pub pos: AtomicU64,
    pub seek: AtomicI64,
    pub playing: AtomicBool,
    pub use_wet: AtomicBool,
    pub diff: AtomicBool,
    pub mono: AtomicBool,
    pub looping: AtomicBool,
    pub loop_start: AtomicU64,
    /// 0 = no range (loop the whole file).
    pub loop_end: AtomicU64,
    pub finished: AtomicBool,
    pub volume: AtomicU32,
    pub match_gain: AtomicU32,
    /// Device buffer underruns reported by the audio backend.
    pub underruns: AtomicU64,
    /// Set by the stream error callback when the device went away / changed.
    pub stream_error: AtomicBool,
    pub peaks_rev: AtomicU64,
    pub chunks_total: AtomicU64,
    pub chunks_fresh: AtomicU64,
    pub revision: AtomicU64,
    pub cb_rate: AtomicU32,
}

impl Shared {
    pub fn new() -> Arc<Self> {
        Arc::new(Shared {
            loaded: AtomicPtr::new(std::ptr::null_mut()),
            grave: Mutex::new(Vec::new()),
            meta: Mutex::new(Meta { fresh: vec![], wet_peaks: vec![] }),
            pos: AtomicU64::new(0),
            seek: AtomicI64::new(-1),
            playing: AtomicBool::new(false),
            use_wet: AtomicBool::new(true),
            diff: AtomicBool::new(false),
            mono: AtomicBool::new(false),
            looping: AtomicBool::new(false),
            loop_start: AtomicU64::new(0),
            loop_end: AtomicU64::new(0),
            finished: AtomicBool::new(false),
            volume: AtomicU32::new(0.8f32.to_bits()),
            match_gain: AtomicU32::new(1.0f32.to_bits()),
            underruns: AtomicU64::new(0),
            stream_error: AtomicBool::new(false),
            peaks_rev: AtomicU64::new(0),
            chunks_total: AtomicU64::new(0),
            chunks_fresh: AtomicU64::new(0),
            revision: AtomicU64::new(0),
            cb_rate: AtomicU32::new(0),
        })
    }

    pub fn f(&self, a: &AtomicU32) -> f32 {
        f32::from_bits(a.load(Relaxed))
    }

    /// Make `l` the current file. The previous snapshot stays alive for 5 s (callback safety).
    pub fn publish(&self, l: Arc<Loaded>) {
        let n = l.has.len();
        {
            let mut m = self.meta.lock().unwrap();
            m.fresh = vec![false; n];
            m.wet_peaks = vec![(0.0, 0.0); PEAK_COLS];
        }
        let new = Arc::into_raw(l) as *mut Loaded;
        let old = self.loaded.swap(new, AcqRel);
        let mut g = self.grave.lock().unwrap();
        if !old.is_null() {
            // SAFETY: `old` came from `Arc::into_raw` in a previous `publish`; ownership returns here.
            g.push((Instant::now(), unsafe { Arc::from_raw(old) }));
        }
        g.retain(|(t, _)| t.elapsed() < Duration::from_secs(5));
    }

    /// A counted reference to the current snapshot (for non-realtime threads).
    pub fn current(&self) -> Option<Arc<Loaded>> {
        let p = self.loaded.load(Acquire);
        if p.is_null() {
            return None;
        }
        // SAFETY: a replaced snapshot is parked in `grave` for 5 s, far longer than this call takes.
        unsafe {
            Arc::increment_strong_count(p as *const Loaded);
            Some(Arc::from_raw(p as *const Loaded))
        }
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        let p = self.loaded.swap(std::ptr::null_mut(), AcqRel);
        if !p.is_null() {
            // SAFETY: pointer from `Arc::into_raw`.
            drop(unsafe { Arc::from_raw(p) });
        }
    }
}

struct Cb {
    pos: f64,
    play: f32,
    mix: f32,
    vol: f32,
    fade_in: f32,
    mg: f32,
}

impl Cb {
    fn fill(&mut self, out: &mut [f32], dev_ch: usize, dev_rate: u32, sh: &Shared) {
        let n_frames = out.len() / dev_ch;
        out.fill(0.0);
        let p = sh.loaded.load(Acquire);
        if p.is_null() {
            return;
        }
        // SAFETY: see `Shared::publish` (replaced snapshots outlive any callback).
        let st: &Loaded = unsafe { &*p };
        let frames = st.dry.frames();
        if frames == 0 || st.dry.channels.is_empty() {
            return;
        }
        let nch = st.dry.channels.len();
        let src_rate = st.dry.sample_rate as f64;
        let step = src_rate / dev_rate as f64;
        let same_rate = (src_rate - dev_rate as f64).abs() < 0.5;
        let s = sh.seek.swap(-1, Relaxed);
        if s >= 0 {
            self.pos = (s as f64).min(frames as f64);
            self.fade_in = 0.0;
        }
        let playing = sh.playing.load(Relaxed);
        let want_wet = sh.use_wet.load(Relaxed);
        let diff = sh.diff.load(Relaxed);
        let mono = sh.mono.load(Relaxed);
        let looping = sh.looping.load(Relaxed);
        let (ls, le) = (sh.loop_start.load(Relaxed), sh.loop_end.load(Relaxed));
        let vol_t = sh.f(&sh.volume);
        let mg_t = sh.f(&sh.match_gain);
        let k_fast = 1.0 - (-1.0 / (0.02 * dev_rate as f32)).exp();
        let k_slow = 1.0 - (-1.0 / (0.05 * dev_rate as f32)).exp();
        let dry_at = |c: usize, i: usize| st.dry.channels[c.min(nch - 1)].get(i).copied().unwrap_or(0.0);
        for f in 0..n_frames {
            self.play += ((if playing { 1.0 } else { 0.0 }) - self.play) * k_fast;
            self.mix += ((if want_wet || diff { 1.0 } else { 0.0 }) - self.mix) * k_fast;
            self.vol += (vol_t - self.vol) * k_slow;
            self.mg += (mg_t - self.mg) * k_slow;
            self.fade_in = (self.fade_in + k_fast).min(1.0);
            if self.play < 1e-4 && !playing {
                continue;
            }
            if looping && le > ls && self.pos >= le as f64 {
                self.pos = ls as f64;
            }
            let i0 = self.pos as usize;
            if i0 >= frames {
                if looping {
                    self.pos = 0.0;
                    continue;
                }
                sh.playing.store(false, Relaxed);
                sh.finished.store(true, Relaxed);
                self.pos = frames as f64;
                break;
            }
            let frac = (self.pos - i0 as f64) as f32;
            let has_wet = st.has_chunk(i0 / st.chunk_len);
            let mut l = [0.0f32; 2];
            for c in 0..2 {
                let (d, w) = if same_rate {
                    (dry_at(c, i0), if has_wet { st.wet_get(c, i0) } else { dry_at(c, i0) })
                } else {
                    let d = dry_at(c, i0) * (1.0 - frac) + dry_at(c, i0 + 1) * frac;
                    let w = if has_wet { st.wet_get(c, i0) * (1.0 - frac) + st.wet_get(c, i0 + 1) * frac } else { d };
                    (d, w)
                };
                l[c] = if diff { w - d } else { (1.0 - self.mix) * d + self.mix * w * self.mg };
            }
            if mono {
                let m = 0.5 * (l[0] + l[1]);
                l = [m, m];
            }
            let g = self.vol * self.play * self.fade_in;
            let o = &mut out[f * dev_ch..(f + 1) * dev_ch];
            if dev_ch == 1 {
                o[0] = 0.5 * (l[0] + l[1]) * g;
            } else {
                o[0] = l[0] * g;
                o[1] = l[1] * g;
            }
            self.pos += step;
        }
        sh.pos.store(self.pos as u64, Relaxed);
    }
}

pub struct Output {
    _stream: Stream,
    pub device_name: String,
    pub device_id: String,
    pub rate: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
}

fn device_label(d: &cpal::Device) -> String {
    d.description().map(|x| x.name().to_string()).or_else(|_| d.id().map(|i| i.to_string())).unwrap_or_else(|_| "?".into())
}

pub fn list_devices() -> Vec<DeviceInfo> {
    let host = cpal::default_host();
    let Ok(it) = host.output_devices() else { return vec![] };
    it.filter_map(|d| Some(DeviceInfo { id: d.id().ok()?.to_string(), name: device_label(&d) })).collect()
}

fn build<T: SizedSample + FromSample<f32> + 'static>(
    device: &cpal::Device,
    cfg: StreamConfig,
    sh: Arc<Shared>,
) -> Result<Stream, String> {
    let (ch, rate) = (cfg.channels as usize, cfg.sample_rate);
    let mut cb = Cb { pos: sh.pos.load(Relaxed) as f64, play: 0.0, mix: 1.0, vol: 0.8, fade_in: 1.0, mg: 1.0 };
    let mut tmp: Vec<f32> = Vec::new();
    let sh2 = sh.clone();
    let sh_err = sh.clone();
    device
        .build_output_stream(
            cfg,
            move |data: &mut [T], _| {
                if tmp.len() != data.len() {
                    tmp.resize(data.len(), 0.0);
                }
                cb.fill(&mut tmp, ch, rate, &sh2);
                for (o, &v) in data.iter_mut().zip(tmp.iter()) {
                    *o = T::from_sample(v);
                }
            },
            move |e: cpal::Error| match e.kind() {
                ErrorKind::Xrun => {
                    sh_err.underruns.fetch_add(1, Relaxed);
                }
                ErrorKind::RealtimeDenied => {}
                _ => sh_err.stream_error.store(true, Relaxed),
            },
            None,
        )
        .map_err(|e| e.to_string())
}

/// Open the named output device (cpal device id string); falls back to the system default.
pub fn start(sh: Arc<Shared>, device_id: Option<&str>) -> Result<Output, String> {
    let host = cpal::default_host();
    let chosen = device_id.and_then(|id| id.parse::<cpal::DeviceId>().ok()).and_then(|id| host.device_by_id(&id));
    let device = match chosen {
        Some(d) => d,
        None => host.default_output_device().ok_or("no output device")?,
    };
    let id = device.id().map(|i| i.to_string()).unwrap_or_default();
    let name = device_label(&device);
    let conf = device.default_output_config().map_err(|e| e.to_string())?;
    let fmt = conf.sample_format();
    let cfg: StreamConfig = conf.into();
    let rate = cfg.sample_rate;
    sh.cb_rate.store(rate, Relaxed);
    let stream = match fmt {
        cpal::SampleFormat::F32 => build::<f32>(&device, cfg, sh)?,
        cpal::SampleFormat::I16 => build::<i16>(&device, cfg, sh)?,
        cpal::SampleFormat::I32 => build::<i32>(&device, cfg, sh)?,
        other => return Err(format!("unsupported device sample format {other}")),
    };
    stream.play().map_err(|e| e.to_string())?;
    Ok(Output { _stream: stream, device_name: name, device_id: id, rate })
}
