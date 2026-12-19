# AI high-frequency regeneration (optional, experimental)

Implements spec 16. It is **off in the normal build and installer**: the normal `m3amrs.exe` contains no ONNX Runtime
and downloads nothing (`cargo tree` shows no `ort` in the default dependency tree). The AI edition is a separate build.

## What exists

- `crates/restore-ai`: manifest + SHA-256 check, resampling to the model rate, 5 s chunks with 1 s overlap and weighted
  overlap-add, per-chunk peak normalisation (optional), `delta = HP(model - original, fc)` with `fc` = detected source cutoff
  (clamped to 8-12 kHz) or the manifest default, finite/shape validation, on-disk cache, cancel + progress.
- ONNX Runtime backend (`--features onnx`): CPU always; DirectML and CUDA behind `--features directml` / `cuda`. If the requested
  provider cannot be used the CPU provider takes over and the UI/CLI says why.
- Integration: the delta replaces the synthesised harmonics inside **Air**. It goes through the same level cap (at most -15 dB
  re the 3.5-8.5 kHz donor band), "HF already present" factor and HF protection, so it can never dominate or replace the original
  low/mid band. A failed, rejected (non-finite / wrong shape) or cancelled generation is discarded and the normal DSP runs.
- CLI: `restore process in.wav --ai-model model.manifest.json [--ai-provider cpu|directml|cuda] [--no-ai-cache]`.
  GUI (AI edition): Settings tab > "AI 高域補完" (choose manifest, provider, generate, on/off).
- Inference is offline only (generated once per file/model/settings, cached in `%LOCALAPPDATA%\m3AMRS\ai-cache`, max 3 GiB).

## What does NOT exist: a real model

No music bandwidth-extension model is bundled or has been evaluated. The repository only ships a synthetic test model
(`cargo run -p restore-ai --example make_test_model -- <dir>`: `y = 1.5 x`) that proves the pipeline works with the real
ONNX Runtime. To use real AI regeneration someone has to choose a model, check its license and training data, export it to
ONNX and write a manifest. Open points that need a decision or listening tests:

- Candidate research models (AudioSR, Apollo, AP-BWE, ...) are PyTorch checkpoints; ONNX export, fixed input shapes
  (`[1, 2, N]`, f32) and operator support must be verified per model. Many are speech models (16 kHz source) and may sound
  wrong on music.
- Quality of the generated band (harshness, aliasing, pre-echo) can only be judged by listening.
- Speed / VRAM on the target GPU (e.g. RTX 5060 Ti 8 GB) is unmeasured.

## Manifest example

```json
{
  "model_id": "example-bwe", "version": "1.0", "file": "example-bwe.onnx",
  "sha256": "<64 hex chars of the .onnx file>", "license": "MIT",
  "sample_rate": 48000, "channels": 2,
  "input_name": "input", "output_name": "output",
  "chunk_secs": 5.0, "overlap_secs": 1.0,
  "normalization": { "kind": "peak_per_chunk", "target_peak": 0.9 },
  "default_fc_hz": 10000.0, "tested_providers": ["CPU", "DirectML"]
}
```
The model must map `[1, 2, N]` f32 (N = chunk_secs x sample_rate) to the same shape. Models are loaded only from a local
path with a matching SHA-256; nothing is downloaded automatically. Only trusted models should be used.

## Building the AI edition

```powershell
cd dev
.\build-ai.ps1                  # CPU           -> target-ai\release\m3amrs.exe, restore.exe
.\build-ai.ps1 -features "ai,directml"
```
The first build downloads the ONNX Runtime binaries (pyke CDN). The AI edition is built **without** `+crt-static` (ONNX Runtime
uses the dynamic CRT), so it needs the Visual C++ runtime on the target PC. No AI installer is produced yet.

---

# Stem separation and per-instrument editing (AI edition)

Unlike high-frequency regeneration, a real, openly distributed ONNX model exists for this, and it is wired in end to end.

