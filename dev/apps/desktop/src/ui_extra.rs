//! Settings tab, reference-track comparison and preset import/export.

use super::*;
use gpui::Stateful;
use restore_core::PresetFile;

impl Studio {
    pub(crate) fn choice(
        &self,
        id: SharedString,
        label: String,
        active: bool,
        cx: &mut Context<Self>,
        f: impl Fn(&mut Self, &ClickEvent, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .w_full()
            .px_3()
            .py_1p5()
            .rounded_md()
            .cursor_pointer()
            .text_sm()
            .bg(rgb(if active { LAV } else { PANEL2 }))
            .text_color(rgb(if active { ON_ACCENT } else { TEXT }))
            .hover(|s| s.opacity(0.85))
            .child(label)
            .on_click(cx.listener(f))
    }

    pub(crate) fn section(&self, label: &'static str) -> Div {
        div().mt_2().text_xs().text_color(rgb(MUTED)).child(label)
    }

    pub(crate) fn set_loudness_mode(&mut self, mode: u8, cx: &mut Context<Self>) {
        self.loudness_mode = mode;
        let o = &mut self.s.params.output;
        match mode {
            0 => {
                o.loudness_match = true;
                o.target_lufs = None;
            }
            1 => {
                o.loudness_match = true;
                o.target_lufs = Some(self.target_lufs);
            }
            _ => {
                o.loudness_match = false;
                o.target_lufs = None;
            }
        }
        self.dirty = true;
        cx.notify();
    }

    /// The device vanished or changed: reopen the chosen device, or the system default.
    pub(crate) fn recover_audio(&mut self, cx: &mut Context<Self>) {
        let id = self.device_id.clone();
        let was_playing = self.sh.playing.load(Relaxed);
        self.sh.playing.store(false, Relaxed);
        let mut opened = audio::start(self.sh.clone(), id.as_deref());
        if opened.is_err() && id.is_some() {
            opened = audio::start(self.sh.clone(), None);
            if opened.is_ok() {
                self.device_id = None;
            }
        }
        match opened {
            Ok(o) => {
                self.status = format!("オーディオ出力を復旧しました: {}（{} Hz）", o.device_name, o.rate);
                self.out = Ok(o);
                self.sh.playing.store(was_playing, Relaxed);
            }
            Err(e) => self.status = format!("オーディオ出力を復旧できません: {e}"),
        }
        cx.notify();
    }

    pub(crate) fn select_device(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        let new = audio::start(self.sh.clone(), id.as_deref());
        match new {
            Ok(o) => {
                self.status = format!("出力デバイス: {}（{} Hz）", o.device_name, o.rate);
                self.device_id = id;
                self.out = Ok(o); // the previous stream is dropped here
                self.dirty = true;
            }
            Err(e) => self.status = format!("デバイスを開けません: {e}"),
        }
        cx.notify();
    }

    pub(crate) fn save_settings(&mut self) {
        AppSettings {
            params: self.s.params,
            intensity: self.s.intensity,
            bass: self.s.bass,
            max_on: self.s.max_on,
            max_lufs: self.s.max_lufs,
            device_id: self.device_id.clone(),
            format: self.app_format.id().to_string(),
            volume: self.sh.f(&self.sh.volume),
            loudness_mode: self.loudness_mode,
            target_lufs: self.target_lufs,
            adv: self.s.adv,
            ai_manifest: self.ai.manifest.as_ref().map(|p| p.display().to_string()),
            ai_provider: self.ai.provider.clone(),
            stem_manifest: self.stems.manifest.as_ref().map(|p| p.display().to_string()),
        }
        .save();
        self.dirty = false;
        self.last_save = Instant::now();
    }

    pub(crate) fn advanced_panel(&self, mut side: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        side = side.child(div().text_xs().text_color(rgb(MUTED)).child("ADVANCED  詳細設定（各モジュール）"));
        let mut last = "";
        for (i, p) in adv::ADV.iter().enumerate() {
            if p.module != last {
                last = p.module;
                side = side.child(div().mt_2().text_sm().text_color(rgb(CYAN)).child(p.module));
            }
            side = side.child(self.slider(SharedString::from(format!("adv{i}")), SharedString::from(p.name), Target::Adv(i), p.unit, 254.0, cx));
        }
        side.child(self.button("adv_reset", icon_label("undo-2", "詳細設定を初期値に戻す", TEXT), false, cx, |t, _, _, cx| {
            t.push_undo();
            t.s.adv = Advanced::default();
            t.apply_changed(cx);
        }))
        .child(div().text_xs().text_color(rgb(MUTED)).child("ダブルクリックで各項目を初期値に戻せます"))
    }

    // ---------- reference track ----------
    pub(crate) fn reference_ui(&self, cx: &mut Context<Self>) -> Div {
        let mut d = div().flex().flex_col().gap_1p5().mt_1();
        match &self.ref_name {
            Some(n) => {
                d = d
                    .child(div().text_xs().text_color(rgb(CYAN)).child(format!("参照曲: {n}")))
                    .child(self.button("ref_clear", icon_label("x", "参照を解除", TEXT), false, cx, |t, _, _, cx| t.clear_reference(cx)));
            }
            None => {
                d = d
                    .child(self.button("ref_pick", icon_label("git-compare", "参照曲を選ぶ…", TEXT), false, cx, |t, _, _, cx| t.pick_reference(cx)))
                    .child(div().text_xs().text_color(rgb(MUTED)).child("好きな完成曲を選ぶと、その帯域バランスに近づける提案になります"));
            }
        }
        if self.ref_rx.is_some() {
            d = d.child(div().text_xs().text_color(rgb(WARN)).child("参照曲を解析中…"));
        }
        d
    }

    fn pick_reference(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(p) = paths.into_iter().next() {
                    let _ = this.update(cx, |t, cx| t.load_reference(p, cx));
                }
            }
        })
        .detach();
    }

    fn load_reference(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let (tx, rx) = channel();
        self.ref_rx = Some(rx);
        std::thread::spawn(move || {
            let res = decode_file_ex(&path, &DecodeLimits::default())
                .map_err(|e| e.to_string())
                .map(|d| (path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), analyze(&d.buf)));
            let _ = tx.send(res);
        });
        cx.notify();
    }

    pub(crate) fn poll_reference(&mut self) {
        let got = self.ref_rx.as_ref().and_then(|rx| rx.try_recv().ok());
        if let Some(res) = got {
            self.ref_rx = None;
            match res {
                Ok((name, a)) => {
                    self.status = format!("参照曲を設定しました: {name}");
                    self.ref_name = Some(name);
                    self.ref_analysis = Some(a);
                    self.refresh_suggestion();
                }
                Err(e) => self.status = format!("参照曲を読み込めません: {e}"),
            }
        }
    }

    fn clear_reference(&mut self, cx: &mut Context<Self>) {
        self.ref_name = None;
        self.ref_analysis = None;
        self.refresh_suggestion();
        cx.notify();
    }

    pub(crate) fn refresh_suggestion(&mut self) {
        let Some(f) = &mut self.file else { return };
        f.suggestion = match &self.ref_analysis {
            Some(r) => suggest_with_reference(&f.analysis, r, &SuggestConfig::default()),
            None => f.suggestion_plain.clone(),
        };
    }

    // ---------- preset files ----------
    pub(crate) fn preset_io_ui(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_row()
            .gap_2()
            .child(self.button("pre_save", icon_label("save", "保存…", TEXT), false, cx, |t, _, _, cx| t.save_preset_dialog(cx)))
            .child(self.button("pre_load", icon_label("folder-open", "読み込み…", TEXT), false, cx, |t, _, _, cx| t.load_preset_dialog(cx)))
    }

    fn user_dir() -> PathBuf {
        std::env::var_os("USERPROFILE").map(|u| PathBuf::from(u).join("Documents")).filter(|p| p.exists()).unwrap_or_default()
    }

    fn save_preset_dialog(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_new_path(&Self::user_dir(), Some("my-preset.json"));
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(p))) = rx.await {
                let _ = this.update(cx, |t, cx| {
                    let name = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "preset".into());
                    let json = PresetFile::from_params(&name, &t.s.params).to_json();
                    t.status = match std::fs::write(&p, json) {
                        Ok(_) => format!("プリセットを保存しました: {}", p.display()),
                        Err(e) => format!("保存できません: {e}"),
                    };
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn load_preset_dialog(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(p) = paths.into_iter().next() {
                    let _ = this.update(cx, |t, cx| {
                        match std::fs::read_to_string(&p).map_err(|e| e.to_string()).and_then(|s| PresetFile::from_json(&s).map_err(|e| e.to_string())) {
                            Ok(params) => {
                                t.push_undo();
                                t.s.params = params;
                                t.status = format!("プリセットを読み込みました: {}", p.display());
                                t.apply_changed(cx);
                            }
                            Err(e) => t.status = format!("プリセットを読み込めません: {e}"),
                        }
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }
}

// ---------------------------------------------------------------------------------------------
// Spectrum analyzer, before/after metrics and loop range

use gpui::{canvas, point, size, Bounds, PathBuilder};
use realfft::RealFftPlanner;
use restore_analysis::{measure_loudness, Loudness};

pub(crate) const SPEC_BANDS: usize = 96;

pub(crate) struct WetMetrics {
    pub dry: Loudness,
    pub sg_wet: Option<Arc<Sg>>,
    pub wet: Loudness,
    pub corr_dry: Option<f64>,
    pub corr_wet: Option<f64>,
}

/// Peak-free band levels (dBFS, mean power per band) of the 4096 samples starting at `pos`.
fn band_levels(chs: &[Vec<f32>], pos: usize, rate: f32) -> Vec<f32> {
    const N: usize = 4096;
    let n_ch = chs.len().max(1) as f32;
    let mut x = vec![0.0f32; N];
    let mut wsum = 0.0f32;
    for i in 0..N {
        let w = 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / N as f32).cos();
        wsum += w;
        let s: f32 = chs.iter().map(|c| c.get(pos + i).copied().unwrap_or(0.0)).sum::<f32>() / n_ch;
        x[i] = s * w;
    }
    let mut planner = RealFftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(N);
    let mut spec = fft.make_output_vec();
    if fft.process(&mut x, &mut spec).is_err() {
        return vec![-120.0; SPEC_BANDS];
    }
    let bin_hz = rate / N as f32;
    let (f_lo, f_hi) = (20.0f32, 20_000.0f32.min(rate * 0.49));
    (0..SPEC_BANDS)
        .map(|b| {
            let a = f_lo * (f_hi / f_lo).powf(b as f32 / SPEC_BANDS as f32);
            let z = f_lo * (f_hi / f_lo).powf((b + 1) as f32 / SPEC_BANDS as f32);
            let b0 = ((a / bin_hz).floor() as usize).max(1);
            let b1 = ((z / bin_hz).ceil() as usize).max(b0 + 1).min(spec.len() - 1);
            let p: f32 = spec[b0..=b1].iter().map(|c| (2.0 * c.norm() / wsum).powi(2)).sum::<f32>() / (b1 - b0 + 1) as f32;
            10.0 * (p + 1e-12).log10()
        })
        .collect()
}

impl Studio {
    pub(crate) fn update_spectrum(&mut self) {
        if self.file.is_none() || self.last_spec.elapsed() < Duration::from_millis(60) {
            return;
        }
        let pos_now = self.sh.pos.load(Relaxed);
        let sig = (pos_now / 512, self.sh.peaks_rev.load(Relaxed));
        if sig == self.spec_sig && !self.sh.playing.load(Relaxed) {
            return;
        }
        let Some(st) = self.sh.current() else { return };
        let frames = st.dry.frames();
        if frames < 4096 {
            return;
        }
        let pos = (pos_now as usize).min(frames - 4096);
        let has_wet = st.has_chunk((pos + 2048) / st.chunk_len);
        let rate = st.dry.sample_rate as f32;
        let dry = band_levels(&st.dry.channels, pos, rate);
        let wet = if has_wet {
            let w: Vec<Vec<f32>> = (0..st.wet.len()).map(|c| st.wet_vec(c, pos, 4096)).collect();
            band_levels(&w, 0, rate)
        } else {
            dry.clone()
        };
        let blend = |old: &mut Vec<f32>, new: Vec<f32>| {
            if old.len() != new.len() {
                *old = new;
            } else {
                for (o, n) in old.iter_mut().zip(new) {
                    // fast attack, slower fall
                    *o = if n > *o { 0.6 * n + 0.4 * *o } else { 0.25 * n + 0.75 * *o };
                }
            }
        };
        blend(&mut self.spec_dry, dry);
        blend(&mut self.spec_wet, wet);
        self.spec_sig = sig;
        self.last_spec = Instant::now();
    }

    /// Measure the rendered preview once it is complete for the current revision.
    pub(crate) fn poll_metrics(&mut self) {
        let got = self.metrics_rx.as_ref().and_then(|rx| rx.try_recv().ok());
        if let Some((rev, m)) = got {
            self.metrics_rx = None;
            if rev == self.rev {
                self.metrics = Some(m);
            }
            self.metrics_rev = rev;
        }
        let (total, fresh) = (self.sh.chunks_total.load(Relaxed), self.sh.chunks_fresh.load(Relaxed));
        if self.file.is_none() || self.metrics_rx.is_some() || total == 0 || fresh != total {
            return;
        }
        if self.metrics_rev == self.rev || self.sh.revision.load(Relaxed) != self.rev {
            return;
        }
        let Some(st) = self.sh.current() else { return };
        let (dry, wet) = (st.dry.clone(), st.wet_buffer());
        let rev = self.rev;
        let (tx, rx) = channel();
        self.metrics_rx = Some(rx);
        std::thread::spawn(move || {
            let corr = |b: &AudioBuffer| {
                if b.num_channels() == 2 {
                    restore_dsp::util::window_correlation(&b.channels[0], &b.channels[1], b.sample_rate)
                } else {
                    None
                }
            };
            let m = WetMetrics { dry: measure_loudness(&dry), sg_wet: Some(Arc::new(spectrogram(&wet.channels, wet.sample_rate))), wet: measure_loudness(&wet), corr_dry: corr(&dry), corr_wet: corr(&wet) };
            let _ = tx.send((rev, m));
        });
    }

    pub(crate) fn metrics_text(&self) -> String {
        let Some(m) = &self.metrics else { return "修復後の測定: 計算中…".into() };
        let l = |v: Option<f64>| v.map_or("n/a".to_string(), |x| format!("{x:.1}"));
        let c = |v: Option<f64>| v.map_or("-".to_string(), |x| format!("{x:.2}"));
        format!(
            "原音 LUFS {} / TP {:.1} / LRA {} / 相関 {}   →   修復後 LUFS {} / TP {:.1} / LRA {} / 相関 {}",
            l(m.dry.integrated_lufs),
            m.dry.true_peak_dbtp,
            l(m.dry.lra),
            c(m.corr_dry),
            l(m.wet.integrated_lufs),
            m.wet.true_peak_dbtp,
            l(m.wet.lra),
            c(m.corr_wet),
        )
    }

    pub(crate) fn spectrum_view(&self, w: f32, h: f32) -> Div {
        let (dry, wet) = (self.spec_dry.clone(), self.spec_wet.clone());
        let plot = canvas(
            |_, _, _| (),
            move |b: Bounds<gpui::Pixels>, _, window, _| {
                let (ox, oy, bw, bh) = (f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height));
                // grid: 100 Hz, 1 kHz, 10 kHz
                for f in [100.0f32, 1000.0, 10_000.0] {
                    let x = ox + bw * (f / 20.0).ln() / (1000.0f32).ln();
                    window.paint_quad(fill(
                        Bounds { origin: point(px(x), px(oy)), size: size(px(1.0), px(bh)) },
                        rgba(0xFFFFFF14),
                    ));
                }
                for (series, color) in [(&dry, 0x7D6A92u32), (&wet, CYAN)] {
                    if series.len() < 2 {
                        continue;
                    }
                    let mut pb = PathBuilder::stroke(px(1.8));
                    for (i, v) in series.iter().enumerate() {
                        let x = ox + bw * i as f32 / (series.len() - 1) as f32;
                        let y = oy + bh * (1.0 - ((v + 100.0) / 90.0).clamp(0.0, 1.0));
                        if i == 0 {
                            pb.move_to(point(px(x), px(y)));
                        } else {
                            pb.line_to(point(px(x), px(y)));
                        }
                    }
                    if let Ok(path) = pb.build() {
                        window.paint_path(path, rgb(color));
                    }
                }
            },
        )
        .w(px(w))
        .h(px(h));
        let label = |f: f32, text: &'static str| {
            div().absolute().top(px(h + 2.0)).left(px(w * (f / 20.0).ln() / (1000.0f32).ln() - 10.0)).text_xs().text_color(rgb(MUTED)).child(text)
        };
        div()
            .relative()
            .w(px(w))
            .h(px(h + 20.0))
            .child(plot)
            .child(label(100.0, "100"))
            .child(label(1000.0, "1k"))
            .child(label(10_000.0, "10k"))
            .child(div().absolute().top(px(2.0)).right(px(6.0)).text_xs().text_color(rgb(MUTED)).child("スペクトル  灰=原音 / ピンク=修復後"))
    }

    // ---------- loop range ----------
    pub(crate) fn begin_range(&mut self, frac: f32) {
        self.sel_anchor = Some(frac.clamp(0.0, 1.0));
        self.update_range(frac);
        self.sh.looping.store(true, Relaxed);
    }

    pub(crate) fn update_range(&mut self, frac: f32) {
        let Some(a) = self.sel_anchor else { return };
        let n = self.frames() as f32;
        let f = frac.clamp(0.0, 1.0);
        self.sh.loop_start.store((a.min(f) * n) as u64, Relaxed);
        self.sh.loop_end.store((a.max(f) * n) as u64, Relaxed);
    }

    pub(crate) fn end_range(&mut self) {
        if self.sel_anchor.take().is_some() {
            let (s, e) = (self.sh.loop_start.load(Relaxed), self.sh.loop_end.load(Relaxed));
            let rate = self.file.as_ref().map_or(48000, |f| f.rate) as u64;
            if e < s + rate / 5 {
                self.clear_range();
            } else {
                self.sh.finished.store(false, Relaxed);
                self.sh.seek.store(s as i64, Relaxed);
            }
        }
    }

    pub(crate) fn clear_range(&mut self) {
        self.sh.loop_end.store(0, Relaxed);
        self.sh.loop_start.store(0, Relaxed);
    }

    pub(crate) fn wave_frac(&self, x: f32) -> f32 {
        let (ox, w) = self.wave_rec.get();
        if w > 1.0 { (x - ox) / w } else { 0.0 }
    }
}

// ---------------------------------------------------------------------------------------------
// Spectrogram (time x log-frequency), switchable with the spectrum analyzer

pub(crate) const SG_COLS: usize = 320;
const SG_ROWS: usize = SPEC_BANDS / 2;

pub(crate) struct Sg {
    /// `cols * SPEC_BANDS` band levels in dBFS, column-major.
    pub data: Vec<f32>,
}

/// Whole-file spectrogram on a coarse grid (one 4096-point FFT per column).
pub(crate) fn spectrogram(chs: &[Vec<f32>], rate: u32) -> Sg {
    let frames = chs.first().map_or(0, |c| c.len());
    let mut data = Vec::with_capacity(SG_COLS * SPEC_BANDS);
    for k in 0..SG_COLS {
        if frames < 4096 {
            data.extend(std::iter::repeat(-120.0).take(SPEC_BANDS));
            continue;
        }
        let center = ((k as f64 + 0.5) * frames as f64 / SG_COLS as f64) as usize;
        let pos = center.saturating_sub(2048).min(frames - 4096);
        data.extend(band_levels(chs, pos, rate as f32));
    }
    Sg { data }
}

fn heat(t: f32) -> u32 {
    // dark -> purple -> pink -> near white
    let stops: [(f32, [f32; 3]); 4] = [(0.0, [0x15 as f32, 0x0E as f32, 0x1A as f32]), (0.4, [0x6B as f32, 0x3A as f32, 0x9E as f32]), (0.75, [0xF0 as f32, 0x6B as f32, 0xB8 as f32]), (1.0, [255.0, 0xF1 as f32, 0xF8 as f32])];
    let t = t.clamp(0.0, 1.0);
    for w in stops.windows(2) {
        if t <= w[1].0 {
            let u = (t - w[0].0) / (w[1].0 - w[0].0);
            let c = |i: usize| (w[0].1[i] + (w[1].1[i] - w[0].1[i]) * u) as u32;
            return (c(0) << 16) | (c(1) << 8) | c(2);
        }
    }
    0xFFF1F8
}

impl Studio {
    pub(crate) fn analyzer_view(&self, w: f32, h: f32, frac: f32, cx: &mut Context<Self>) -> Div {
        let mode = self.view_mode;
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(self.button("vm_spec", "スペクトル", mode == 0, cx, |t, _, _, cx| {
                t.view_mode = 0;
                cx.notify();
            }))
            .child(self.button("vm_sg", "スペクトログラム", mode == 1, cx, |t, _, _, cx| {
                t.view_mode = 1;
                cx.notify();
            }));
        let body = if mode == 0 { self.spectrum_view(w, h) } else { self.spectrogram_view(w, h, frac) };
        div().flex().flex_col().gap_2().child(header).child(body)
    }

    fn spectrogram_view(&self, w: f32, h: f32, frac: f32) -> Div {
        let wet_wanted = self.sh.use_wet.load(Relaxed) && !self.sh.diff.load(Relaxed);
        let sg_wet = self.metrics.as_ref().and_then(|m| m.sg_wet.clone());
        let (sg, label) = match (wet_wanted, sg_wet, self.file.as_ref()) {
            (true, Some(s), _) => (Some(s), "修復後 (B)"),
            (_, _, Some(f)) => (Some(f.sg_dry.clone()), if wet_wanted { "原音 (A)（修復後は計算中）" } else { "原音 (A)" }),
            _ => (None, ""),
        };
        let plot = canvas(
            |_, _, _| (),
            move |b: Bounds<gpui::Pixels>, _, window, _| {
                let (ox, oy, bw, bh) = (f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height));
                window.paint_quad(fill(b, rgb(0x120B17)));
                if let Some(sg) = &sg {
                    let (cw, ch) = (bw / SG_COLS as f32, bh / SG_ROWS as f32);
                    for k in 0..SG_COLS {
                        for r in 0..SG_ROWS {
                            let col = &sg.data[k * SPEC_BANDS..(k + 1) * SPEC_BANDS];
                            let db = col[2 * r].max(col[2 * r + 1]);
                            let t = ((db + 100.0) / 62.0).clamp(0.0, 1.0).powf(1.6);
                            if t <= 0.02 {
                                continue;
                            }
                            window.paint_quad(fill(
                                Bounds {
                                    origin: point(px(ox + k as f32 * cw), px(oy + bh - (r + 1) as f32 * ch)),
                                    size: size(px(cw + 0.5), px(ch + 0.5)),
                                },
                                rgb(heat(t)),
                            ));
                        }
                    }
                }
                let x = ox + bw * frac;
                window.paint_quad(fill(Bounds { origin: point(px(x), px(oy)), size: size(px(2.0), px(bh)) }, rgb(LAV)));
            },
        )
        .w(px(w))
        .h(px(h));
        let label_at = |f: f32, text: &'static str| {
            let y = h * (1.0 - (f / 20.0).ln() / (1000.0f32).ln());
            div().absolute().left(px(4.0)).top(px(y - 8.0)).text_xs().text_color(rgb(0xFFFFFFAA)).child(text)
        };
        div()
            .relative()
            .w(px(w))
            .h(px(h))
            .child(plot)
            .child(label_at(100.0, "100"))
            .child(label_at(1000.0, "1k"))
            .child(label_at(10_000.0, "10k"))
            .child(div().absolute().top(px(4.0)).right(px(8.0)).text_xs().text_color(rgb(0xFFFFFFCC)).child(label))
    }
}

