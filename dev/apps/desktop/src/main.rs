#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod adv;
mod audio;
mod render;
mod settings;
mod ui_extra;
mod ui_fx;

use audio::{Output, Shared, PEAK_COLS};
use gpui::{
    canvas, div, fill, img, point, prelude::*, px, rgb, rgba, size, App, AssetSource, Div, Svg, svg, Bounds, ClickEvent, Context, ExternalPaths, FocusHandle, FontWeight, ObjectFit, TitlebarOptions,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathPromptOptions, ScrollDelta, ScrollEvent,
    SharedString, Window, WindowBounds, WindowOptions,
};
use gpui_platform::application;
use restore_analysis::{analyze, suggest, suggest_with_reference, Analysis, SuggestConfig, Suggestion};
use restore_core::{AudioBuffer, Params, Preset};
use restore_dsp::{Advanced, Context as DspContext};
use restore_engine::StemControl;
use restore_io::{decode_file_cancel, decode_file_ex, write_audio, DecodeLimits, OutFormat};
use settings::AppSettings;
use std::time::Instant;
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

// Palette shared with the m3imdl project (pink / purple pop, dark).
const BG: u32 = 0x150E1A;
const PANEL: u32 = 0x1E1526;
const PANEL2: u32 = 0x2D2139;
const BORDER: u32 = 0x33263F;
const TEXT: u32 = 0xF6ECF8;
const MUTED: u32 = 0xA897B4;
const LAV: u32 = 0xB57AEE;
const CYAN: u32 = 0xF06BB8; // primary accent (pink)
const ON_ACCENT: u32 = 0x2A0F1E;
const WARN: u32 = 0xFBBF24;
const APP_NAME: &str = "m3 AI Music Restoration Studio";
const FONT: &str = "LINE Seed JP_OTF";
const MODULES: [&str; 6] = ["Clarity 明瞭度", "Density 厚み", "Air 空気感", "Depth 奥行き", "Punch アタック", "Texture 質感"];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Target {
    Amount(usize),
    BassMono,
    Intensity,
    MaxLufs,
    TargetLufs,
    Adv(usize),
    StemGain(usize),
    StemFx(usize),
    Fx(usize),
    EqFreq,
    EqGain,
    EqQ,
    Ceiling,
    Volume,
}

impl Target {
    fn is_log(self) -> bool {
        match self {
            Target::EqFreq | Target::EqQ => true,
            Target::Fx(i) => ui_fx::FXP[i].log,
            _ => false,
        }
    }

    fn to_frac(self, v: f32) -> f32 {
        let (lo, hi, _) = self.range();
        let f = if self.is_log() { (v.max(lo).ln() - lo.ln()) / (hi.ln() - lo.ln()) } else { (v - lo) / (hi - lo) };
        f.clamp(0.0, 1.0)
    }

    fn from_frac(self, f: f32) -> f32 {
        let (lo, hi, _) = self.range();
        let f = f.clamp(0.0, 1.0);
        if self.is_log() { (lo.ln() + f * (hi.ln() - lo.ln())).exp() } else { lo + f * (hi - lo) }
    }

