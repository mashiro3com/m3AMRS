//! Effects tab (EQ with curve, compressor, saturator, enhancer, stereo/space, maximizer),
//! the reusable dropdown, and the settings panel built from dropdowns.

use super::*;
use gpui::{canvas, point, size, Bounds, PathBuilder, Stateful};
use restore_core::{BandKind, FxSettings, SatKind, EQ_BANDS};
use restore_dsp::fx::eq_response_db;
use std::rc::Rc;

pub(crate) struct FxParam {
    pub name: &'static str,
    pub unit: &'static str,
    pub min: f32,
    pub max: f32,
    pub log: bool,
    pub get: fn(&FxSettings) -> f32,
    pub set: fn(&mut FxSettings, f32),
}

macro_rules! fxp {
    ($n:literal, $u:literal, $lo:expr, $hi:expr, $log:expr, $($path:tt)+) => {
        FxParam { name: $n, unit: $u, min: $lo, max: $hi, log: $log, get: |f| f.$($path)+, set: |f, v| f.$($path)+ = v }
    };
}

pub(crate) const COMP: std::ops::Range<usize> = 0..7;
pub(crate) const SAT: std::ops::Range<usize> = 7..10;
pub(crate) const ENH: std::ops::Range<usize> = 10..14;
pub(crate) const SPACE: std::ops::Range<usize> = 14..18;

pub(crate) static FXP: &[FxParam] = &[
    // compressor
    fxp!("スレッショルド", " dB", -60.0, 0.0, false, comp.threshold_db),
    fxp!("レシオ", " : 1", 1.0, 20.0, false, comp.ratio),
    fxp!("アタック", " ms", 0.1, 200.0, true, comp.attack_ms),
    fxp!("リリース", " ms", 5.0, 2000.0, true, comp.release_ms),
    fxp!("ニー", " dB", 0.0, 24.0, false, comp.knee_db),
    fxp!("メイクアップ", " dB", -12.0, 24.0, false, comp.makeup_db),
    fxp!("ミックス（パラレル）", "", 0.0, 1.0, false, comp.mix),
    // saturator
    fxp!("ドライブ", " dB", 0.0, 30.0, false, sat.drive_db),
    fxp!("ミックス", "", 0.0, 1.0, false, sat.mix),
    fxp!("出力", " dB", -24.0, 12.0, false, sat.out_db),
    // enhancer
    fxp!("高域エンハンス量", "", 0.0, 1.0, false, enh.hf_amount),
    fxp!("高域の開始周波数", " Hz", 2000.0, 12000.0, true, enh.hf_freq),
    fxp!("低域エンハンス量", "", 0.0, 1.0, false, enh.bass_amount),
    fxp!("低域の上限周波数", " Hz", 40.0, 200.0, true, enh.bass_freq),
    // stereo / space
    fxp!("ステレオ幅", " x", 0.0, 2.0, false, space.width),
    fxp!("ミッド", " dB", -12.0, 12.0, false, space.mid_db),
    fxp!("サイド", " dB", -12.0, 12.0, false, space.side_db),
    fxp!("バランス（L ⇄ R）", "", -1.0, 1.0, false, space.balance),
];

type Pick = Rc<dyn Fn(&mut Studio, usize, &mut Context<Studio>)>;