// ---------------------------------------------------------------------------------------------
// Optional AI high-frequency regeneration (spec 16). Only the "AI edition" build includes the ONNX runtime.

pub(crate) enum AiMsg {
    Done(Result<(Arc<AudioBuffer>, String), String>),
}

pub(crate) struct AiState {
    pub manifest: Option<PathBuf>,
    pub provider: String,
    pub use_ai: bool,
    /// Generated high-band delta for the loaded file (source rate, same length).
    pub delta: Option<Arc<AudioBuffer>>,
    pub busy: Option<Receiver<AiMsg>>,
    pub progress: Arc<std::sync::atomic::AtomicU32>,
    pub cancel: Arc<std::sync::atomic::AtomicBool>,
    pub note: String,
}

impl AiState {
    pub fn new(app: &AppSettings) -> Self {
        AiState {
            manifest: app.ai_manifest.as_ref().map(PathBuf::from),
            provider: app.ai_provider.clone(),
            use_ai: false,
            delta: None,
            busy: None,
            progress: Arc::new(std::sync::atomic::AtomicU32::new(0)),
            cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            note: String::new(),
        }
    }
}

impl Studio {
    /// The delta to hand to the DSP (None unless enabled and generated for the current file).
    pub(crate) fn ai_delta_for_dsp(&self) -> Option<Arc<AudioBuffer>> {
        if self.ai.use_ai { self.ai.delta.clone() } else { None }
    }