    /// (min, max, default)
    fn range(self) -> (f32, f32, f32) {
        match self {
            Target::Amount(_) => (0.0, 100.0, 0.0),
            Target::BassMono => (0.0, 200.0, 90.0),
            Target::Intensity => (0.0, 3.0, 2.0),
            Target::MaxLufs => (-16.0, -6.0, -10.0),
            Target::TargetLufs => (-24.0, -6.0, -14.0),
            Target::Adv(i) => (adv::ADV[i].min, adv::ADV[i].max, adv::default_of(i)),
            Target::StemGain(_) => (-24.0, 12.0, 0.0),
            Target::StemFx(_) => (0.0, 2.0, 1.0),
            Target::Fx(i) => (ui_fx::FXP[i].min, ui_fx::FXP[i].max, (ui_fx::FXP[i].get)(&restore_core::FxSettings::default())),
            Target::EqFreq => (20.0, 20000.0, 1000.0),
            Target::EqGain => (-24.0, 24.0, 0.0),
            Target::EqQ => (0.1, 18.0, 1.0),
            Target::Ceiling => (-3.0, -0.3, -1.0),
            Target::Volume => (0.0, 1.0, 0.8),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Settings {
    params: Params,
    bass: f32,
    intensity: f32,
    max_on: bool,
    max_lufs: f32,
    adv: Advanced,
    /// Per-stem edits (drums, bass, other, vocals, ...). Used only when `use_stems` is on and stems exist.
    stem_ctl: [StemControl; 6],
    use_stems: bool,
}

struct Drag {
    target: Target,
    start_x: f32,
    start_val: f32,
    full_px: f32,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Adjust,
    Effects,
    Presets,
    Analysis,
    Settings,
    Advanced,
    Stems,
}

struct FileInfo {
    path: PathBuf,
    name: String,
    rate: u32,
    channels: usize,
    frames: usize,
    analysis: Analysis,
    suggestion: Suggestion,
    suggestion_plain: Suggestion,
    sg_dry: Arc<ui_extra::Sg>,
    orig_rate: Option<u32>,
    dry_peaks: Vec<(f32, f32)>,
}

enum LoadMsg {
    Done(Box<Result<(FileInfo, Arc<AudioBuffer>), String>>),
}

enum ExportMsg {
    Done(Result<String, String>),
}

struct Studio {
    sh: Arc<Shared>,
    tx: Sender<render::Job>,
    out: Result<Output, String>,
    file: Option<FileInfo>,
    buf: Option<Arc<AudioBuffer>>,
    s: Settings,
    undo: Vec<Settings>,
    redo: Vec<Settings>,
    drag: Option<Drag>,
    load_rx: Option<Receiver<LoadMsg>>,
    export_rx: Option<Receiver<ExportMsg>>,
    status: String,
    rev: u64,
    focus: FocusHandle,
    last_sig: (u64, u64, u64, bool),
    wet_peaks: Vec<(f32, f32)>,
    peaks_seen: u64,
    tab: Tab,
    wave_rec: Rc<Cell<(f32, f32)>>,
    app_format: OutFormat,
    devices: Vec<audio::DeviceInfo>,
    device_id: Option<String>,
    loudness_mode: u8,
    target_lufs: f32,
    dirty: bool,
    last_save: Instant,
    ref_name: Option<String>,
    ref_analysis: Option<Analysis>,
    ref_rx: Option<Receiver<Result<(String, Analysis), String>>>,
    sel_anchor: Option<f32>,
    cancel: Arc<std::sync::atomic::AtomicBool>,
    view_mode: u8,
    ai: ui_extra::AiState,
    eq_sel: usize,
    dd_open: Option<&'static str>,
    stems: ui_extra::StemState,
    spec_dry: Vec<f32>,
    spec_wet: Vec<f32>,
    last_spec: Instant,
    spec_sig: (u64, u64),
    metrics: Option<ui_extra::WetMetrics>,
    metrics_rev: u64,
    metrics_rx: Option<Receiver<(u64, ui_extra::WetMetrics)>>,
}

/// Looks for `assets/<name>` next to the executable (or its parents), then in the working directory.
fn asset_path(name: &str) -> PathBuf {
    let mut cands = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        for dir in exe.ancestors().skip(1).take(6) {
            cands.push(dir.join("assets").join(name));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        cands.push(cwd.join("assets").join(name));
        cands.push(cwd.join("dev").join("assets").join(name));
    }
    cands.iter().find(|p| p.exists()).cloned().unwrap_or_else(|| PathBuf::from("assets").join(name))
}

fn load_fonts(cx: &App) {
    let mut fonts: Vec<std::borrow::Cow<'static, [u8]>> = vec![];
    for f in ["LINESeedJP_OTF_Rg.otf", "LINESeedJP_OTF_Bd.otf"] {
        match std::fs::read(asset_path(&format!("fonts/{f}"))) {
            Ok(b) => fonts.push(std::borrow::Cow::Owned(b)),
            Err(e) => eprintln!("font {f} not found: {e}"),
        }
    }
    if !fonts.is_empty() {
        if let Err(e) = cx.text_system().add_fonts(fonts) {
            eprintln!("could not register fonts: {e}");
        }
    }
}

/// Lucide icons (same set as gpui-kit-assets), embedded in the executable.
macro_rules! icons {
    ($($n:literal),* $(,)?) => {
        const ICONS: &[(&str, &[u8])] = &[
            $((concat!("icons/", $n, ".svg"), include_bytes!(concat!("../../../assets/icons/", $n, ".svg")))),*
        ];
    };
}
icons!(
    "folder-open", "download", "undo-2", "redo-2", "sliders-horizontal", "star", "activity", "play", "pause", "repeat",
    "audio-lines", "settings-2", "check", "plus", "diff", "wand-sparkles", "music", "volume-2", "triangle-alert", "sparkles", "settings", "save", "x",
    "git-compare",
);

struct Assets;
impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        Ok(ICONS.iter().find(|(p, _)| *p == path).map(|(_, b)| std::borrow::Cow::Borrowed(*b)))
    }
    fn list(&self, _path: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(ICONS.iter().map(|(p, _)| SharedString::from(*p)).collect())
    }
}

fn icon(name: &str, size: f32, color: u32) -> Svg {
    svg().path(format!("icons/{name}.svg")).size(px(size)).flex_none().text_color(rgb(color))
}

fn icon_label(name: &str, label: &str, color: u32) -> Div {
    div().flex().flex_row().items_center().gap_1p5().child(icon(name, 16.0, color)).child(label.to_string())
}

fn fmt_time(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

fn compute_peaks(buf: &AudioBuffer) -> Vec<(f32, f32)> {
    let frames = buf.frames();
    (0..PEAK_COLS)
        .map(|c| {
            let (s, e) = (c * frames / PEAK_COLS, ((c + 1) * frames / PEAK_COLS).min(frames));
            let (mut lo, mut hi) = (0.0f32, 0.0f32);
            for ch in &buf.channels {
                for &v in &ch[s..e.max(s)] {
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
            }
            (lo, hi)
        })
        .collect()
}

impl Studio {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let sh = Shared::new();
        let (tx, rx) = channel();
        let shw = sh.clone();
        std::thread::spawn(move || render::worker(rx, shw));
        let app = AppSettings::load();
        sh.volume.store(app.volume.to_bits(), Relaxed);
        let out = audio::start(sh.clone(), app.device_id.as_deref());
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let this = Studio {
            sh,
            tx,
            out,
            file: None,
            buf: None,
            s: Settings { params: app.params, bass: app.bass, intensity: app.intensity, max_on: app.max_on, max_lufs: app.max_lufs, adv: app.adv, stem_ctl: [StemControl::default(); 6], use_stems: false },
            undo: vec![],
            redo: vec![],
            drag: None,
            load_rx: None,
            export_rx: None,
            status: "ファイルを開いてください（Ctrl+O、またはドラッグ＆ドロップ）".into(),
            rev: 0,
            focus,
            last_sig: (0, 0, 0, false),
            wet_peaks: vec![],
            peaks_seen: 0,
            tab: Tab::Adjust,
            wave_rec: Rc::new(Cell::new((0.0, 0.0))),
            app_format: OutFormat::parse(&app.format).unwrap_or(OutFormat::Wav(restore_io::WavFormat::Pcm24)),
            devices: audio::list_devices(),
            device_id: app.device_id.clone(),
            loudness_mode: app.loudness_mode,
            target_lufs: app.target_lufs,
            dirty: false,
            last_save: Instant::now(),
            ref_name: None,
            ref_analysis: None,
            ref_rx: None,
            sel_anchor: None,
            cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            view_mode: 0,
            ai: ui_extra::AiState::new(&app),
            eq_sel: 2,
            dd_open: None,
            stems: ui_extra::StemState::new(&app),
            spec_dry: vec![],
            spec_wet: vec![],
            last_spec: Instant::now(),
            spec_sig: (u64::MAX, 0),
            metrics: None,
            metrics_rev: 0,
            metrics_rx: None,
        };
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(33)).await;
            if this.update(cx, |t, cx| t.tick(cx)).is_err() {
                break;
            }
        })
        .detach();
        this
    }

    // ---------- state plumbing ----------
    fn push_undo(&mut self) {
        if self.undo.last() != Some(&self.s) {
            self.undo.push(self.s);
            if self.undo.len() > 100 {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
    }

    fn apply_changed(&mut self, cx: &mut Context<Self>) {
        self.dirty = true;
        self.s.params.output.maximizer_lufs = if self.s.max_on { Some(self.s.max_lufs) } else { None };
        self.s.params = self.s.params.validated();
        self.rev += 1;
        if let Some(f) = &self.file {
            let mut adv = self.s.adv;
            adv.bass_mono_hz = self.s.bass;
            adv.intensity = self.s.intensity;
            let ctx = DspContext { cutoff_hz: f.analysis.cutoff.map(|c| c.hz), ai_delta: self.ai_delta_for_dsp() };
            let stems = self.stems_for_dsp();
            let _ = self.tx.send(render::Job { rev: self.rev, params: self.s.params, adv, ctx, src_lufs: f.analysis.loudness.integrated_lufs.map(|v| v as f32), stems, stem_ctl: self.s.stem_ctl.to_vec() });
        }
        cx.notify();
    }

    fn get(&self, t: Target) -> f32 {
        let a = &self.s.params.amounts;
        match t {
            Target::Amount(i) => [a.clarity, a.density, a.air, a.depth, a.punch, a.texture][i],
            Target::Intensity => self.s.intensity,
            Target::MaxLufs => self.s.max_lufs,
            Target::TargetLufs => self.target_lufs,
            Target::Adv(i) => (adv::ADV[i].get)(&self.s.adv),
            Target::StemGain(i) => self.s.stem_ctl[i].gain_db,
            Target::StemFx(i) => self.s.stem_ctl[i].fx_scale,
            Target::Fx(i) => (ui_fx::FXP[i].get)(&self.s.params.fx),
            Target::EqFreq => self.s.params.fx.eq.bands[self.eq_sel].freq,
            Target::EqGain => self.s.params.fx.eq.bands[self.eq_sel].gain_db,
            Target::EqQ => self.s.params.fx.eq.bands[self.eq_sel].q,
            Target::BassMono => self.s.bass,
            Target::Ceiling => self.s.params.output.ceiling_dbtp,
            Target::Volume => self.sh.f(&self.sh.volume),
        }
    }

    fn set(&mut self, t: Target, v: f32) {
        let (lo, hi, _) = t.range();
        let v = v.clamp(lo, hi);
        let a = &mut self.s.params.amounts;
        match t {
            Target::Amount(i) => match i {
                0 => a.clarity = v,
                1 => a.density = v,
                2 => a.air = v,
                3 => a.depth = v,
                4 => a.punch = v,
                _ => a.texture = v,
            },
            Target::BassMono => self.s.bass = v,
            Target::Intensity => self.s.intensity = v,
            Target::MaxLufs => self.s.max_lufs = v,
            Target::Adv(i) => {
                (adv::ADV[i].set)(&mut self.s.adv, v);
                self.dirty = true;
            }
            Target::StemGain(i) => self.s.stem_ctl[i].gain_db = v,
            Target::StemFx(i) => self.s.stem_ctl[i].fx_scale = v,
            Target::Fx(i) => (ui_fx::FXP[i].set)(&mut self.s.params.fx, v),
            Target::EqFreq => self.s.params.fx.eq.bands[self.eq_sel].freq = v,
            Target::EqGain => self.s.params.fx.eq.bands[self.eq_sel].gain_db = v,
            Target::EqQ => self.s.params.fx.eq.bands[self.eq_sel].q = v,
            Target::TargetLufs => {
                self.target_lufs = v;
                self.s.params.output.target_lufs = Some(v);
                self.dirty = true;
            }
            Target::Ceiling => self.s.params.output.ceiling_dbtp = v,
            Target::Volume => {
                self.sh.volume.store(v.to_bits(), Relaxed);
                self.dirty = true;
            }
        }
    }

    fn toggle(&mut self, i: usize) {
        let e = &mut self.s.params.enabled;
        match i {
            0 => e.clarity = !e.clarity,
            1 => e.density = !e.density,
            2 => e.air = !e.air,
            3 => e.depth = !e.depth,
            4 => e.punch = !e.punch,
            _ => e.texture = !e.texture,
        }
    }

    fn enabled(&self, i: usize) -> bool {
        let e = &self.s.params.enabled;
        [e.clarity, e.density, e.air, e.depth, e.punch, e.texture][i]
    }

    fn do_undo(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.undo.pop() {
            self.redo.push(self.s);
            self.s = p;
            self.apply_changed(cx);
        }
    }

    fn do_redo(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.redo.pop() {
            self.undo.push(self.s);
            self.s = p;
            self.apply_changed(cx);
        }
    }

    // ---------- transport ----------
    fn frames(&self) -> usize {
        self.file.as_ref().map_or(0, |f| f.frames)
    }

    fn toggle_play(&mut self, cx: &mut Context<Self>) {
        if self.file.is_none() {
            return;
        }
        let playing = self.sh.playing.load(Relaxed);
        if !playing && (self.sh.finished.swap(false, Relaxed) || self.sh.pos.load(Relaxed) as usize >= self.frames()) {
            self.sh.seek.store(0, Relaxed);
        }
        self.sh.playing.store(!playing, Relaxed);
        cx.notify();
    }

    fn seek_frac(&mut self, frac: f32) {
        let n = self.frames();
        let f = frac.clamp(0.0, 1.0);
        self.sh.finished.store(false, Relaxed);
        self.sh.seek.store((f * n as f32) as i64, Relaxed);
        self.sh.pos.store((f * n as f32) as u64, Relaxed);
    }

    // ---------- file / export ----------
    fn open_dialog(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(p) = paths.into_iter().next() {
                    let _ = this.update(cx, |t, cx| t.load_path(p, cx));
                }
            }
        })
        .detach();
    }

    fn load_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.cancel.store(true, Relaxed);
        let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.cancel = flag.clone();
        self.sh.playing.store(false, Relaxed);
        self.status = format!("読み込み中: {}", path.display());
        let (tx, rx) = channel();
        self.load_rx = Some(rx);
        std::thread::spawn(move || {
            let res = (|| -> Result<(FileInfo, Arc<AudioBuffer>), String> {
                let decoded = decode_file_cancel(&path, &DecodeLimits::default(), &flag).map_err(|e| e.to_string())?;
                let orig_rate = decoded.original_rate;
                let buf = decoded.buf;
                let analysis = analyze(&buf);
                let suggestion = suggest(&analysis, &SuggestConfig::default());
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let info = FileInfo {
                    path: path.clone(),
                    name,
                    rate: buf.sample_rate,
                    channels: buf.num_channels(),
                    frames: buf.frames(),
                    analysis,
                    suggestion_plain: suggestion.clone(),
                    sg_dry: Arc::new(ui_extra::spectrogram(&buf.channels, buf.sample_rate)),
                    suggestion,
                    orig_rate,
                    dry_peaks: compute_peaks(&buf),
                };
                Ok((info, Arc::new(buf)))
            })();
            let _ = tx.send(LoadMsg::Done(Box::new(res)));
        });
        cx.notify();
    }

    fn export_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(f) = &self.file else { return };
        let dir = f.path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
        let stem = f.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let rx = cx.prompt_for_new_path(&dir, Some(&format!("{stem}_restored.{}", self.app_format.extension())));
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(p))) = rx.await {
                let _ = this.update(cx, |t, cx| t.export_to(p, cx));
            }
        })
        .detach();
    }

    fn export_to(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.cancel = flag.clone();
        let Some(buf) = self.buf.clone() else { return };
        let mut adv = self.s.adv;
        adv.bass_mono_hz = self.s.bass;
            adv.intensity = self.s.intensity;
        let params = self.s.params;
        let fmt_out = self.app_format;
        let export_stems = self.stems_for_dsp().map(|s| (s, self.s.stem_ctl.to_vec()));
        let export_ctx = self.ai_delta_for_dsp().map(|d| DspContext { cutoff_hz: self.file.as_ref().and_then(|f| f.analysis.cutoff.map(|c| c.hz)), ai_delta: Some(d) });
        let (tx, rx) = channel();
        self.export_rx = Some(rx);
        self.status = "書き出し中…（全曲を処理しています）".into();
        std::thread::spawn(move || {
            let rendered = match &export_stems {
                Some((st, ctl)) => restore_engine::render_stems_cancellable(&buf, &restore_engine::StemMix { stems: st, controls: ctl }, &params, &adv, export_ctx, &flag),
                None => restore_engine::render_cancellable(&buf, &params, &adv, export_ctx, &flag),
            };
            let Some((out, rep)) = rendered else {
                let _ = tx.send(ExportMsg::Done(Err("cancelled".into())));
                return;
            };
            let res = write_audio(&path, &out, fmt_out, true, 1).map_err(|e| e.to_string()).map(|_| {
                format!(
                    "書き出し完了: {}  LUFS {:.1} → {:.1} / TP {:.2} dBTP{}",
                    path.display(),
                    rep.source_lufs.unwrap_or(f64::NAN),
                    rep.output_lufs.unwrap_or(f64::NAN),
                    rep.true_peak_dbtp,
                    if rep.warnings.is_empty() { String::new() } else { format!(" ⚠ {}", rep.warnings.join(" / ")) }
                )
            });
            let _ = tx.send(ExportMsg::Done(res));
        });
        cx.notify();
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        let loaded = self.load_rx.as_ref().and_then(|rx| rx.try_recv().ok());
        if let Some(LoadMsg::Done(res)) = loaded {
            self.load_rx = None;
            match *res {
                Ok((info, buf)) => {
                    self.sh.publish(Arc::new(audio::Loaded::new(buf.clone())));
                    self.sh.pos.store(0, Relaxed);
                    self.sh.seek.store(0, Relaxed);
                    self.sh.finished.store(false, Relaxed);
                    self.sh.match_gain.store(1.0f32.to_bits(), Relaxed);
                    self.status = match info.orig_rate {
                    Some(r) => format!("読み込み完了: {}（{r} Hz → 48000 Hz に変換しました）", info.name),
                    None => format!("読み込み完了: {}", info.name),
                };
                    self.buf = Some(buf);
                    self.wet_peaks = vec![(0.0, 0.0); PEAK_COLS];
                    self.file = Some(info);
                    self.ai.delta = None;
                    self.ai.use_ai = false;
                    self.stems.data = None;
                    self.stems.names.clear();
                    self.stems.note.clear();
                    self.s.use_stems = false;
                    self.s.stem_ctl = [StemControl::default(); 6];
                    self.refresh_suggestion();
                    self.undo.clear();
                    self.redo.clear();
                    self.apply_changed(cx);
                }
                Err(e) => {
                    self.status = if e.contains("cancelled") { "読み込みをキャンセルしました".into() } else { format!("読み込み失敗: {e}") }
                }
            }
            changed = true;
        }
        let exported = self.export_rx.as_ref().and_then(|rx| rx.try_recv().ok());
        if let Some(ExportMsg::Done(r)) = exported {
            self.export_rx = None;
            self.status = r.unwrap_or_else(|e| if e == "cancelled" { "書き出しをキャンセルしました".into() } else { format!("書き出し失敗: {e}") });
            changed = true;
        }
        self.poll_reference();
        self.poll_ai(cx);
        self.poll_stems(cx);
        if self.sh.stream_error.swap(false, Relaxed) {
            self.recover_audio(cx);
        }
        self.poll_metrics();
        self.update_spectrum();
        if self.dirty && self.last_save.elapsed() > Duration::from_millis(1500) {
            self.save_settings();
        }
        let rev = self.sh.peaks_rev.load(Relaxed);
        if rev != self.peaks_seen {
            self.peaks_seen = rev;
            self.wet_peaks = self.sh.meta.lock().unwrap().wet_peaks.clone();
            changed = true;
        }
        let sig = (
            self.sh.pos.load(Relaxed) / 1000,
            self.sh.chunks_fresh.load(Relaxed),
            self.sh.underruns.load(Relaxed),
            self.sh.playing.load(Relaxed),
        );
        if sig != self.last_sig || changed {
            self.last_sig = sig;
            cx.notify();
        }
    }

    // ---------- UI pieces ----------
    fn button(
        &self,
        id: &'static str,
        label: impl IntoElement,
        active: bool,
        cx: &mut Context<Self>,
        f: impl Fn(&mut Self, &ClickEvent, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .px_3()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .bg(rgb(if active { LAV } else { PANEL2 }))
            .text_color(rgb(if active { ON_ACCENT } else { TEXT }))
            .hover(|s| s.opacity(0.85))
            .child(label)
            .on_click(cx.listener(f))
    }

    fn menu_item(
        &self,
        id: &'static str,
        icon_name: &'static str,
        label: &'static str,
        cx: &mut Context<Self>,
        f: impl Fn(&mut Self, &ClickEvent, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .px_3()
            .py_0p5()
            .rounded_md()
            .cursor_pointer()
            .text_color(rgb(TEXT))
            .hover(|s| s.bg(rgb(PANEL2)))
            .child(icon_label(icon_name, label, TEXT))
            .on_click(cx.listener(f))
    }

    fn rail_item(
        &self,
        id: &'static str,
        glyph: &'static str,
        label: &'static str,
        tab: Tab,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active = self.tab == tab;
        div()
            .id(id)
            .w_full()
            .py_2()
            .flex()
            .flex_col()
            .items_center()
            .gap_0p5()
            .cursor_pointer()
            .border_l_2()
            .border_color(rgb(if active { CYAN } else { PANEL }))
            .bg(rgb(if active { PANEL2 } else { PANEL }))
            .text_color(rgb(if active { CYAN } else { MUTED }))
            .hover(|s| s.text_color(rgb(CYAN)))
            .child(icon(glyph, 22.0, if active { CYAN } else { MUTED }))
            .child(div().text_xs().whitespace_nowrap().child(label))
            .on_click(cx.listener(move |t, _, _, cx| {
                t.tab = tab;
                if tab == Tab::Settings {
                    t.devices = audio::list_devices();
                }
                cx.notify();
            }))
    }

    fn slider(
        &self,
        id: SharedString,
        label: SharedString,
        t: Target,
        unit: &'static str,
        width: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (lo, hi, _) = t.range();
        let v = self.get(t);
        let frac = t.to_frac(v);
        div()
            .id(id)
            .flex()
            .flex_col()
            .gap_1()
            .w(px(width))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _w, cx| {
                    this.push_undo();
                    if ev.click_count >= 2 {
                        let d = t.range().2;
                        this.set(t, d);
                        if t == Target::Volume {
                            cx.notify();
                        } else {
                            this.apply_changed(cx);
                        }
                    } else {
                        this.drag = Some(Drag { target: t, start_x: f32::from(ev.position.x), start_val: this.get(t), full_px: width });
                    }
                }),
            )
            .on_scroll(cx.listener(move |this, ev: &ScrollEvent, _w, cx| {
                let dy = match ev.delta {
                    ScrollDelta::Pixels(p) => f32::from(p.y) / 40.0,
                    ScrollDelta::Lines(l) => l.y,
                };
                let (lo, hi, _) = t.range();
                let step = 0.01 * if ev.modifiers.shift { 0.1 } else { 1.0 };
                this.push_undo();
                let nv = t.from_frac(t.to_frac(this.get(t)) + dy.signum() * step * dy.abs().clamp(1.0, 3.0));
                this.set(t, nv);
                if t == Target::Volume {
                    cx.notify();
                } else {
                    this.apply_changed(cx);
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .text_sm()
                    .child(div().text_color(rgb(TEXT)).child(label))
                    .child(div().text_color(rgb(MUTED)).whitespace_nowrap().child({ let span = hi - lo; let dec = if span <= 2.0 { 3 } else if span <= 20.0 { 2 } else { 1 }; format!("{v:.dec$}{unit}") })),
            )
            .child(
                div()
                    .w_full()
                    .h(px(8.0))
                    .rounded_full()
                    .bg(rgb(PANEL2))
                    .child(div().h_full().w(px(width * frac)).rounded_full().bg(rgb(CYAN))),
            )
    }
}

fn wave(peaks: Vec<(f32, f32)>, color: u32, h: f32, w: f32, rec: Rc<Cell<(f32, f32)>>) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |b: Bounds<gpui::Pixels>, _, window, _| {
            rec.set((f32::from(b.origin.x), f32::from(b.size.width)));
            let n = peaks.len().max(1);
            let cw = f32::from(b.size.width) / n as f32;
            let mid = f32::from(b.origin.y) + h / 2.0;
            for (i, (lo, hi)) in peaks.iter().enumerate() {
                let top = mid - hi.min(1.0) * h / 2.0;
                let bot = mid - lo.max(-1.0) * h / 2.0;
                let bh = (bot - top).max(1.0);
                window.paint_quad(fill(
                    Bounds { origin: point(px(f32::from(b.origin.x) + i as f32 * cw), px(top)), size: size(px(cw.max(1.0)), px(bh)) },
                    rgb(color),
                ));
            }
        },
    )
    .w(px(w))
    .h(px(h))
}

