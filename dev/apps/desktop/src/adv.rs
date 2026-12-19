//! Per-module advanced settings (spec 2 / 15): table-driven so the UI and persistence stay in sync.

use restore_dsp::Advanced;

pub struct AdvParam {
    pub module: &'static str,
    pub name: &'static str,
    pub unit: &'static str,
    pub min: f32,
    pub max: f32,
    pub get: fn(&Advanced) -> f32,
    pub set: fn(&mut Advanced, f32),
}

macro_rules! p {
    ($m:literal, $n:literal, $u:literal, $lo:expr, $hi:expr, $field:ident . $sub:ident) => {
        AdvParam {
            module: $m,
            name: $n,
            unit: $u,
            min: $lo,
            max: $hi,
            get: |a| a.$field.$sub,
            set: |a, v| a.$field.$sub = v,
        }
    };
}

pub static ADV: &[AdvParam] = &[
    p!("Clarity", "しきい値", " dB", 3.0, 12.0, clarity.threshold_db),
    p!("Clarity", "強さ", "", 0.1, 1.0, clarity.strength),
    p!("Clarity", "最大減衰", " dB", 0.0, 6.0, clarity.max_reduction_db),
    p!("Clarity", "アタック", " ms", 10.0, 80.0, clarity.attack_ms),
    p!("Clarity", "リリース", " ms", 60.0, 300.0, clarity.release_ms),
    p!("Clarity", "濁りの中心", " Hz", 180.0, 600.0, clarity.mud_fc),
    p!("Clarity", "濁りの Q", "", 0.5, 2.0, clarity.mud_q),
    p!("Density", "ドライブ", "", 1.0, 5.0, density.drive),
    p!("Density", "ミックス", "", 0.0, 0.25, density.mix),
    p!("Density", "補完の上限", " dB", -24.0, -12.0, density.cap_db),
    p!("Air", "シェルフ量", " dB", 0.0, 4.0, air.shelf_db),
    p!("Air", "シェルフ周波数", " Hz", 9000.0, 15000.0, air.shelf_fc),
    p!("Air", "ドライブ", "", 1.0, 6.0, air.drive),
    p!("Air", "ミックス", "", 0.0, 0.35, air.mix),
    p!("Air", "補完の上限", " dB", -32.0, -15.0, air.cap_db),
    AdvParam {
        module: "Air",
        name: "高域保護 (0=OFF 1=ON)",
        unit: "",
        min: 0.0,
        max: 1.0,
        get: |a| if a.air.protection { 1.0 } else { 0.0 },
        set: |a, v| a.air.protection = v >= 0.5,
    },
    p!("Depth", "低域の幅", "", 0.7, 1.0, depth.low_width),
    p!("Depth", "高域の幅", "", 0.9, 1.25, depth.high_width),
    p!("Depth", "反射の量", "", 0.0, 0.05, depth.wet),
    p!("Depth", "残響の長さ", " ms", 50.0, 150.0, depth.tail_ms),
    p!("Punch", "しきい値", " dB", 0.0, 6.0, punch.threshold_db),
    p!("Punch", "最大ブースト", " dB", 0.0, 8.0, punch.max_boost_db),
    p!("Punch", "リリース", " ms", 25.0, 150.0, punch.release_ms),
    p!("Texture", "ドライブ", "", 1.0, 5.0, texture.drive),
    p!("Texture", "ミックス", "", 0.0, 0.2, texture.mix),
    p!("Texture", "補完の上限", " dB", -30.0, -6.0, texture.cap_db),
    p!("Texture", "偶数倍音 β", "", 0.0, 0.1, texture.beta),
];

pub fn default_of(i: usize) -> f32 {
    (ADV[i].get)(&Advanced::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_default_is_inside_its_range_and_setters_roundtrip() {
        for (i, p) in ADV.iter().enumerate() {
            let d = default_of(i);
            assert!(d >= p.min - 1e-4 && d <= p.max + 1e-4, "{} {}: default {d} outside {}..{}", p.module, p.name, p.min, p.max);
            let mut a = Advanced::default();
            let mid = 0.5 * (p.min + p.max);
            (p.set)(&mut a, mid);
            let got = (p.get)(&a);
            assert!((got - mid).abs() < 1e-3 || p.name.contains("高域保護"), "{} {}", p.module, p.name);
        }
    }
}