impl Studio {
    /// A dropdown: a button with the current value; the options unfold below it (inside the scrolling sidebar).
    pub(crate) fn dropdown(&self, key: &'static str, label: &'static str, current: String, items: Vec<String>, cx: &mut Context<Self>, on_pick: Pick) -> Div {
        let open = self.dd_open == Some(key);
        let mut col = div().flex().flex_col().gap_1().w_full();
        if !label.is_empty() {
            col = col.child(div().text_xs().text_color(rgb(MUTED)).child(label));
        }
        col = col.child(
            div()
                .id(SharedString::from(format!("dd_{key}")))
                .w_full()
                .px_3()
                .py_1p5()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .rounded_md()
                .cursor_pointer()
                .bg(rgb(PANEL2))
                .border_1()
                .border_color(rgb(if open { CYAN } else { PANEL2 }))
                .text_sm()
                .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(current))
                .child(div().text_color(rgb(MUTED)).child(if open { "▲" } else { "▼" }))
                .on_click(cx.listener(move |t, _, _, cx| {
                    t.dd_open = if t.dd_open == Some(key) { None } else { Some(key) };
                    cx.notify();
                })),
        );
        if open {
            let mut list = div().flex().flex_col().gap_0p5().p_1().rounded_md().bg(rgb(BG)).border_1().border_color(rgb(BORDER));
            for (i, text) in items.into_iter().enumerate() {
                let pick = on_pick.clone();
                list = list.child(
                    div()
                        .id(SharedString::from(format!("dd_{key}_{i}")))
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .text_sm()
                        .hover(|s| s.bg(rgb(PANEL2)))
                        .child(text)
                        .on_click(cx.listener(move |t, _, _, cx| {
                            pick(t, i, cx);
                            t.dd_open = None;
                            cx.notify();
                        })),
                );
            }
            col = col.child(list);
        }
        col
    }

    fn fx_header(&self, id: &'static str, title: &'static str, on: bool, cx: &mut Context<Self>, toggle: fn(&mut Studio)) -> Div {
        div()
            .mt_3()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(
                div()
                    .id(id)
                    .w(px(20.0))
                    .h(px(20.0))
                    .flex_none()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(rgb(if on { CYAN } else { PANEL2 }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .children(on.then(|| icon("check", 14.0, ON_ACCENT)))
                    .on_click(cx.listener(move |t, _, _, cx| {
                        t.push_undo();
                        toggle(t);
                        t.apply_changed(cx);
                    })),
            )
            .child(div().text_color(rgb(CYAN)).child(title))
    }

    fn fx_sliders(&self, mut col: Div, range: std::ops::Range<usize>, cx: &mut Context<Self>) -> Div {
        for i in range {
            col = col.child(self.slider(SharedString::from(format!("fx{i}")), SharedString::from(FXP[i].name), Target::Fx(i), FXP[i].unit, 254.0, cx));
        }
        col
    }

    fn eq_curve(&self, w: f32, h: f32) -> impl IntoElement {
        let eq = self.s.params.fx.eq;
        let sel = self.eq_sel;
        let plot = canvas(
            |_, _, _| (),
            move |b: Bounds<gpui::Pixels>, _, window, _| {
                let (ox, oy, bw, bh) = (f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height));
                window.paint_quad(fill(b, rgb(0x120B17)));
                for f in [100.0f32, 1000.0, 10_000.0] {
                    let x = ox + bw * (f / 20.0).ln() / 1000f32.ln();
                    window.paint_quad(fill(Bounds { origin: point(px(x), px(oy)), size: size(px(1.0), px(bh)) }, rgba(0xFFFFFF18)));
                }
                for db in [-12.0f32, 0.0, 12.0] {
                    let y = oy + bh * (0.5 - db / 48.0);
                    window.paint_quad(fill(Bounds { origin: point(px(ox), px(y)), size: size(px(bw), px(1.0)) }, rgba(if db == 0.0 { 0xFFFFFF30 } else { 0xFFFFFF14 })));
                }
                let mut pb = PathBuilder::stroke(px(2.0));
                let steps = (bw / 2.0) as usize;
                for s in 0..=steps {
                    let x = s as f32 / steps as f32;
                    let f = 20.0 * 1000f64.powf(x as f64);
                    let db = eq_response_db(&eq, 48000.0, f).clamp(-24.0, 24.0) as f32;
                    let p = point(px(ox + bw * x), px(oy + bh * (0.5 - db / 48.0)));
                    if s == 0 {
                        pb.move_to(p);
                    } else {
                        pb.line_to(p);
                    }
                }
                if let Ok(path) = pb.build() {
                    window.paint_path(path, rgb(if eq.on { CYAN } else { 0x6b6b8c }));
                }
                // Band handles (the selected one is brighter).
                for (i, band) in eq.bands.iter().enumerate().filter(|(_, b)| b.on) {
                    let x = ox + bw * (band.freq as f64 / 20.0).ln() as f32 / 1000f32.ln();
                    let y = oy + bh * (0.5 - if band.kind.uses_gain() { band.gain_db } else { 0.0 } / 48.0);
                    let r = if i == sel { 5.0 } else { 3.5 };
                    window.paint_quad(fill(Bounds { origin: point(px(x - r), px(y - r)), size: size(px(2.0 * r), px(2.0 * r)) }, rgb(if i == sel { 0xFFFFFF } else { LAV })));
                }
            },
        )
        .w(px(w))
        .h(px(h));
        div().w(px(w)).h(px(h)).flex_none().child(plot)
    }

    pub(crate) fn effects_panel(&self, mut side: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        let fx = self.s.params.fx;
        side = side.child(div().text_xs().text_color(rgb(MUTED)).child("EFFECTS  エフェクト（手動）"));
        side = side.child(div().text_xs().text_color(rgb(MUTED)).child("修復の後に、EQ → コンプ → サチュレーター → エンハンサー → 空間 の順で掛かります"));

        // ---- EQ ----
        side = side.child(self.fx_header("fx_eq", "パラメトリックEQ", fx.eq.on, cx, |t| t.s.params.fx.eq.on = !t.s.params.fx.eq.on));
        side = side.child(div().text_xs().text_color(rgb(MUTED)).child("EQ曲線は右の大きな画面で操作します（ノードをドラッグ）"));
        let mut chips = div().flex().flex_row().gap_1();
        for i in 0..EQ_BANDS {
            let (active, on) = (self.eq_sel == i, fx.eq.bands[i].on);
            chips = chips.child(
                div()
                    .id(SharedString::from(format!("eqb{i}")))
                    .w(px(28.0))
                    .h(px(26.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .cursor_pointer()
                    .text_sm()
                    .border_1()
                    .border_color(rgb(if on { CYAN } else { PANEL2 }))
                    .bg(rgb(if active { LAV } else { PANEL2 }))
                    .text_color(rgb(if active { ON_ACCENT } else { TEXT }))
                    .child(format!("{}", i + 1))
                    .on_click(cx.listener(move |t, _, _, cx| {
                        t.eq_sel = i;
                        cx.notify();
                    })),
            );
        }
        side = side.child(chips);
        let b = fx.eq.bands[self.eq_sel];
        side = side.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .id("eq_band_on")
                        .px_3()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .text_sm()
                        .bg(rgb(if b.on { CYAN } else { PANEL2 }))
                        .text_color(rgb(if b.on { ON_ACCENT } else { TEXT }))
                        .child(if b.on { format!("バンド{} オン", self.eq_sel + 1) } else { format!("バンド{} オフ", self.eq_sel + 1) })
                        .on_click(cx.listener(|t, _, _, cx| {
                            t.push_undo();
                            let i = t.eq_sel;
                            t.s.params.fx.eq.bands[i].on = !t.s.params.fx.eq.bands[i].on;
                            if t.s.params.fx.eq.bands[i].on {
                                t.s.params.fx.eq.on = true;
                            }
                            t.apply_changed(cx);
                        })),
                ),
        );
        let kinds: Vec<String> = BandKind::ALL.iter().map(|k| k.label().to_string()).collect();
        side = side.child(self.dropdown("eq_kind", "種類", b.kind.label().to_string(), kinds, cx, Rc::new(|t, i, cx| {
            t.push_undo();
            let s = t.eq_sel;
            t.s.params.fx.eq.bands[s].kind = BandKind::ALL[i];
            t.apply_changed(cx);
        })));
        side = side.child(self.slider("eqf".into(), "周波数".into(), Target::EqFreq, " Hz", 254.0, cx));
        if b.kind.uses_gain() {
            side = side.child(self.slider("eqg".into(), "ゲイン".into(), Target::EqGain, " dB", 254.0, cx));
        }
        side = side.child(self.slider("eqq".into(), "Q".into(), Target::EqQ, "", 254.0, cx));

        // ---- compressor ----
        side = side.child(self.fx_header("fx_comp", "コンプレッサー", fx.comp.on, cx, |t| t.s.params.fx.comp.on = !t.s.params.fx.comp.on));
        side = side.child(self.fx_sliders(div().flex().flex_col().gap_2(), COMP, cx));

        // ---- saturator ----
        side = side.child(self.fx_header("fx_sat", "サチュレーター", fx.sat.on, cx, |t| t.s.params.fx.sat.on = !t.s.params.fx.sat.on));
        let sats: Vec<String> = SatKind::ALL.iter().map(|k| k.label().to_string()).collect();
        side = side.child(self.dropdown("sat_kind", "歪みの種類", fx.sat.kind.label().to_string(), sats, cx, Rc::new(|t, i, cx| {
            t.push_undo();
            t.s.params.fx.sat.kind = SatKind::ALL[i];
            t.apply_changed(cx);
        })));
        side = side.child(self.fx_sliders(div().flex().flex_col().gap_2(), SAT, cx));

        // ---- enhancer ----
        side = side.child(self.fx_header("fx_enh", "エンハンサー（高域・低域）", fx.enh.on, cx, |t| t.s.params.fx.enh.on = !t.s.params.fx.enh.on));
        side = side.child(self.fx_sliders(div().flex().flex_col().gap_2(), ENH, cx));

        // ---- stereo / space ----
        side = side.child(self.fx_header("fx_space", "空間操作（ステレオ）", fx.space.on, cx, |t| t.s.params.fx.space.on = !t.s.params.fx.space.on));
        side = side.child(self.fx_sliders(div().flex().flex_col().gap_2(), SPACE, cx));

        // ---- maximizer (moved here from the Adjust tab) ----
        side = side.child(self.fx_header("fx_max", "マキシマイザー（音圧）", self.s.max_on, cx, |t| t.s.max_on = !t.s.max_on));
        side = side.child(self.slider("maxl".into(), "目標の音量".into(), Target::MaxLufs, " LUFS", 254.0, cx));
        side.child(div().text_xs().text_color(rgb(MUTED)).child("目標のLUFSまで音圧を上げ、True Peakリミッターでピークを抑えます。オンの間は、書き出しの音量設定より優先されます"))
    }

    // ---------- settings (dropdowns) ----------
    pub(crate) fn settings_panel(&self, mut side: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        side = side.child(div().text_xs().text_color(rgb(MUTED)).child("SETTINGS  設定"));

        // output device
        let mut dev_items = vec!["システムの既定".to_string()];
        dev_items.extend(self.devices.iter().map(|d| d.name.clone()));
        let current = match &self.device_id {
            None => "システムの既定".to_string(),
            Some(id) => self.devices.iter().find(|d| &d.id == id).map(|d| d.name.clone()).unwrap_or_else(|| "（見つかりません）".into()),
        };
        side = side.child(self.dropdown("dev", "出力デバイス", current, dev_items, cx, Rc::new(|t, i, cx| {
            let id = if i == 0 { None } else { t.devices.get(i - 1).map(|d| d.id.clone()) };
            t.select_device(id, cx);
        })));

        // export format
        let fmts: Vec<String> = OutFormat::ALL.iter().map(|f| if *f == OutFormat::Flac(24) { format!("{}（容量が大きくなります）", f.label()) } else { f.label().to_string() }).collect();
        side = side.child(self.dropdown("fmt", "書き出し形式", self.app_format.label().to_string(), fmts, cx, Rc::new(|t, i, cx| {
            t.app_format = OutFormat::ALL[i];
            t.dirty = true;
            cx.notify();
        })));

        // export loudness
        let modes = vec!["原音のLUFSに合わせる".to_string(), "目標LUFSを指定".to_string(), "合わせない".to_string()];
        side = side.child(self.dropdown("lmode", "書き出しの音量", modes[self.loudness_mode as usize].clone(), modes, cx, Rc::new(|t, i, cx| t.set_loudness_mode(i as u8, cx))));
        if self.loudness_mode == 1 {
            side = side.child(self.slider("tlufs".into(), "目標".into(), Target::TargetLufs, " LUFS", 254.0, cx));
        }
        side = side.child(div().text_xs().text_color(rgb(MUTED)).child("マキシマイザー（エフェクトタブ）がオンのときは、その目標が優先されます"));
        side = self.ai_section(side, cx);
        let path = AppSettings::path().map(|p| p.display().to_string()).unwrap_or_default();
        side.child(div().mt_2().text_xs().text_color(rgb(MUTED)).child(format!("設定ファイル: {path}")))
    }
}