const RAIL_W: f32 = 72.0;
const SIDE_W: f32 = 300.0;
const MAIN_PAD: f32 = 24.0;

impl Render for Studio {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vw = f32::from(window.viewport_size().width);
        let wave_w = (vw - RAIL_W - SIDE_W - MAIN_PAD * 2.0 - 34.0).max(300.0);
        let frames = self.frames().max(1);
        let pos = self.sh.pos.load(Relaxed) as f32;
        let frac = (pos / frames as f32).clamp(0.0, 1.0);
        let rate = self.file.as_ref().map_or(48000, |f| f.rate) as f64;
        let playing = self.sh.playing.load(Relaxed);
        let use_wet = self.sh.use_wet.load(Relaxed);
        let diff = self.sh.diff.load(Relaxed);
        let mono = self.sh.mono.load(Relaxed);
        let looping = self.sh.looping.load(Relaxed);
        let (range_start, range_end) = (self.sh.loop_start.load(Relaxed), self.sh.loop_end.load(Relaxed));
        let (done, total) = (self.sh.chunks_fresh.load(Relaxed), self.sh.chunks_total.load(Relaxed));
        let mg_db = 20.0 * self.sh.f(&self.sh.match_gain).max(1e-6).log10();
        let dry_peaks = self.file.as_ref().map(|f| f.dry_peaks.clone()).unwrap_or_default();
        let wet_peaks = self.wet_peaks.clone();
        let has_file = self.file.is_some();

