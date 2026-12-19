//! Background preview renderer: processes the file in chunks (nearest the playhead
//! first) with context padding, and stitches them with short cross-fades.

use crate::audio::{Loaded, Shared, PAD_SECS, PEAK_COLS, XFADE_SECS};
use restore_core::{AudioBuffer, Params};
use restore_dsp::{limiter, run_stages, Advanced, Context};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;

pub struct Job {
    pub rev: u64,
    pub params: Params,
    pub adv: Advanced,
    pub ctx: Context,
    pub src_lufs: Option<f32>,
    /// Separated stems for per-instrument editing (same length as the file), with their controls.
    pub stems: Option<Arc<Vec<AudioBuffer>>>,
    pub stem_ctl: Vec<restore_engine::StemControl>,
}

fn recompute_peaks(sh: &Shared, ld: &Loaded, a: usize, b: usize) {
    let frames = ld.dry.frames().max(1);
    let c0 = a * PEAK_COLS / frames;
    let c1 = ((b * PEAK_COLS).div_ceil(frames) + 1).min(PEAK_COLS);
    let mut out = Vec::with_capacity(c1.saturating_sub(c0));
    for c in c0..c1 {
        let (s, e) = (c * frames / PEAK_COLS, ((c + 1) * frames / PEAK_COLS).min(frames));
        let (mut lo, mut hi) = (0.0f32, 0.0f32);
        for ch in 0..ld.wet.len() {
            for i in s..e.max(s) {
                let v = ld.wet_get(ch, i);
                lo = lo.min(v);
                hi = hi.max(v);
            }
        }
        out.push((lo, hi));
    }
    let mut m = sh.meta.lock().unwrap();
    for (k, p) in out.into_iter().enumerate() {
        if let Some(slot) = m.wet_peaks.get_mut(c0 + k) {
            *slot = p;
        }
    }
}

