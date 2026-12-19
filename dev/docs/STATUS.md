# Status — m3 AI Music Restoration Studio (m3AMRS)

Last updated 2026-12-20 (second pass). Verified on Windows 11, rustc 1.100.1 (MSVC). `cargo test --workspace --release` passes.
Pinned dependencies resolved as in the spec (symphonia 0.6.1, hound 3.5.1, realfft 3.5.1, ebur128 0.1.11, cpal 0.18.2,
flacenc 0.5.1, gpui / gpui_platform 0.3.0). Cargo.lock is committed.

## Implemented
**DSP / engine** — six modules (Clarity, Density, Air, Depth, Punch, Texture) in the fixed order, global intensity
multiplier, low-band mono (Side removed below N Hz), true-peak look-ahead limiter, loudness trim (match source / manual
target / off), **Maximizer** (raise integrated loudness to a target LUFS under the true-peak ceiling). Bypass is bit-identical.

**Analysis / Auto** — LUFS-I/LRA/true peak, clipping, DC, band ratios, cutoff estimate, rule-based suggestions with
reasons and confidence, **reference-track comparison** (reference's band balance / crest / Side-Mid replace the placeholder
reference levels; confidence 0.85 instead of 0.6).

**I/O** — decode WAV / FLAC / MP3 (Symphonia); **automatic sample-rate conversion to 48 kHz** for non-native rates
(Kaiser-windowed sinc); export WAV 16/24/float and **FLAC 16/24** (TPDF dither, temp file + rename, overwrite guard,
4 GiB RIFF check). FLAC is verified lossless by round-trip tests and by ffmpeg.

**Desktop app (GPUI)** — menu bar, icon rail, sidebar (Adjust / Presets / Analysis / **Advanced** / Settings), **spectrogram view** (switchable with the spectrum), waveform A/B with
rendering progress, transport (play, seek, A/B with level match, difference, mono, loop, **loop range with Shift+drag**,
volume), **spectrum analyzer (original vs processed)**, **before/after LUFS, TP, LRA and stereo correlation**, undo/redo,
**preset save/load (JSON)**, drag & drop, **settings screen** (output device, export format, export loudness mode;
saved to `%APPDATA%\m3AMRS\settings.json`), Lucide icons, LINE Seed JP font, window/exe icon.

**CLI** (`restore`) — analyze / process / **batch (folder)**, presets, `--auto`, `--reference`, `--maximizer`, `--intensity`, `--bass-mono`,
`--format wav-24|wav-16|wav-f32|flac-24|flac-16`.

**AI high-frequency regeneration (optional, AI edition only)** — ONNX Runtime backend, hash-checked manifests, chunked
inference with weighted overlap-add, high-band delta fed into Air with the same level caps, cache, CPU / DirectML / CUDA with CPU
fallback, failure => normal DSP. Verified with a synthetic ONNX model on the real runtime; **no real music model is bundled or
evaluated**. See `docs/AI.md`.

**Manual effects** (Effects tab) — parametric EQ (8 bands: bell / shelves / high-pass / low-pass / notch, with a live curve), compressor
(soft knee, parallel mix), saturator (soft / tube / tape, 4x oversampled), enhancer (high exciter + bass enhancer), stereo / space
(width, mid, side, balance) and the **maximizer** (moved here from the Adjust tab). They run after the restoration modules in preview and export.
Settings use dropdowns (output device, export format, export loudness). AI models can be downloaded from the Stems tab (explicit button, SHA-256 checked).

**Reliability** — the audio callback is lock-free (atomic sample store, replaced snapshots are parked for 5 s); backend xruns
are counted; a device removal / change is detected and the stream is reopened on the chosen or default device;
loading and export can be **cancelled** (checked between stages / packets).

**Long files** — above 8 minutes the module chain runs in 60 s segments with context and cross-fades, which halved the peak memory
for a 19-minute file (see `docs/PERFORMANCE.md`).

**Distribution** — `setup/` builds a self-contained Japanese-only installer (`setup\build.ps1` → `setup\out\m3amrs-setup-<ver>.exe`),
based on the m3imdl installer. THIRD_PARTY_LICENSES.txt is generated from `cargo metadata` and installed with the app.

## Deliberate deviations / interpretations
1. Offline whole-buffer DSP with zero latency. The GUI preview renders 10 s chunks (nearest the playhead first, 1.5 s
   context, 0.1 s cross-fades) in a background thread; parameter changes appear after a few seconds, not within 150 ms.
   Export renders the whole file at once, so preview and export can differ slightly at chunk seams.
2. Supplement level (Density / Texture / Air): the nonlinear delta is scaled so its RMS equals the spec's cap relative
   to the reference band, then multiplied by `Amount × mix/mix_nominal` and the global intensity (default 2.0).
   Taken literally, `mix × s × delta` is inaudible.
3. Depth reflection wet = `wet × 2 × s`. Mud-bell thresholds and Auto thresholds are placeholders, not validated.
4. HF Protection uses the 5–10k / 1–5k ratio plus a spectral-flatness / flux gate (flatness > 0.6 and flux > 0.45 lowers the supplement by 6 dB); preview A/B level match uses RMS, not LUFS.
5. The audio callback is lock-free except that parked snapshots are freed after a fixed 5 s delay rather than by an epoch scheme.
6. FLAC 24-bit files are valid and lossless but larger than WAV with the flacenc library (16-bit compresses normally).
   flacenc writes the last (short) block size as the minimum block size; the writer patches STREAMINFO so that
   Symphonia can read the file back.
7. Playback at a device rate different from the file uses linear interpolation in the callback.

## Not built (spec reference)
- A truly block-based real-time DSP path (every module streaming with latency compensation). The preview renders 10 s chunks
  instead; this is a large separate piece of work.
- A real regeneration model (selection, license check, ONNX export, listening evaluation). The pipeline is ready, see docs/AI.md.
- An installer for the AI edition (it needs the VC++ runtime because ONNX Runtime uses the dynamic CRT).
- Code signing (needs a certificate), 20-song listening evaluation (spec 18.3, needs human listeners), performance on the
  spec's reference 6-core machine.
- Playback at a device rate different from the file still uses linear interpolation in the callback.
- Installer language is Japanese only (by request).

## Known issues
- Auto thresholds are unvalidated; confidence is shown in the UI.
