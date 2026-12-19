//! Small shared helpers.

use restore_core::audio::db_to_amp;

/// One-pole smoothing coefficient: alpha = exp(-1/(tau*fs)).
pub fn alpha(tau_s: f64, rate: f64) -> f64 {
    (-1.0 / (tau_s.max(1e-6) * rate)).exp()
}

pub fn rms(x: &[f32]) -> f64 {
    if x.is_empty() {
        return 0.0;
    }
    (x.iter().map(|&v| (v as f64) * (v as f64)).sum::<f64>() / x.len() as f64).sqrt()
}

pub fn db(a: f64) -> f64 {
    20.0 * a.max(1e-9).log10()
}

/// Run `f(channel_index, samples)` for each channel on its own thread.
pub fn map_channels<F>(chs: &[Vec<f32>], f: F) -> Vec<Vec<f32>>
where
    F: Fn(usize, &[f32]) -> Vec<f32> + Sync,
{
    if chs.len() == 1 {
        return vec![f(0, &chs[0])];
    }
    std::thread::scope(|sc| {
        let f = &f;
        let hs: Vec<_> = chs
            .iter()
            .enumerate()
            .map(|(i, c)| sc.spawn(move || f(i, c)))
            .collect();
        hs.into_iter()
            .map(|h| h.join().expect("dsp thread panicked"))
            .collect()
    })
}

/// Scale `delta` so that its short-term RMS tracks `reference` RMS + `cap_db`.
///
/// This is the shared "supplement level cap" used by Density, Texture and Air.
/// The supplement follows the reference energy (50 ms), so silence stays silent.
/// Upward makeup is bounded by `max_makeup_db`. Gain falls fast (1 ms) and rises
/// slowly (30 ms) to avoid pumping.
pub fn shape_delta(
    delta: &[f32],
    reference: &[f32],
    rate: f64,
    cap_db: f64,
    max_makeup_db: f64,
) -> Vec<f32> {
    let a = alpha(0.05, rate);
    let ga_up = alpha(0.03, rate);
    let ga_dn = alpha(0.001, rate);
    let cap = db_to_amp(cap_db);
    let mk = db_to_amp(max_makeup_db);
    let (mut er, mut ed, mut g) = (0.0f64, 0.0f64, 0.0f64);
    let mut out = Vec::with_capacity(delta.len());
    for (&d, &r) in delta.iter().zip(reference) {
        er = a * er + (1.0 - a) * (r as f64) * (r as f64);
        ed = a * ed + (1.0 - a) * (d as f64) * (d as f64);
        let rr = er.sqrt();
        let target = if rr < 1e-4 {
            0.0
        } else {
            (cap * rr / (ed.sqrt() + 1e-9)).min(mk)
        };
        let ga = if target < g { ga_dn } else { ga_up };
        g = ga * g + (1.0 - ga) * target;
        out.push((d as f64 * g) as f32);
    }
    out
}

/// Windowed (400 ms) mean inter-channel correlation over non-silent windows.
pub fn window_correlation(l: &[f32], r: &[f32], rate: u32) -> Option<f64> {
    let w = (rate as usize * 4 / 10).max(1);
    let mut sum = 0.0;
    let mut cnt = 0usize;
    for (cl, cr) in l.chunks(w).zip(r.chunks(w)) {
        let (mut ll, mut rr, mut lr) = (0.0f64, 0.0f64, 0.0f64);
        for (&a, &b) in cl.iter().zip(cr) {
            let (a, b) = (a as f64, b as f64);
            ll += a * a;
            rr += b * b;
            lr += a * b;
        }
        let n = cl.len() as f64;
        if (ll / n).sqrt() < 1e-3 || (rr / n).sqrt() < 1e-3 {
            continue;
        }
        sum += lr / (ll * rr + 1e-12).sqrt();
        cnt += 1;
    }
    if cnt == 0 {
        None
    } else {
        Some(sum / cnt as f64)
    }
}