pub fn worker(rx: Receiver<Job>, sh: Arc<Shared>) {
    let mut pending: Option<Job> = None;
    loop {
        let job = match pending.take() {
            Some(j) => j,
            None => match rx.recv() {
                Ok(j) => j,
                Err(_) => return,
            },
        };
        // Drain the queue; true when a newer job (or a disconnect) arrived.
        let newer = |pending: &mut Option<Job>| -> bool {
            let mut got = false;
            loop {
                match rx.try_recv() {
                    Ok(j) => {
                        *pending = Some(j);
                        got = true;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return true,
                }
            }
            got
        };
        let Some(ld) = sh.current() else { continue };
        let dry = ld.dry.clone();
        let (chunk_len, n_chunks) = (ld.chunk_len, ld.has.len());
        let frames = dry.frames();
        if frames == 0 || n_chunks == 0 {
            continue;
        }
        let rate = dry.sample_rate as f64;
        let (pad, xf) = ((PAD_SECS * rate) as usize, (XFADE_SECS * rate) as usize);
        sh.meta.lock().unwrap().fresh.iter_mut().for_each(|f| *f = false);
        sh.chunks_total.store(n_chunks as u64, Relaxed);
        sh.chunks_fresh.store(0, Relaxed);
        let mut done = vec![false; n_chunks];
        let mut energy = vec![(0.0f64, 0.0f64); n_chunks];

        'chunks: for _ in 0..n_chunks {
            if newer(&mut pending) {
                break 'chunks;
            }
            // Nearest unfinished chunk to the playhead.
            let pos = sh.pos.load(Relaxed) as usize;
            let cur = (pos / chunk_len).min(n_chunks - 1);
            let Some(ci) = (0..n_chunks).filter(|&i| !done[i]).min_by_key(|&i| (i as i64 - cur as i64).abs()) else {
                break;
            };
            let (a, b) = (ci * chunk_len, ((ci + 1) * chunk_len).min(frames));
            let (ra, rb) = (a.saturating_sub(pad.max(xf)), (b + pad.max(xf)).min(frames));
            let mut seg = AudioBuffer::new(dry.sample_rate, dry.channels.iter().map(|c| c[ra..rb].to_vec()).collect());
            let params = job.params.validated();
            let seg_ctx = Context {
                cutoff_hz: job.ctx.cutoff_hz,
                ai_delta: job.ctx.ai_delta.as_ref().filter(|d| d.frames() == frames && d.sample_rate == dry.sample_rate).map(|d| {
                    Arc::new(AudioBuffer::new(d.sample_rate, d.channels.iter().map(|c| c[ra..rb].to_vec()).collect()))
                }),
            };
            match &job.stems {
                Some(st) if st.iter().all(|b| b.frames() == frames) => {
                    let parts: Vec<AudioBuffer> = st.iter().map(|b| AudioBuffer::new(b.sample_rate, b.channels.iter().map(|c| c[ra..rb].to_vec()).collect())).collect();
                    restore_engine::apply_stems(&mut seg, &parts, &job.stem_ctl, &params, &job.adv, &seg_ctx, &|| false);
                }
                _ => {
                    run_stages(&mut seg, &params, &job.adv, &seg_ctx);
                }
            }
            restore_dsp::fx::apply_fx(&mut seg.channels, seg.sample_rate, &params.fx);
            if let (Some(t), Some(src)) = (params.output.maximizer_lufs, job.src_lufs) {
                seg.apply_gain(restore_core::audio::db_to_amp((t - src).clamp(0.0, 18.0) as f64) as f32);
            }
            limiter::limit(&mut seg.channels, seg.sample_rate, params.output.ceiling_dbtp);

            // A new file may have been loaded while this chunk rendered.
            if !sh.current().is_some_and(|c| Arc::ptr_eq(&c, &ld)) {
                break 'chunks;
            }
            let (left_ready, right_ready) = {
                let m = sh.meta.lock().unwrap();
                (ci > 0 && m.fresh[ci - 1], ci + 1 < n_chunks && m.fresh[ci + 1])
            };
            let w0 = if left_ready { a - xf } else { a };
            let w1 = if right_ready { b + xf } else { b };
            for c in 0..seg.num_channels() {
                for i in w0..w1.min(frames) {
                    let new = seg.channels[c][i - ra];
                    let mut wgt = 1.0f32;
                    if left_ready && i < a + xf {
                        wgt = wgt.min((i + xf - a) as f32 / (2 * xf) as f32);
                    }
                    if right_ready && i + xf >= b {
                        wgt = wgt.min(((b + xf) - i) as f32 / (2 * xf) as f32);
                    }
                    let v = if wgt >= 1.0 { new } else { ld.wet_get(c, i) * (1.0 - wgt) + new * wgt };
                    ld.wet_set(c, i, v);
                }
            }
            ld.has[ci].store(true, Relaxed);
            sh.meta.lock().unwrap().fresh[ci] = true;
            recompute_peaks(&sh, &ld, w0, w1.min(frames));
            let (mut ed, mut ew) = (0.0f64, 0.0f64);
            for c in 0..dry.num_channels() {
                for i in a..b {
                    ed += (dry.channels[c][i] as f64).powi(2);
                    ew += (ld.wet_get(c, i) as f64).powi(2);
                }
            }
            energy[ci] = (ed, ew);
            done[ci] = true;
            let (td, tw) = energy.iter().zip(&done).filter(|(_, d)| **d).fold((0.0, 0.0), |s, (e, _)| (s.0 + e.0, s.1 + e.1));
            if tw > 1e-12 && td > 1e-12 {
                let g = if job.params.output.maximizer_lufs.is_some() { 1.0 } else { ((td / tw).sqrt() as f32).clamp(0.5, 2.0) };
                sh.match_gain.store(g.to_bits(), Relaxed);
            }
            sh.chunks_fresh.fetch_add(1, Relaxed);
            sh.peaks_rev.fetch_add(1, Relaxed);
            sh.revision.store(job.rev, Relaxed);
        }
    }
}