        let info_text = match &self.file {
            Some(f) => {
                let a = &f.analysis;
                format!(
                    "{} Hz {}ch {}  |  LUFS {}  TP {:.1} dBTP  |  カットオフ {}",
                    f.rate,
                    f.channels,
                    fmt_time(f.frames as f64 / f.rate as f64),
                    a.loudness.integrated_lufs.map_or("n/a".into(), |v| format!("{v:.1}")),
                    a.loudness.true_peak_dbtp,
                    a.cutoff.map_or("なし".into(), |c| format!("{:.1} kHz", c.hz / 1000.0)),
                )
            }
            None => String::new(),
        };

        // ---- menu bar ----
        let menubar = div()
            .h(px(36.0))
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_3()
            .bg(rgb(PANEL))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(img(asset_path("icon.png")).size(px(24.0)).object_fit(ObjectFit::Contain))
            .child(div().mx_2().text_color(rgb(CYAN)).font_weight(FontWeight::BOLD).child("m3AMRS"))
            .child(self.menu_item("m_open", "folder-open", "開く", cx, |t, _, _, cx| t.open_dialog(cx)))
            .child(self.menu_item("m_export", "download", "書き出し", cx, |t, _, _, cx| t.export_dialog(cx)))
            .child(self.menu_item("m_undo", "undo-2", "元に戻す", cx, |t, _, _, cx| t.do_undo(cx)))
            .child(self.menu_item("m_redo", "redo-2", "やり直し", cx, |t, _, _, cx| t.do_redo(cx)))
            .child(
                div().flex_1().min_w_0().flex().justify_end().child(
                    div().max_w_full().overflow_hidden().whitespace_nowrap().text_ellipsis().text_xs().text_color(rgb(MUTED)).child(info_text),
                ),
            );

