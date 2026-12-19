//! Multiple open files: parked documents, tab switching/closing, load queue and the tab strip.
use super::*;

/// A document that is open but not the active one.
pub(crate) struct Doc {
    file: FileInfo,
    buf: Arc<AudioBuffer>,
    s: Settings,
    undo: Vec<Settings>,
    redo: Vec<Settings>,
    wet_peaks: Vec<(f32, f32)>,
}

pub(crate) struct DocTab {
    pub(crate) name: String,
    pub(crate) path: PathBuf,
    doc: Option<Doc>,
}

impl Studio {
    /// Move the active document into its tab slot.
    fn park_current(&mut self) {
        if let (Some(file), Some(buf)) = (self.file.take(), self.buf.take()) {
            let doc = Doc {
                file,
                buf,
                s: self.s,
                undo: std::mem::take(&mut self.undo),
                redo: std::mem::take(&mut self.redo),
                wet_peaks: std::mem::take(&mut self.wet_peaks),
            };
            if let Some(t) = self.tabs.get_mut(self.cur) {
                t.doc = Some(doc);
            }
        }
    }

    /// Make `doc` the active document (the caller has parked or dropped the previous one).
    fn install(&mut self, file: FileInfo, buf: Arc<AudioBuffer>, keep: Option<(Settings, Vec<Settings>, Vec<Settings>, Vec<(f32, f32)>)>, cx: &mut Context<Self>) {
        self.sh.playing.store(false, Relaxed);
        self.sh.publish(Arc::new(audio::Loaded::new(buf.clone())));
        self.sh.pos.store(0, Relaxed);
        self.sh.seek.store(0, Relaxed);
        self.sh.finished.store(false, Relaxed);
        self.sh.match_gain.store(1.0f32.to_bits(), Relaxed);
        self.buf = Some(buf);
        self.wet_peaks = vec![(0.0, 0.0); PEAK_COLS];
        self.file = Some(file);
        self.ai.delta = None;
        self.ai.use_ai = false;
        self.stems.data = None;
        self.stems.names.clear();
        self.stems.note.clear();
        self.sel_anchor = None;
        match keep {
            Some((s, undo, redo, wp)) => {
                self.s = s;
                self.undo = undo;
                self.redo = redo;
                if wp.len() == PEAK_COLS {
                    self.wet_peaks = wp;
                }
                self.s.use_stems = false;
            }
            None => {
                self.s.use_stems = false;
                self.s.stem_ctl = [StemControl::default(); 6];
                self.undo.clear();
                self.redo.clear();
            }
        }
        self.refresh_suggestion();
        self.apply_changed(cx);
    }

    /// A freshly decoded file: reuse its tab if it is already open, else add one; either way it becomes active.
    pub(crate) fn add_loaded(&mut self, file: FileInfo, buf: Arc<AudioBuffer>, cx: &mut Context<Self>) {
        self.park_current();
        let existing = self.tabs.iter().position(|t| t.path == file.path);
        let idx = match existing {
            Some(i) => i,
            None => {
                self.tabs.push(DocTab { name: file.name.clone(), path: file.path.clone(), doc: None });
                self.tabs.len() - 1
            }
        };
        self.tabs[idx].doc = None;
        self.cur = idx;
        self.install(file, buf, None, cx);
    }

    pub(crate) fn switch_tab(&mut self, i: usize, cx: &mut Context<Self>) {
        if i == self.cur || i >= self.tabs.len() {
            return;
        }
        self.park_current();
        self.cur = i;
        if let Some(d) = self.tabs[i].doc.take() {
            self.install(d.file, d.buf, Some((d.s, d.undo, d.redo, d.wet_peaks)), cx);
        }
        self.status = format!("切り替え: {}", self.tabs[i].name);
        cx.notify();
    }

