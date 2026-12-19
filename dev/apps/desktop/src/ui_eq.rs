//! Pro-Q style EQ editor: big curve with a live spectrum, draggable band nodes,
//! scroll = Q, double-click empty = add band, double-click node = remove, right-click node = on/off.
use super::*;
use gpui::{canvas, point, size, Bounds, PathBuilder, ScrollDelta, ScrollWheelEvent};
use restore_core::{BandKind, EQ_BANDS};
use restore_dsp::fx::eq_response_db;

const RANGE_DB: f32 = 18.0;
const F_LO: f32 = 20.0;
const F_RATIO: f32 = 1000.0; // 20 Hz .. 20 kHz
const NODE_HIT: f32 = 13.0;
pub(crate) const BAND_COLORS: [u32; EQ_BANDS] = [0xFF6B8A, 0xFFA45C, 0xF2D95C, 0x7BE08A, 0x5CE0D0, 0x6CB4FF, 0xB08CFF, 0xFF7ADB];

fn fx_x(f: f32, bw: f32) -> f32 {
    bw * (f / F_LO).max(1e-3).ln() / F_RATIO.ln()
}
fn x_fx(x: f32, bw: f32) -> f32 {
    F_LO * F_RATIO.powf((x / bw).clamp(0.0, 1.0))
}
fn db_y(db: f32, bh: f32) -> f32 {
    bh * (0.5 - db / (2.0 * RANGE_DB))
}
fn y_db(y: f32, bh: f32) -> f32 {
    (0.5 - y / bh) * 2.0 * RANGE_DB
}

fn fmt_hz(f: f32) -> String {
    if f >= 1000.0 {
        format!("{:.2} kHz", f / 1000.0)
    } else {
        format!("{:.0} Hz", f)
    }
}

impl Studio {
    /// Plot-local position (x, y) of a window position, and the plot size.
    fn eq_local(&self, p: gpui::Point<gpui::Pixels>) -> Option<(f32, f32, f32, f32)> {
        let (ox, oy, bw, bh) = self.eq_rec.get();
        if bw < 10.0 || bh < 10.0 {
            return None;
        }
        Some((f32::from(p.x) - ox, f32::from(p.y) - oy, bw, bh))
    }

    /// Node position of a band in plot coordinates.
    fn eq_node(&self, i: usize, bw: f32, bh: f32) -> (f32, f32) {
        let eq = &self.s.params.fx.eq;
        let b = &eq.bands[i];
        let db = if b.kind.uses_gain() { b.gain_db } else { eq_response_db(eq, 48000.0, b.freq as f64) as f32 };
        (fx_x(b.freq, bw), db_y(db.clamp(-RANGE_DB, RANGE_DB), bh))
    }