**Model**: HT-Demucs (Meta AI, MIT) exported to ONNX by StemSplit —
<https://huggingface.co/StemSplitio/htdemucs-onnx> (`htdemucs.onnx`, 316 MB, opset 17, fp32). Input `mix` `[1, 2, 343980]` f32 at
44.1 kHz, output `stems` `[1, 4, 2, 343980]` in the order drums, bass, other, vocals. The file is **not committed**
(`dev/models/` is git-ignored); download it into `dev/models/htdemucs/` (or next to the installed exe under `models/htdemucs/`).
`models/htdemucs/htdemucs.manifest.json` pins its SHA-256 (`68d0bf16...5e74`, equal to the hash published by the host), so a
different or tampered file is refused. Licensing note: the code and export are MIT; the weights were trained on MUSDB18-HQ and
additional data, so check the upstream terms before *redistributing* the model inside an installer.

**Pipeline** (`restore-ai::separate`): resample to 44.1 kHz stereo, 7.8 s segments with 25 % overlap and cross-fade
overlap-add, silent segments skipped, every stem resampled back to the source rate and length. Results are cached
(16-bit, `%LOCALAPPDATA%\m3AMRS\ai-cache`, max 6 GiB).

**Editing model** (`restore-engine::stems`): `out = mix + sum_i( gain_i * fx_i(stem_i) - stem_i )`.
Each stem has gain (-24..+12 dB), mute, solo and an effect multiplier (0..2 x the global effect strength; the global
modules/Amounts from the Adjust tab are applied *to that stem only*). Because the correction is added to the original mix, untouched
controls reproduce the original exactly, and whatever the separation did not capture stays in the mix. Loudness trim, maximizer
and the true-peak limiter run after the sum, as usual.

- GUI (AI edition): **ステム** tab > "楽器を分離する（AI）" > per-stem M / S / volume / effect amount. Preview and export both use it.
- CLI: `restore separate in.wav --model dev\models\htdemucs\htdemucs.manifest.json --out-dir stems\ [--ai-provider cpu|directml|cuda]`
  writes `<name>_drums.wav`, `_bass.wav`, `_other.wav`, `_vocals.wav` and prints how closely the stems add up to the mix.
- Limit: files up to 12 minutes (the four stems are kept in memory).

## Update: the recommended model is now the "core" graph (GPU-capable, 4-8x faster)

The first model above (graph with a convolutional STFT inside) did not fit on an 8 GB GPU under DirectML (out of memory)
and took 56 s on the CPU for a 167 s song. It was replaced as the default by the **core** export of HT-Demucs from
<https://huggingface.co/HRSadeghi/demucs-onnx> (`htdemucs.onnx` 168 MB fp32, `htdemucs_fp16.onnx` 91 MB, `htdemucs_int8.onnx` 84 MB).
Only the network is in the graph; the STFT / inverse STFT / normalisation are implemented in Rust
(`restore-ai::demucs_core`, a port of the MIT-licensed reference implementation, verified to reconstruct band-limited audio to
below -60 dB in the interior of a segment). Manifests: `dev/models/htdemucs-core/*.manifest.json` (`"arch": "demucs_core"`).

Measured here (167 s stereo song, HT-Demucs, 44.1 kHz):

| model | provider | time |
|---|---|---:|
| core fp32 | DirectML on RTX 5060 Ti | 7.0 s |
| core fp16 | DirectML on RTX 5060 Ti | 5.8 s |
| core fp32 | CPU | 33.7 s |
| core int8 | CPU | 29.5 s |
| end-to-end fp32 (old) | CPU | 56 s (GPU: out of memory) |

The provider defaults to **Auto**: CUDA (if built in) -> DirectML (if built in) -> CPU. Every GPU provider is test-run on silence after
loading; if that fails the next one is used and the reason is shown. A failed model/provider pair is remembered
(`%LOCALAPPDATA%\m3AMRS\ai-cache\gpu-failed-*.txt`) so Auto does not repeat a slow failure; selecting a provider explicitly retries it.

**Licence caution**: the host of this export states that the Demucs weights carry Meta's terms (non-commercial, CC BY-NC 4.0).
The other export (StemSplit) lists MIT. The upstream situation is not settled here: do not bundle these weights in an installer or
use them commercially without checking the upstream Demucs licence. Models are therefore downloaded by the user into
`dev/models/` (git-ignored) and are not part of the installer.