    pub(crate) fn close_tab(&mut self, i: usize, cx: &mut Context<Self>) {
        if i >= self.tabs.len() {
            return;
        }
        if i != self.cur {
            self.tabs.remove(i);
            if i < self.cur {
                self.cur -= 1;
            }
            cx.notify();
            return;
        }
        // Closing the active tab: drop it, then show a neighbour (or the empty start screen).
        self.sh.playing.store(false, Relaxed);
        self.file = None;
        self.buf = None;
        self.undo.clear();
        self.redo.clear();
        self.tabs.remove(i);
        if self.tabs.is_empty() {
            self.cur = 0;
            self.wet_peaks.clear();
            self.sh.publish(Arc::new(audio::Loaded::new(Arc::new(AudioBuffer::new(48_000, vec![vec![0.0; 1], vec![0.0; 1]])))));
            self.status = "ファイルを開いてください（Ctrl+O、またはドラッグ＆ドロップ）".into();
        } else {
            self.cur = i.min(self.tabs.len() - 1);
            if let Some(d) = self.tabs[self.cur].doc.take() {
                self.install(d.file, d.buf, Some((d.s, d.undo, d.redo, d.wet_peaks)), cx);
            }
        }
        cx.notify();
    }

    /// Queue files for loading (one at a time; each becomes a tab).
    pub(crate) fn queue_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        for p in paths {
            if !self.load_queue.contains(&p) {
                self.load_queue.push(p);
            }
        }
        self.pump_queue(cx);
    }

    pub(crate) fn pump_queue(&mut self, cx: &mut Context<Self>) {
        if self.load_rx.is_none() && !self.load_queue.is_empty() {
            let p = self.load_queue.remove(0);
            self.load_path(p, cx);
        }
    }

    pub(crate) fn tab_strip(&self, cx: &mut Context<Self>) -> Div {
        let mut bar = div().h(px(36.0)).flex().flex_row().items_end().bg(rgb(PANEL)).border_b_1().border_color(rgb(BORDER));
        if self.tabs.is_empty() {
            return bar.child(
                div().h_full().px_4().flex().items_center().bg(rgb(BG)).border_t_2().border_color(rgb(CYAN)).text_sm().child(
                    div().flex().flex_row().items_center().gap_2().child(icon("music", 14.0, CYAN)).child("ようこそ"),
                ),
            );
        }
        for (i, t) in self.tabs.iter().enumerate() {
            let active = i == self.cur;
            let mut name = t.name.clone();
            if name.chars().count() > 22 {
                name = format!("{}…", name.chars().take(21).collect::<String>());
            }
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("doc{i}")))
                    .h_full()
                    .pl_3()
                    .pr_1()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .text_sm()
                    .bg(rgb(if active { BG } else { PANEL }))
                    .border_t_2()
                    .border_color(rgb(if active { CYAN } else { PANEL }))
                    .border_r_1()
                    .border_color(rgb(BORDER))
                    .text_color(rgb(if active { TEXT } else { MUTED }))
                    .hover(|s| s.bg(rgb(if active { BG } else { PANEL2 })))
                    .child(icon("music", 14.0, if active { CYAN } else { MUTED }))
                    .child(name)
                    .child(
                        div()
                            .id(SharedString::from(format!("docx{i}")))
                            .w(px(20.0))
                            .h(px(20.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_md()
                            .hover(|s| s.bg(rgb(PANEL2)))
                            .child(icon("x", 12.0, MUTED))
                            .on_click(cx.listener(move |t, _, _, cx| {
                                cx.stop_propagation();
                                t.close_tab(i, cx);
                            })),
                    )
                    .on_click(cx.listener(move |t, _, _, cx| t.switch_tab(i, cx))),
            );
        }
        bar.child(
            div()
                .id("doc_add")
                .w(px(32.0))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(rgb(PANEL2)))
                .child(icon("plus", 14.0, MUTED))
                .on_click(cx.listener(|t, _, _, cx| t.open_dialog(cx))),
        )
    }
}