    pub(crate) fn ai_section(&self, side: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        let side = side.child(self.section("AI 高域補完（実験的）"));
        #[cfg(not(feature = "ai"))]
        {
            let _ = cx;
            side.child(div().text_xs().text_color(rgb(MUTED)).child("このビルドにはAI機能が含まれていません（AI版のみ）。詳しくは docs/AI.md"))
        }
        #[cfg(feature = "ai")]
        {
            let mut side = side;
            let name = self.ai.manifest.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "未選択".into());
            side = side.child(div().text_xs().text_color(rgb(MUTED)).child(format!("モデル: {name}")));
            side = side.child(self.button("ai_pick", icon_label("folder-open", "モデルの manifest を選ぶ…", TEXT), false, cx, |t, _, _, cx| t.ai_pick(cx)));
            let mut providers: Vec<(&'static str, &'static str)> = vec![("auto", "自動（GPU優先・失敗したらCPU）"), ("cpu", "CPUのみ")];
            if cfg!(feature = "directml") {
                providers.push(("directml", "DirectML"));
            }
            if cfg!(feature = "cuda") {
                providers.push(("cuda", "CUDA"));
            }
            for (i, (id, label)) in providers.into_iter().enumerate() {
                side = side.child(self.choice(SharedString::from(format!("aip{i}")), format!("実行: {label}"), self.ai.provider == id, cx, move |t, _, _, cx| {
                    t.ai.provider = id.to_string();
                    t.dirty = true;
                    cx.notify();
                }));
            }
            if self.ai.busy.is_some() {
                let pct = f32::from_bits(self.ai.progress.load(Relaxed)) * 100.0;
                side = side.child(self.button("ai_cancel", icon_label("x", &format!("AI生成をキャンセル（{pct:.0}%）"), TEXT), false, cx, |t, _, _, cx| {
                    t.ai.cancel.store(true, Relaxed);
                    cx.notify();
                }));
            } else {
                side = side.child(self.button("ai_gen", icon_label("sparkles", "このファイルでAI補完を生成", TEXT), false, cx, |t, _, _, cx| t.ai_generate(cx)));
            }
            if self.ai.delta.is_some() {
                side = side.child(self.choice("ai_use".into(), if self.ai.use_ai { "AI補完を使う（オン）".into() } else { "AI補完を使う（オフ）".into() }, self.ai.use_ai, cx, |t, _, _, cx| {
                    t.ai.use_ai = !t.ai.use_ai;
                    t.apply_changed(cx);
                }));
            }
            if !self.ai.note.is_empty() {
                side = side.child(div().text_xs().text_color(rgb(WARN)).child(self.ai.note.clone()));
            }
            side.child(div().text_xs().text_color(rgb(MUTED)).child("Air が有効なときだけ反映されます。生成された高域は推定で、元の音の復元ではありません"))
        }
    }

    #[cfg(feature = "ai")]
    fn ai_pick(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(p) = paths.into_iter().next() {
                    let _ = this.update(cx, |t, cx| {
                        t.ai.manifest = Some(p);
                        t.ai.delta = None;
                        t.ai.use_ai = false;
                        t.ai.note.clear();
                        t.dirty = true;
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    #[cfg(feature = "ai")]
    fn ai_generate(&mut self, cx: &mut Context<Self>) {
        use restore_ai::ort_backend::{OrtModel, Provider};
        use restore_ai::{cache, generate_delta, Manifest};
        let (Some(src), Some(file), Some(mp)) = (self.buf.clone(), self.file.as_ref(), self.ai.manifest.clone()) else {
            self.ai.note = "先に音源とモデルを選んでください".into();
            return;
        };
        let cutoff = file.analysis.cutoff.map(|c| c.hz);
        let provider = Provider::parse(&self.ai.provider).unwrap_or(Provider::Auto);
        let progress = self.ai.progress.clone();
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.ai.cancel = cancel.clone();
        progress.store(0f32.to_bits(), Relaxed);
        self.ai.note = "AI補完を生成しています…".into();
        let (tx, rx) = channel();
        self.ai.busy = Some(rx);
        std::thread::spawn(move || {
            let res = (|| -> Result<(Arc<AudioBuffer>, String), String> {
                let (m, model_path) = Manifest::load(&mp).map_err(|e| e.to_string())?;
                let fc = cutoff.map_or(m.default_fc_hz, |c| c.clamp(8_000.0, 12_000.0)).min(0.45 * m.sample_rate.min(src.sample_rate) as f32);
                let key = cache::key(&src, &m, fc);
                if let Some(d) = cache::load(&key) {
                    if d.frames() == src.frames() && d.sample_rate == src.sample_rate && d.num_channels() == src.num_channels() {
                        return Ok((Arc::new(d), "キャッシュから読み込みました".into()));
                    }
                }
                let (mut model, fallback) = OrtModel::load(&model_path, &m, provider).map_err(|e| e.to_string())?;
                let started = Instant::now();
                let (delta, st) = generate_delta(&src, &mut model, &m, cutoff, &cancel, &|p| progress.store(p.to_bits(), Relaxed)).map_err(|e| e.to_string())?;
                let _ = cache::store(&key, &delta);
                let mut note = format!("{} / {}: {:.1}秒、高域は {:.0} Hz から（元の音に対して {:+.1} dB）", m.model_id, model.provider.name(), started.elapsed().as_secs_f64(), st.fc_hz, st.delta_vs_source_db);
                if let Some(f) = fallback {
                    note.push_str(&format!(" ⚠ {f}"));
                }
                Ok((Arc::new(delta), note))
            })();
            let _ = tx.send(AiMsg::Done(res));
        });
        cx.notify();
    }

    #[cfg(not(feature = "ai"))]
    fn ai_generate(&mut self, _cx: &mut Context<Self>) {}

    pub(crate) fn poll_ai(&mut self, cx: &mut Context<Self>) {
        let got = self.ai.busy.as_ref().and_then(|rx| rx.try_recv().ok());
        let Some(AiMsg::Done(res)) = got else { return };
        self.ai.busy = None;
        match res {
            Ok((delta, note)) => {
                self.ai.note = note;
                self.ai.delta = Some(delta);
                self.ai.use_ai = true;
                self.apply_changed(cx);
            }
            // Spec 16.2: a failed or rejected result is discarded and the normal DSP carries on.
            Err(e) if e == "cancelled" => self.ai.note = "AI生成をキャンセルしました".into(),
            Err(e) => self.ai.note = format!("AI補完に失敗しました（通常のDSPで続けます）: {e}"),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Stem separation and per-instrument editing (AI edition)

pub(crate) enum StemMsg {
    Done(Result<(Vec<String>, Arc<Vec<AudioBuffer>>, String), String>),
}

pub(crate) struct StemState {
    pub manifest: Option<PathBuf>,
    pub names: Vec<String>,
    pub data: Option<Arc<Vec<AudioBuffer>>>,
    pub busy: Option<Receiver<StemMsg>>,
    pub progress: Arc<std::sync::atomic::AtomicU32>,
    pub cancel: Arc<std::sync::atomic::AtomicBool>,
    pub note: String,
    pub dl: Option<Receiver<Result<PathBuf, String>>>,
    pub dl_progress: Arc<std::sync::atomic::AtomicU32>,
    pub dl_cancel: Arc<std::sync::atomic::AtomicBool>,
}

/// `models/htdemucs/htdemucs.manifest.json` next to the executable (or its parents), or in the dev tree.
fn default_stem_manifest() -> Option<PathBuf> {
    // Preferred: the "core" graph (STFT on the host; fits on a GPU). Fallback: the end-to-end graph.
    let rels = [
        std::path::Path::new("models").join("htdemucs-core").join("htdemucs.manifest.json"),
        std::path::Path::new("models").join("htdemucs").join("htdemucs.manifest.json"),
    ];
    let mut roots = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        roots.extend(exe.ancestors().skip(1).take(6).map(|d| d.to_path_buf()));
    }
    if let Ok(cwd) = std::env::current_dir() {
        roots.push(cwd.clone());
        roots.push(cwd.join("dev"));
    }
    #[cfg(feature = "ai")]
    if let Some(p) = restore_ai::catalog::CATALOG.iter().filter(|e| e.is_installed()).find_map(|e| e.manifest_path()) {
        return Some(p);
    }
    rels.iter().find_map(|rel| roots.iter().map(|r| r.join(rel)).find(|p| p.exists()))
}

impl StemState {
    pub fn new(app: &AppSettings) -> Self {
        StemState {
            manifest: app.stem_manifest.as_ref().map(PathBuf::from).filter(|p| p.exists()).or_else(default_stem_manifest),
            names: vec![],
            data: None,
            busy: None,
            progress: Arc::new(std::sync::atomic::AtomicU32::new(0)),
            cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            note: String::new(),
            dl: None,
            dl_progress: Arc::new(std::sync::atomic::AtomicU32::new(0)),
            dl_cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }
}

fn stem_label(name: &str) -> String {
    match name {
        "drums" => "ドラム".into(),
        "bass" => "ベース".into(),
        "other" => "その他".into(),
        "vocals" => "ボーカル".into(),
        "guitar" => "ギター".into(),
        "piano" => "ピアノ".into(),
        other => other.to_string(),
    }
}

impl Studio {
    /// Stems to hand to the renderer (only when editing is switched on).
    pub(crate) fn stems_for_dsp(&self) -> Option<Arc<Vec<AudioBuffer>>> {
        if self.s.use_stems { self.stems.data.clone() } else { None }
    }

    fn small_toggle(&self, id: SharedString, label: &'static str, on: bool, cx: &mut Context<Self>, f: impl Fn(&mut Self, &ClickEvent, &mut Window, &mut Context<Self>) + 'static) -> Stateful<Div> {
        div()
            .id(id)
            .w(px(30.0))
            .flex_none()
            .h(px(26.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .cursor_pointer()
            .text_sm()
            .bg(rgb(if on { LAV } else { PANEL2 }))
            .text_color(rgb(if on { ON_ACCENT } else { TEXT }))
            .child(label)
            .on_click(cx.listener(f))
    }

    pub(crate) fn stems_panel(&self, mut side: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        side = side.child(div().text_xs().text_color(rgb(MUTED)).child("STEMS  楽器ごとの編集"));
        #[cfg(not(feature = "ai"))]
        {
            side.child(div().text_xs().text_color(rgb(MUTED)).child("楽器の分離にはAIモデルが必要です。このビルドには含まれていません（AI版のみ）。詳しくは docs/AI.md"))
        }
        #[cfg(feature = "ai")]
        {
            let have_model = self.stems.manifest.as_ref().is_some_and(|p| p.exists());
            if !have_model {
                side = side.child(div().text_xs().text_color(rgb(WARN)).child("分離モデルがありません。公開されているONNXモデルを、ダウンロードできます（ボタンを押した時だけ通信し、ハッシュで検証します）"));
                side = side.child(div().text_xs().text_color(rgb(MUTED)).child(restore_ai::catalog::LICENSE_NOTE));
                if self.stems.dl.is_some() {
                    let pct = f32::from_bits(self.stems.dl_progress.load(Relaxed)) * 100.0;
                    side = side.child(self.button("dl_cancel", icon_label("x", &format!("ダウンロードをキャンセル（{pct:.0}%）"), TEXT), false, cx, |t, _, _, cx| {
                        t.stems.dl_cancel.store(true, Relaxed);
                        cx.notify();
                    }));
                } else {
                    for (i, e) in restore_ai::catalog::CATALOG.iter().enumerate() {
                        let id: &'static str = ["dl0", "dl1", "dl2", "dl3"][i.min(3)];
                        side = side.child(self.button(id, icon_label("download", &format!("{}（{}）", e.label, e.note), TEXT), false, cx, move |t, _, _, cx| t.stems_download(i, cx)));
                    }
                }
                if !self.stems.note.is_empty() {
                    side = side.child(div().text_xs().text_color(rgb(WARN)).child(self.stems.note.clone()));
                }
                return side;
            }
            let name = self.stems.manifest.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "モデル未設定".into());
            side = side.child(div().text_xs().text_color(rgb(MUTED)).child(format!("分離モデル: {name}")));
            if self.stems.busy.is_some() {
                let pct = f32::from_bits(self.stems.progress.load(Relaxed)) * 100.0;
                side = side.child(self.button("stem_cancel", icon_label("x", &format!("分離をキャンセル（{pct:.0}%）"), TEXT), false, cx, |t, _, _, cx| {
                    t.stems.cancel.store(true, Relaxed);
                    cx.notify();
                }));
            } else {
                side = side.child(self.button("stem_go", icon_label("audio-lines", "楽器を分離する（AI）", TEXT), false, cx, |t, _, _, cx| t.stems_separate(cx)));
            }
            if !self.stems.note.is_empty() {
                side = side.child(div().text_xs().text_color(rgb(WARN)).child(self.stems.note.clone()));
            }
            if self.stems.data.is_some() {
                side = side.child(self.choice("stem_use".into(), if self.s.use_stems { "ステム編集を使う（オン）".into() } else { "ステム編集を使う（オフ）".into() }, self.s.use_stems, cx, |t, _, _, cx| {
                    t.push_undo();
                    t.s.use_stems = !t.s.use_stems;
                    t.apply_changed(cx);
                }));
                let n = self.stems.names.len().min(6);
                for i in 0..n {
                    let ctl = self.s.stem_ctl[i];
                    side = side.child(
                        div()
                            .mt_2()
                            .p_2()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .rounded_lg()
                            .border_1()
                            .border_color(rgb(BORDER))
                            .opacity(if self.s.use_stems { 1.0 } else { 0.5 })
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(rgb(CYAN)).child(stem_label(&self.stems.names[i])))
                                    .child(self.small_toggle(SharedString::from(format!("sm{i}")), "M", ctl.mute, cx, move |t, _, _, cx| {
                                        t.push_undo();
                                        t.s.stem_ctl[i].mute = !t.s.stem_ctl[i].mute;
                                        t.apply_changed(cx);
                                    }))
                                    .child(self.small_toggle(SharedString::from(format!("ss{i}")), "S", ctl.solo, cx, move |t, _, _, cx| {
                                        t.push_undo();
                                        t.s.stem_ctl[i].solo = !t.s.stem_ctl[i].solo;
                                        t.apply_changed(cx);
                                    })),
                            )
                            .child(self.slider(SharedString::from(format!("sg{i}")), "音量".into(), Target::StemGain(i), " dB", 236.0, cx))
                            .child(self.slider(SharedString::from(format!("sf{i}")), "エフェクト量".into(), Target::StemFx(i), " x", 236.0, cx)),
                    );
                }
                side = side.child(div().text_xs().text_color(rgb(MUTED)).child("M=ミュート / S=ソロ。エフェクト量は、全体のエフェクト（調整タブ）を、そのステムにどれだけ掛けるかの倍率です。すべて初期値なら、元の音と同じです"));
            } else {
                side = side.child(div().text_xs().text_color(rgb(MUTED)).child("分離すると、ドラム・ベース・その他・ボーカルごとに、音量・ミュート・ソロ・エフェクト量を調整できます。数分かかります（結果はキャッシュされます）"));
            }
            side
        }
    }

    #[cfg(feature = "ai")]
    fn stems_separate(&mut self, cx: &mut Context<Self>) {
        use restore_ai::ort_backend::{AnyStem, Provider};
        use restore_ai::{cache, separate, StemManifest};
        let (Some(src), Some(mp)) = (self.buf.clone(), self.stems.manifest.clone()) else {
            self.stems.note = "先に音源を開いてください（モデルは models フォルダに必要です）".into();
            return;
        };
        if src.duration_secs() > 12.0 * 60.0 {
            self.stems.note = "12分を超える曲は、メモリ不足を避けるため、ステム編集に対応していません".into();
            return;
        }
        let provider = Provider::parse(&self.ai.provider).unwrap_or(Provider::Auto);
        let progress = self.stems.progress.clone();
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.stems.cancel = cancel.clone();
        progress.store(0f32.to_bits(), Relaxed);
        self.stems.note = "楽器を分離しています…（モデルの読み込みに時間がかかります）".into();
        let (tx, rx) = channel();
        self.stems.busy = Some(rx);
        std::thread::spawn(move || {
            let res = (|| -> Result<(Vec<String>, Arc<Vec<AudioBuffer>>, String), String> {
                let (m, model_path) = StemManifest::load(&mp).map_err(|e| e.to_string())?;
                let key = cache::stems_key(&src, &m);
                if let Some(st) = cache::load_stems(&key) {
                    if st.buffers.iter().all(|b| b.frames() == src.frames() && b.sample_rate == src.sample_rate && b.num_channels() == src.num_channels()) {
                        return Ok((st.names, Arc::new(st.buffers), "キャッシュから読み込みました".into()));
                    }
                }
                let (mut model, fallback) = AnyStem::load(&model_path, &m, provider).map_err(|e| e.to_string())?;
                let started = Instant::now();
                let st = separate(&src, &mut model, &m, &cancel, &|p| progress.store(p.to_bits(), Relaxed)).map_err(|e| e.to_string())?;
                let _ = cache::store_stems(&key, &st);
                let mut note = format!("{} / {}: {:.0}秒で分離しました", m.model_id, model.provider.name(), started.elapsed().as_secs_f64());
                if let Some(f) = fallback {
                    note.push_str(&format!(" ⚠ {f}"));
                }
                Ok((st.names, Arc::new(st.buffers), note))
            })();
            let _ = tx.send(StemMsg::Done(res));
        });
        cx.notify();
    }

    #[cfg(feature = "ai")]
    fn stems_download(&mut self, i: usize, cx: &mut Context<Self>) {
        let entry = &restore_ai::catalog::CATALOG[i];
        let progress = self.stems.dl_progress.clone();
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.stems.dl_cancel = cancel.clone();
        progress.store(0f32.to_bits(), Relaxed);
        self.stems.note = "ダウンロードしています…".into();
        let (tx, rx) = channel();
        self.stems.dl = Some(rx);
        std::thread::spawn(move || {
            let res = restore_ai::catalog::CATALOG[i].download(&|p| progress.store(p.to_bits(), Relaxed), &cancel).map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
        let _ = entry;
        cx.notify();
    }

    #[cfg(not(feature = "ai"))]
    fn stems_separate(&mut self, _cx: &mut Context<Self>) {}

    pub(crate) fn poll_stems(&mut self, cx: &mut Context<Self>) {
        let dl = self.stems.dl.as_ref().and_then(|rx| rx.try_recv().ok());
        if let Some(res) = dl {
            self.stems.dl = None;
            match res {
                Ok(path) => {
                    self.stems.manifest = Some(path);
                    self.stems.note = "ダウンロードが完了しました。「楽器を分離する」を押してください".into();
                    self.dirty = true;
                }
                Err(e) if e == "cancelled" => self.stems.note = "ダウンロードをキャンセルしました".into(),
                Err(e) => self.stems.note = format!("ダウンロードに失敗しました: {e}"),
            }
            cx.notify();
        }
        let got = self.stems.busy.as_ref().and_then(|rx| rx.try_recv().ok());
        let Some(StemMsg::Done(res)) = got else { return };
        self.stems.busy = None;
        match res {
            Ok((names, data, note)) => {
                self.stems.names = names;
                self.stems.data = Some(data);
                self.stems.note = note;
                self.s.use_stems = true;
                self.apply_changed(cx);
            }
            Err(e) if e == "cancelled" => self.stems.note = "分離をキャンセルしました".into(),
            Err(e) => self.stems.note = format!("分離に失敗しました: {e}"),
        }
    }
}
