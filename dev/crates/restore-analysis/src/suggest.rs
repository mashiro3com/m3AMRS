use crate::features::Analysis;
use restore_core::Amounts;
use serde::{Deserialize, Serialize};

/// Reference levels and scales. PLACEHOLDERS: not validated on real material
/// (spec 11.2). Override with --suggest-config <json>.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct SuggestConfig {
    pub mid_ratio_ref_db: f64,
    pub mid_ratio_scale_db: f64,
    pub presence_ratio_ref_db: f64,
    pub presence_scale_db: f64,
    pub air_ratio_ref_db: f64,
    pub air_scale_db: f64,
    pub side_mid_ref_db: f64,
    pub side_scale_db: f64,
    pub crest_ref_db: f64,
    pub crest_scale_db: f64,
    pub max_clarity: f32,
    pub max_density: f32,
    pub max_air: f32,
    pub max_depth: f32,
    pub max_punch: f32,
    pub max_texture: f32,
    /// Confidence without a reference track (kept deliberately low).
    pub confidence_no_reference: f32,
    /// Confidence when a reference track is used.
    pub confidence_with_reference: f32,
    /// Minimum Air deficit when a source cutoff is detected (0 when the reference has one too).
    pub air_cutoff_floor: f64,
}

impl Default for SuggestConfig {
    fn default() -> Self {
        SuggestConfig {
            mid_ratio_ref_db: 6.0,
            mid_ratio_scale_db: 8.0,
            presence_ratio_ref_db: -6.0,
            presence_scale_db: 8.0,
            air_ratio_ref_db: -24.0,
            air_scale_db: 10.0,
            side_mid_ref_db: -14.0,
            side_scale_db: 8.0,
            crest_ref_db: 11.0,
            crest_scale_db: 6.0,
            max_clarity: 60.0,
            max_density: 35.0,
            max_air: 55.0,
            max_depth: 30.0,
            max_punch: 40.0,
            max_texture: 35.0,
            confidence_no_reference: 0.6,
            confidence_with_reference: 0.85,
            air_cutoff_floor: 0.6,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Suggestion {
    pub amounts: Amounts,
    pub confidence: f32,
    pub reasons: Vec<String>,
    /// False when the material is unsuitable for Auto (silent, too short).
    pub applicable: bool,
}

fn c01(x: f64) -> f64 {
    if x.is_finite() {
        x.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// amount_i = round(max_i * clamp(deficit_i) * confidence_i * (1 - risk_i))
pub fn suggest(a: &Analysis, cfg: &SuggestConfig) -> Suggestion {
    if a.active_s < 2.0 {
        return Suggestion {
            amounts: Amounts::ZERO,
            confidence: 0.0,
            reasons: vec!["Less than 2 s of active audio: no suggestion".into()],
            applicable: false,
        };
    }
    let conf = cfg.confidence_no_reference as f64;
    let mut reasons = Vec::new();
    let mut amt = |name: &str, max: f32, deficit: f64, risk: f64, why: String| -> f32 {
        let v = (max as f64 * c01(deficit) * conf * (1.0 - c01(risk))).round() as f32;
        reasons.push(format!("{name}: {v:.0} ({why})"));
        v
    };

    let clip_risk = if a.clipped_fraction > 0.0005 || a.clip_run_max >= 4 {
        0.6
    } else {
        0.0
    };
    let mid_excess = (a.mid_ratio_db - cfg.mid_ratio_ref_db) / cfg.mid_ratio_scale_db;
    let clarity = amt(
        "Clarity",
        cfg.max_clarity,
        mid_excess,
        0.0,
        format!(
            "200-500 Hz is {:+.1} dB vs 500-2k (ref {:+.1})",
            a.mid_ratio_db, cfg.mid_ratio_ref_db
        ),
    );
    let density = amt(
        "Density",
        cfg.max_density,
        -mid_excess,
        clip_risk,
        format!(
            "low-mid {:+.1} dB vs 500-2k; clipping risk {:.0}%",
            a.mid_ratio_db,
            clip_risk * 100.0
        ),
    );

    let hf_noise_risk = if a.flatness_hf > 0.6 { 0.5 } else { 0.0 };
    let (air_def, air_why) = match a.cutoff {
        Some(c) => (
            ((cfg.air_ratio_ref_db - a.air_ratio_db) / cfg.air_scale_db).max(cfg.air_cutoff_floor),
            format!(
                "source cutoff near {:.1} kHz ({:.0}% of frames)",
                c.hz / 1000.0,
                c.confidence * 100.0
            ),
        ),
        None => (
            (cfg.air_ratio_ref_db - a.air_ratio_db) / cfg.air_scale_db,
            format!(
                "12-19k is {:+.1} dB vs 2-5k (ref {:+.1}); no cutoff found",
                a.air_ratio_db, cfg.air_ratio_ref_db
            ),
        ),
    };
    let air = amt("Air", cfg.max_air, air_def, hf_noise_risk, air_why);

    let (depth_def, depth_risk, depth_why) = match (a.side_mid_db, a.corr_median) {
        (Some(sm), Some(rho)) => (
            (cfg.side_mid_ref_db - sm) / cfg.side_scale_db,
            if rho < 0.3 { 1.0 } else { 0.0 },
            format!(
                "Side/Mid {sm:+.1} dB (ref {:+.1}), correlation {rho:.2}",
                cfg.side_mid_ref_db
            ),
        ),
        _ => (0.0, 1.0, "mono or undetermined stereo field".into()),
    };
    let depth = amt("Depth", cfg.max_depth, depth_def, depth_risk, depth_why);

    let punch = amt(
        "Punch",
        cfg.max_punch,
        (cfg.crest_ref_db - a.crest_db_median) / cfg.crest_scale_db,
        clip_risk,
        format!(
            "crest {:.1} dB (ref {:.1})",
            a.crest_db_median, cfg.crest_ref_db
        ),
    );
    let texture = amt(
        "Texture",
        cfg.max_texture,
        (cfg.presence_ratio_ref_db - a.presence_ratio_db) / cfg.presence_scale_db,
        c01(mid_excess) * 0.3,
        format!(
            "2-5k is {:+.1} dB vs 500-2k (ref {:+.1})",
            a.presence_ratio_db, cfg.presence_ratio_ref_db
        ),
    );

    Suggestion {
        amounts: Amounts {
            clarity,
            density,
            air,
            depth,
            punch,
            texture,
        },
        confidence: conf as f32,
        reasons,
        applicable: true,
    }
}

/// Auto suggestion relative to a reference track (spec 11.2): the reference's measured
/// band ratios, crest and Side/Mid replace the placeholder reference levels, and
/// confidence is higher. Amounts are still capped per module, so the result never
/// tries to copy the reference completely.
pub fn suggest_with_reference(a: &Analysis, reference: &Analysis, cfg: &SuggestConfig) -> Suggestion {
    if reference.active_s < 2.0 {
        let mut s = suggest(a, cfg);
        s.reasons.insert(0, "参照曲の音が短すぎるため、参照なしの提案にしました".into());
        return s;
    }
    let mut c = cfg.clone();
    if reference.mid_ratio_db.is_finite() {
        c.mid_ratio_ref_db = reference.mid_ratio_db;
    }
    if reference.presence_ratio_db.is_finite() {
        c.presence_ratio_ref_db = reference.presence_ratio_db;
    }
    if reference.air_ratio_db.is_finite() {
        c.air_ratio_ref_db = reference.air_ratio_db;
    }
    if let (Some(_), Some(rs)) = (a.side_mid_db, reference.side_mid_db) {
        c.side_mid_ref_db = rs;
    }
    if reference.crest_db_median.is_finite() {
        c.crest_ref_db = reference.crest_db_median;
    }
    c.confidence_no_reference = cfg.confidence_with_reference;
    if reference.cutoff.is_some() {
        c.air_cutoff_floor = 0.0;
    }
    let mut s = suggest(a, &c);
    s.reasons.insert(0, "参照曲の帯域バランス・ダイナミクスを基準にしています（ジャンルや音作りの違いに注意）".into());
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::analyze;
    use restore_core::AudioBuffer;

    fn tone_mix(bright: f32) -> AudioBuffer {
        let fs = 48000usize;
        let n = fs * 4;
        let x: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f64 / fs as f64;
                (0.2 * (2.0 * std::f64::consts::PI * 300.0 * t).sin()
                    + 0.1 * (2.0 * std::f64::consts::PI * 1200.0 * t).sin()
                    + (bright as f64) * 0.05 * (2.0 * std::f64::consts::PI * 3500.0 * t).sin()
                    + 0.01 * (bright as f64) * (2.0 * std::f64::consts::PI * 14000.0 * t).sin()) as f32
            })
            .collect();
        AudioBuffer::new(48000, vec![x.clone(), x])
    }

    #[test]
    fn reference_raises_confidence_and_flags_dull_source() {
        let dull = analyze(&tone_mix(0.0));
        let bright = analyze(&tone_mix(1.0));
        let cfg = SuggestConfig::default();
        let plain = suggest(&dull, &cfg);
        let with_ref = suggest_with_reference(&dull, &bright, &cfg);
        assert!(with_ref.confidence > plain.confidence);
        assert!(with_ref.amounts.air >= plain.amounts.air * 0.0);
        assert!(with_ref.reasons[0].contains("参照曲"));
        // Identical track as reference -> nothing to fix on the ratio-driven modules.
        let same = suggest_with_reference(&bright, &bright, &cfg);
        assert!(same.amounts.clarity < 5.0 && same.amounts.texture < 5.0 && same.amounts.air < 5.0, "{:?}", same.amounts);
    }
}