    fn eq_hit(&self, x: f32, y: f32, bw: f32, bh: f32) -> Option<usize> {
        let eq = &self.s.params.fx.eq;
        (0..EQ_BANDS)
            .filter(|&i| eq.bands[i].on)
            .map(|i| {
                let (nx, ny) = self.eq_node(i, bw, bh);
                (i, ((nx - x).powi(2) + (ny - y).powi(2)).sqrt())
            })
            .filter(|(_, d)| *d <= NODE_HIT)
            .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap())
            .map(|(i, _)| i)
    }

    fn eq_set_from_pos(&mut self, i: usize, x: f32, y: f32, bw: f32, bh: f32, fine: bool) {
        let b = &mut self.s.params.fx.eq.bands[i];
        let f = x_fx(x, bw);
        b.freq = if fine { (b.freq * (f / b.freq).powf(0.25)).clamp(20.0, 20000.0) } else { f };
        if b.kind.uses_gain() {
            let g = y_db(y, bh).clamp(-RANGE_DB, RANGE_DB);
            b.gain_db = if fine { b.gain_db + (g - b.gain_db) * 0.25 } else { g };
        }
    }

    pub(crate) fn eq_mouse_down(&mut self, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        let Some((x, y, bw, bh)) = self.eq_local(ev.position) else { return };
        let hit = self.eq_hit(x, y, bw, bh);
        if ev.button == MouseButton::Right {
            if let Some(i) = hit {
                self.push_undo();
                self.s.params.fx.eq.bands[i].on = false;
                self.apply_changed(cx);
            }
            return;
        }
        match (hit, ev.click_count >= 2) {
            (Some(i), true) => {
                // double-click a node: remove the band
                self.push_undo();
                self.s.params.fx.eq.bands[i].on = false;
                self.eq_drag = None;
                self.apply_changed(cx);
            }
            (Some(i), false) => {
                self.eq_sel = i;
                self.push_undo();
                self.eq_drag = Some(i);
                cx.notify();
            }
            (None, true) => {
                // double-click empty space: add a bell band there
                if let Some(i) = (0..EQ_BANDS).find(|&i| !self.s.params.fx.eq.bands[i].on) {
                    self.push_undo();
                    let b = &mut self.s.params.fx.eq.bands[i];
                    b.on = true;
                    b.kind = BandKind::Bell;
                    b.q = 1.0;
                    b.gain_db = 0.0;
                    self.s.params.fx.eq.on = true;
                    self.eq_set_from_pos(i, x, y, bw, bh, false);
                    self.eq_sel = i;
                    self.eq_drag = Some(i);
                    self.apply_changed(cx);
                }
            }
            (None, false) => {}
        }
    }

    pub(crate) fn eq_mouse_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        if let Some(i) = self.eq_drag {
            if ev.dragging() {
                if let Some((x, y, bw, bh)) = self.eq_local(ev.position) {
                    self.eq_set_from_pos(i, x, y, bw, bh, ev.modifiers.shift);
                    self.s.params.fx.eq.on = true;
                    self.apply_changed(cx);
                }
            } else {
                self.eq_drag = None;
            }
        }
    }

    pub(crate) fn eq_scroll(&mut self, ev: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let dy = match ev.delta {
            ScrollDelta::Pixels(p) => f32::from(p.y) / 40.0,
            ScrollDelta::Lines(l) => l.y,
        };
        let Some((x, y, bw, bh)) = self.eq_local(ev.position) else { return };
        let target = self.eq_hit(x, y, bw, bh).unwrap_or(self.eq_sel);
        if !self.s.params.fx.eq.bands[target].on {
            return;
        }
        self.eq_sel = target;
        let b = &mut self.s.params.fx.eq.bands[target];
        b.q = (b.q * 1.12f32.powf(dy)).clamp(0.1, 18.0);
        self.apply_changed(cx);
    }

    pub(crate) fn eq_editor(&self, w: f32, h: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let eq = self.s.params.fx.eq;
        let sel = self.eq_sel;
        let (dry, wet) = (self.spec_dry.clone(), self.spec_wet.clone());
        let rec = self.eq_rec.clone();
        let plot = canvas(
            |_, _, _| (),
            move |b: Bounds<gpui::Pixels>, _, window, _| {
                let (ox, oy, bw, bh) = (f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height));
                rec.set((ox, oy, bw, bh));
                window.paint_quad(fill(b, rgb(0x120B17)));
                // grid
                for f in [30.0f32, 50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10_000.0] {
                    let strong = matches!(f as u32, 100 | 1000 | 10000);
                    window.paint_quad(fill(Bounds { origin: point(px(ox + fx_x(f, bw)), px(oy)), size: size(px(1.0), px(bh)) }, rgba(if strong { 0xFFFFFF20 } else { 0xFFFFFF0C })));
                }
                let mut db = -RANGE_DB + 6.0;
                while db < RANGE_DB {
                    window.paint_quad(fill(Bounds { origin: point(px(ox), px(oy + db_y(db, bh))), size: size(px(bw), px(1.0)) }, rgba(if db == 0.0 { 0xFFFFFF38 } else { 0xFFFFFF10 })));
                    db += 6.0;
                }
                // spectrum (after-processing), as a soft fill
                let series = if wet.len() >= 2 { &wet } else { &dry };
                if series.len() >= 2 {
                    let n = series.len();
                    let col_w = (bw / (n - 1) as f32).max(1.0);
                    for (i, v) in series.iter().enumerate() {
                        let x = ox + bw * i as f32 / (n - 1) as f32;
                        let top = oy + bh * (1.0 - ((v + 100.0) / 80.0).clamp(0.0, 1.0));
                        window.paint_quad(fill(Bounds { origin: point(px(x), px(top)), size: size(px(col_w), px(oy + bh - top)) }, rgba(0xB57AEE26)));
                    }
                }
                let on_color = |i: usize| BAND_COLORS[i];
                // the selected band's own curve, faint
                if eq.bands[sel].on {
                    let mut one = eq;
                    for (i, b) in one.bands.iter_mut().enumerate() {
                        b.on = i == sel;
                    }
                    let steps = (bw / 3.0) as usize;
                    for s in 0..steps {
                        let x = (s as f32 + 0.5) / steps as f32 * bw;
                        let d = eq_response_db(&one, 48000.0, x_fx(x, bw) as f64).clamp(-RANGE_DB as f64, RANGE_DB as f64) as f32;
                        let (y0, y1) = (db_y(0.0, bh), db_y(d, bh));
                        let (top, hgt) = if y1 < y0 { (y1, y0 - y1) } else { (y0, y1 - y0) };
                        window.paint_quad(fill(Bounds { origin: point(px(ox + x), px(oy + top)), size: size(px(bw / steps as f32 + 0.5), px(hgt.max(0.5))) }, rgba((on_color(sel) << 8) | 0x38)));
                    }
                }
                // total curve
                let mut pb = PathBuilder::stroke(px(2.2));
                let steps = (bw / 2.0) as usize;
                for s in 0..=steps {
                    let x = s as f32 / steps as f32 * bw;
                    let d = eq_response_db(&eq, 48000.0, x_fx(x, bw) as f64).clamp(-RANGE_DB as f64 - 4.0, RANGE_DB as f64 + 4.0) as f32;
                    let p = point(px(ox + x), px(oy + db_y(d, bh)));
                    if s == 0 {
                        pb.move_to(p);
                    } else {
                        pb.line_to(p);
                    }
                }
                if let Ok(path) = pb.build() {
                    window.paint_path(path, rgb(if eq.on { 0xFFFFFF } else { 0x6b6b8c }));
                }
                // nodes
                for i in 0..EQ_BANDS {
                    let band = eq.bands[i];
                    if !band.on {
                        continue;
                    }
                    let db = if band.kind.uses_gain() { band.gain_db } else { eq_response_db(&eq, 48000.0, band.freq as f64) as f32 };
                    let (nx, ny) = (ox + fx_x(band.freq, bw), oy + db_y(db.clamp(-RANGE_DB, RANGE_DB), bh));
                    let r = if i == sel { 8.0 } else { 6.0 };
                    window.paint_quad(fill(Bounds { origin: point(px(nx - r - 2.0), px(ny - r - 2.0)), size: size(px(2.0 * r + 4.0), px(2.0 * r + 4.0)) }, rgb(0x120B17)).corner_radii(px(r + 2.0)));
                    window.paint_quad(fill(Bounds { origin: point(px(nx - r), px(ny - r)), size: size(px(2.0 * r), px(2.0 * r)) }, rgb(on_color(i))).corner_radii(px(r)));
                }
            },
        )
        .w(px(w))
        .h(px(h));

        // axis labels (overlay)
        let mut lab = div().absolute().top(px(0.0)).left(px(0.0)).w(px(w)).h(px(h));
        for (f, t) in [(50.0f32, "50"), (100.0, "100"), (200.0, "200"), (500.0, "500"), (1000.0, "1k"), (2000.0, "2k"), (5000.0, "5k"), (10_000.0, "10k")] {
            lab = lab.child(div().absolute().bottom(px(2.0)).left(px(fx_x(f, w) + 3.0)).text_xs().text_color(rgb(MUTED)).child(t));
        }
        let mut db = -RANGE_DB + 6.0;
        while db < RANGE_DB {
            lab = lab.child(div().absolute().right(px(4.0)).top(px(db_y(db, h) - 8.0)).text_xs().text_color(rgb(MUTED)).child(format!("{:+.0}", db)));
            db += 6.0;
        }
        // value read-out for the selected band
        let b = eq.bands[sel];
        if b.on {
            let (nx, ny) = self.eq_node(sel, w, h);
            let text = if b.kind.uses_gain() {
                format!("{}  {:+.1} dB  Q {:.2}", fmt_hz(b.freq), b.gain_db, b.q)
            } else {
                format!("{}  Q {:.2}", fmt_hz(b.freq), b.q)
            };
            let left = (nx + 12.0).min(w - 170.0).max(4.0);
            let top = (ny - 30.0).max(4.0);
            lab = lab.child(div().absolute().left(px(left)).top(px(top)).px_2().py_0p5().rounded_md().bg(rgba(0x000000B0)).text_xs().text_color(rgb(TEXT)).child(text));
        }
        lab = lab.child(div().absolute().left(px(8.0)).top(px(6.0)).text_xs().text_color(rgb(MUTED)).child("ドラッグ=周波数/ゲイン  ホイール=Q  ダブルクリック=追加/削除  Shift=微調整"));

        div()
            .id("eq_editor")
            .relative()
            .w(px(w))
            .h(px(h))
            .flex_none()
            .rounded_md()
            .overflow_hidden()
            .child(plot)
            .child(lab)
            .on_mouse_down(MouseButton::Left, cx.listener(|t, ev: &MouseDownEvent, _w, cx| t.eq_mouse_down(ev, cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(|t, ev: &MouseDownEvent, _w, cx| t.eq_mouse_down(ev, cx)))
            .on_scroll_wheel(cx.listener(|t, ev: &ScrollWheelEvent, _w, cx| t.eq_scroll(ev, cx)))
    }
}