        // ---- rail ----
        let rail = div()
            .w(px(RAIL_W))
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(BORDER))
            .child(self.rail_item("r_adj", "sliders-horizontal", "調整", Tab::Adjust, cx))
            .child(self.rail_item("r_pre", "star", "プリセット", Tab::Presets, cx))
            .child(self.rail_item("r_fx", "sparkles", "エフェクト", Tab::Effects, cx))
            .child(self.rail_item("r_ana", "activity", "解析", Tab::Analysis, cx))
            .child(self.rail_item("r_stm", "audio-lines", "ステム", Tab::Stems, cx))
            .child(self.rail_item("r_adv", "settings-2", "詳細", Tab::Advanced, cx))
            .child(self.rail_item("r_set", "settings", "設定", Tab::Settings, cx));

        // ---- sidebar ----
        let mut side = div()
            .id("sidebar")
            .w(px(SIDE_W))
            .h_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(BORDER))
            .overflow_y_scroll();
        match self.tab {
            Tab::Adjust => {
                side = side.child(div().text_xs().text_color(rgb(MUTED)).child("ADJUST  調整"));
                for (i, name) in MODULES.iter().enumerate() {
                    let on = self.enabled(i);
                    side = side.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .opacity(if on { 1.0 } else { 0.45 })
                            .child(
                                div()
                                    .id(SharedString::from(format!("tg{i}")))
                                    .w(px(20.0))
                                    .h(px(20.0))
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(rgb(if on { CYAN } else { PANEL2 }))
                                    .text_color(rgb(ON_ACCENT))
                                    .text_sm()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .children(on.then(|| icon("check", 14.0, ON_ACCENT)))
                                    .on_click(cx.listener(move |t, _, _, cx| {
                                        t.push_undo();
                                        t.toggle(i);
                                        t.apply_changed(cx);
                                    })),
                            )
                            .child(self.slider(SharedString::from(format!("sl{i}")), SharedString::from(*name), Target::Amount(i), "", 226.0, cx)),
                    );
                }
                side = side
                    .child(div().h(px(1.0)).w_full().bg(rgb(BORDER)))
                    .child(self.slider("inten".into(), "全体の強さ".into(), Target::Intensity, " x", 254.0, cx))
                    .child(self.slider("bass".into(), "低域モノ化".into(), Target::BassMono, " Hz", 254.0, cx))
                    .child(self.slider("ceil".into(), "True Peak 上限".into(), Target::Ceiling, " dBTP", 254.0, cx))
                    .child(div().text_xs().text_color(rgb(MUTED)).child("ダブルクリックで初期値 / ホイール±1 / Shiftで細かく"));
            }
            Tab::Presets => {
                side = side.child(div().text_xs().text_color(rgb(MUTED)).child("PRESETS  プリセット"));
                side = side.child(self.preset_io_ui(cx));
                for (k, p) in Preset::ALL.iter().enumerate() {
                    let p = *p;
                    let id: &'static str = ["p0", "p1", "p2", "p3", "p4", "p5"][k];
                    side = side.child(
                        div()
                            .id(id)
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(rgb(PANEL2))
                            .hover(|s| s.opacity(0.85))
                            .child(p.name())
                            .on_click(cx.listener(move |t, _, _, cx| {
                                t.push_undo();
                                t.s.params.amounts = p.amounts();
                                t.apply_changed(cx);
                            })),
                    );
                }
            }
            Tab::Settings => {
                side = self.settings_panel(side, cx);
            }
            Tab::Advanced => {
                side = self.advanced_panel(side, cx);
            }
            Tab::Stems => {
                side = self.stems_panel(side, cx);
            }
            Tab::Effects => {
                side = self.effects_panel(side, cx);
            }
            Tab::Analysis => {
                side = side.child(div().text_xs().text_color(rgb(MUTED)).child("ANALYSIS  解析 / Auto"));
                if let Some(f) = &self.file {
                    let sg = f.suggestion.clone();
                    side = side.child(self.button("auto", icon_label("wand-sparkles", "提案を適用", TEXT), false, cx, move |t, _, _, cx| {
                        if sg.applicable {
                            t.push_undo();
                            t.s.params.amounts = sg.amounts;
                            t.apply_changed(cx);
                        }
                    }));
                    side = side.child(self.reference_ui(cx));
                    for r in &f.suggestion.reasons {
                        side = side.child(div().text_xs().text_color(rgb(MUTED)).child(r.clone()));
                    }
                    side = side.child(div().text_xs().text_color(rgb(WARN)).child(format!(
                        "信頼度 {:.0}%: {}",
                        f.suggestion.confidence * 100.0,
                        if self.ref_name.is_some() { "参照曲あり。それでも、ジャンルや音作りの違いには注意してください" } else { "基準となる参照曲が無いため、提案値を0.6倍に控えめにしています（しきい値も未検証の仮値）" }
                    )));
                    for w in &f.analysis.warnings {
                        side = side.child(div().text_xs().text_color(rgb(WARN)).child(format!("⚠ {w}")));
                    }
                } else {
                    side = side.child(div().text_xs().text_color(rgb(MUTED)).child("ファイルを開くと解析結果が出ます"));
                }
            }
        }

        // ---- main area ----
        let tab_title = self.file.as_ref().map_or("ようこそ".to_string(), |f| f.name.clone());
        let tabbar = div()
            .h(px(36.0))
            .flex()
            .flex_row()
            .items_end()
            .bg(rgb(PANEL))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .h_full()
                    .px_4()
                    .flex()
                    .items_center()
                    .bg(rgb(BG))
                    .border_t_2()
                    .border_color(rgb(CYAN))
                    .text_sm()
                    .child(div().flex().flex_row().items_center().gap_2().child(icon("music", 14.0, CYAN)).child(tab_title)),
            );

        let content = if !has_file {
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(div().text_color(rgb(TEXT)).text_size(px(40.0)).font_weight(FontWeight::BOLD).child("m3AMRS"))
                .child(div().text_color(rgb(MUTED)).text_lg().child("AI音楽の音質を、ローカルで整えるスタジオ"))
                .child(div().mt_4().text_color(rgb(TEXT)).text_lg().child("スタート"))
                .child(
                    div()
                        .id("start_open")
                        .cursor_pointer()
                        .text_color(rgb(CYAN))
                        .child(div().flex().flex_row().items_center().gap_2().child(icon("folder-open", 18.0, CYAN)).child("ファイルを開く…（Ctrl+O）"))
                        .on_click(cx.listener(|t, _, _, cx| t.open_dialog(cx))),
                )
                .child(div().text_color(rgb(MUTED)).text_sm().child("WAV / FLAC / MP3 をウィンドウへドラッグ＆ドロップでも開けます"))
                .into_any_element()
        } else {
            let wave_card = div()
                .id("wave")
                .flex()
                .flex_col()
                .gap_1()
                .p_4()
                .rounded_xl()
                .bg(rgb(PANEL))
                .border_1()
                .border_color(rgb(BORDER))
                .cursor_pointer()
                .relative()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |t, ev: &MouseDownEvent, _w, cx| {
                        let frac = t.wave_frac(f32::from(ev.position.x));
                        if ev.modifiers.shift {
                            t.begin_range(frac);
                        } else {
                            t.seek_frac(frac);
                        }
                        cx.notify();
                    }),
                )
                .child(div().text_color(rgb(MUTED)).text_xs().child("原音 (A)"))
                .child(wave(dry_peaks, 0x7D6A92, 80.0, wave_w, self.wave_rec.clone()))
                .child(div().text_color(rgb(MUTED)).text_xs().child(format!("修復後 (B)  — レンダリング {done}/{total}")))
                .child(wave(wet_peaks, CYAN, 80.0, wave_w, Rc::new(Cell::new((0.0, 0.0)))))
                .children((range_end > range_start).then(|| {
                    let n = self.frames().max(1) as f32;
                    div()
                        .absolute()
                        .top(px(16.0))
                        .left(px(16.0 + wave_w * range_start as f32 / n))
                        .w(px(wave_w * (range_end - range_start) as f32 / n))
                        .h(px(196.0))
                        .bg(rgba(0xB57AEE30))
                        .border_x_1()
                        .border_color(rgb(LAV))
                }))
                .child(div().absolute().top(px(16.0)).left(px(16.0 + wave_w * frac)).w(px(2.0)).h(px(196.0)).bg(rgb(LAV)));

            let cur = pos as f64 / rate;
            let dur = self.frames() as f64 / rate;
            let has_range = range_end > range_start;
            let transport = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_3()
                .p_3()
                .rounded_xl()
                .bg(rgba(0x1E152640))
                .border_1()
                .border_color(rgb(BORDER))
                .child(self.button("play", if playing { icon_label("pause", "停止", ON_ACCENT) } else { icon_label("play", "再生", TEXT) }, playing, cx, |t, _, _, cx| t.toggle_play(cx)))
                .child(div().w(px(96.0)).text_color(rgb(TEXT)).child(format!("{} / {}", fmt_time(cur), fmt_time(dur))))
                .child(self.button("ab_a", "A 原音", !use_wet && !diff, cx, |t, _, _, cx| {
                    t.sh.use_wet.store(false, Relaxed);
                    t.sh.diff.store(false, Relaxed);
                    cx.notify();
                }))
                .child(self.button("ab_b", "B 修復", use_wet && !diff, cx, |t, _, _, cx| {
                    t.sh.use_wet.store(true, Relaxed);
                    t.sh.diff.store(false, Relaxed);
                    cx.notify();
                }))
                .child(self.button("diff", icon_label("diff", "差分", if diff { ON_ACCENT } else { TEXT }), diff, cx, |t, _, _, cx| {
                    let d = t.sh.diff.load(Relaxed);
                    t.sh.diff.store(!d, Relaxed);
                    cx.notify();
                }))
                .child(self.button("mono", "モノ", mono, cx, |t, _, _, cx| {
                    let d = t.sh.mono.load(Relaxed);
                    t.sh.mono.store(!d, Relaxed);
                    cx.notify();
                }))
                .child(self.button("loop", icon_label("repeat", "ループ", if looping { ON_ACCENT } else { TEXT }), looping, cx, |t, _, _, cx| {
                    let d = t.sh.looping.load(Relaxed);
                    t.sh.looping.store(!d, Relaxed);
                    cx.notify();
                }))
                .child(self.slider("vol".into(), "音量".into(), Target::Volume, "", 140.0, cx))
                .children(has_range.then(|| self.button("range_clear", icon_label("x", "範囲解除", TEXT), false, cx, |t, _, _, cx| {
                    t.clear_range();
                    cx.notify();
                })))
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!("A/B音量合わせ {mg_db:+.1} dB")));

            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(wave_card)
                .child(transport)
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{}   |   Shift+ドラッグでループ範囲を指定", self.metrics_text())))
                .child(self.analyzer_view((wave_w * 0.62).max(300.0), 150.0, frac, cx))
                .into_any_element()
        };

        let main_area = div()
            .flex_1()
            .h_full()
            .min_w_0()
            .flex()
            .flex_col()
            .child(tabbar)
            .child(
                div()
                    .flex_1()
                    .relative()
                    .overflow_hidden()
                    .p(px(MAIN_PAD))
                    .child(
                        img(asset_path("chibi_n.png"))
                            .absolute()
                            .right(px(8.0))
                            .bottom(px(-10.0))
                            .size(px(380.0))
                            .opacity(0.24)
                            .object_fit(ObjectFit::Contain),
                    )
                    .child(content),
            );

        // ---- status bar ----
        let device = match &self.out {
            Ok(o) => format!("出力 {} Hz", o.rate),
            Err(e) => format!("オーディオ出力エラー: {e}"),
        };
        let statusbar = div()
            .h(px(28.0))
            .flex()
            .flex_row()
            .items_center()
            .gap_4()
            .px_3()
            .text_xs()
            .text_color(rgb(MUTED))
            .bg(rgb(PANEL))
            .border_t_1()
            .border_color(rgb(BORDER))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(self.status.clone()))
            .children((self.load_rx.is_some() || self.export_rx.is_some()).then(|| {
                div()
                    .id("cancel_job")
                    .px_2()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(rgb(PANEL2))
                    .text_color(rgb(TEXT))
                    .child("キャンセル")
                    .on_click(cx.listener(|t, _, _, cx| {
                        t.cancel.store(true, Relaxed);
                        cx.notify();
                    }))
            }))
            .child(device)
            .child(format!("アンダーラン {}", self.sh.underruns.load(Relaxed)));

        div()
            .id("root")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|t, ev: &KeyDownEvent, _w, cx| {
                let k = ev.keystroke.key.as_str();
                let ctrl = ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform;
                match (k, ctrl) {
                    ("space", false) => t.toggle_play(cx),
                    ("o", true) => t.open_dialog(cx),
                    ("e", true) => t.export_dialog(cx),
                    ("z", true) => t.do_undo(cx),
                    ("y", true) => t.do_redo(cx),
                    _ => {}
                }
            }))
            .on_mouse_move(cx.listener(|t, ev: &MouseMoveEvent, _w, cx| {
                if t.sel_anchor.is_some() {
                    if ev.dragging() {
                        let f = t.wave_frac(f32::from(ev.position.x));
                        t.update_range(f);
                        cx.notify();
                    } else {
                        t.end_range();
                    }
                }
                if let Some(d) = &t.drag {
                    if ev.dragging() {
                        let (target, sx, sv, full) = (d.target, d.start_x, d.start_val, d.full_px);
                        let (lo, hi, _) = target.range();
                        let fine = if ev.modifiers.shift { 0.1 } else { 1.0 };
                        let nv = target.from_frac(target.to_frac(sv) + (f32::from(ev.position.x) - sx) / full * fine);
                        t.set(target, nv);
                        if matches!(target, Target::Volume | Target::TargetLufs) {
                            cx.notify();
                        } else {
                            t.apply_changed(cx);
                        }
                    } else {
                        t.drag = None;
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|t, _: &MouseUpEvent, _w, cx| {
                    t.drag = None;
                    t.end_range();
                    cx.notify();
                }),
            )
            .on_drop(cx.listener(|t, paths: &ExternalPaths, _w, cx| {
                if let Some(p) = paths.paths().first() {
                    t.load_path(p.clone(), cx);
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family(FONT)
            .child(menubar)
            .child(div().flex_1().min_h_0().flex().flex_row().child(rail).child(side).child(main_area))
            .child(statusbar)
    }
}

fn main() {
    application().with_assets(Assets).run(|cx: &mut App| {
        load_fonts(cx);
        let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(960.), px(640.))),
                titlebar: Some(TitlebarOptions { title: Some(APP_NAME.into()), ..Default::default() }),
                ..Default::default()
            },
            |window, cx| {
                let view = cx.new(|cx| Studio::new(window, cx));
                if let Some(p) = std::env::args().nth(1) {
                    view.update(cx, |s, cx| s.load_path(PathBuf::from(p), cx));
                }
                view
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
