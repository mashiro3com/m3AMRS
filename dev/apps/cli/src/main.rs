//! `restore` — headless analysis / processing CLI.
//! Exit codes: 0 ok, 2 bad arguments, 3 decode failure, 4 processing failure,
//! 5 export failure, 130 cancelled.

use restore_analysis::{analyze, suggest, suggest_with_reference, SuggestConfig};
use restore_core::{Params, Preset, PresetFile};
use restore_dsp::Advanced;
use restore_engine::render;
use restore_io::{decode_file, decode_file_ex, write_audio, DecodeLimits, IoError, OutFormat, WavFormat};
use serde_json::json;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

const USAGE: &str = "\
restore analyze <input> [--json <file>]
restore process <input> --out <file.wav> [options]
restore process <input> --stems-model <stems.manifest.json> --stem-gain drums=2 --stem-mute vocals --stem-solo bass --stem-fx other=1.5 --out <file>   (AI build; per-instrument editing)
restore separate <input> --model <stems.manifest.json> --out-dir <folder> [--ai-provider cpu|directml|cuda]   (AI build only)
restore batch <folder> --out-dir <folder> [process options]   (every .wav / .flac / .mp3 in the folder)

process options:
  --preset <name>            neutral|airy|warm|vocal|transparent|bypass (default neutral)
  --preset-file <json>       load a preset file
  --auto                     replace amounts with Auto Analyze suggestions
  --suggest-config <json>    override Auto thresholds
  --clarity|--density|--air|--depth|--punch|--texture <0-100>
  --bypass                   unity path (no DSP, no limiter)
  --target-lufs <source|N>   loudness target (default source)
  --no-loudness-match        skip loudness trim
  --ceiling <dBTP>           true-peak ceiling, -3..-0.3 (default -1)
  --format <wav-24|wav-16|wav-f32|flac-24|flac-16>   (default: from the --out extension, else wav-24)
  --dither-seed <N>          TPDF dither seed (default 1)
  --ai-model <manifest.json>  AI high-frequency regeneration (needs a build with --features ai; Air must be > 0)
  --ai-provider <auto|cpu|directml|cuda>   inference device (default auto: GPU first, then CPU)
  --no-ai-cache              do not reuse / store generated deltas
  --maximizer <LUFS>        raise loudness to this target with a true-peak limiter (e.g. -10)
  --intensity <0-3>         global strength multiplier (default 2.0)
  --reference <file>        with --auto: use this track as the tonal reference
  --bass-mono <Hz>         remove Side below Hz (default 90, 0 = off)
  --overwrite                allow replacing an existing output file
  --json <file>              write a JSON report
  --save-preset <file>       write the effective settings as a preset
";

struct Fail(u8, String);

fn fail<T>(code: u8, msg: impl Into<String>) -> Result<T, Fail> {
    Err(Fail(code, msg.into()))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Fail(code, msg)) => {
            eprintln!("error: {msg}");
            if code == 2 {
                eprintln!("\n{USAGE}");
            }
            ExitCode::from(code)
        }
    }
}

#[derive(Clone)]
struct Opts {
    out_dir: Option<PathBuf>,
    input: PathBuf,
    out: Option<PathBuf>,
    json: Option<PathBuf>,
    preset: Option<String>,
    preset_file: Option<PathBuf>,
    suggest_cfg: Option<PathBuf>,
    save_preset: Option<PathBuf>,
    amounts: [Option<f32>; 6],
    auto: bool,
    bypass: bool,
    target_lufs: Option<String>,
    no_match: bool,
    ceiling: Option<f32>,
    format: Option<OutFormat>,
    reference: Option<PathBuf>,
    seed: u64,
    overwrite: bool,
    bass_mono: Option<f32>,
    intensity: Option<f32>,
    maximizer: Option<f32>,
    ai_model: Option<PathBuf>,
    model: Option<PathBuf>,
    stems_model: Option<PathBuf>,
    stem_edits: Vec<(String, String, f32)>,
    ai_provider: Option<String>,
    no_ai_cache: bool,
}

const MODULES: [&str; 6] = ["clarity", "density", "air", "depth", "punch", "texture"];

fn parse(args: &[String]) -> Result<Opts, Fail> {
    let mut it = args.iter();
    let input = match it.next() {
        Some(s) if !s.starts_with("--") => PathBuf::from(s),
        _ => return fail(2, "missing input file"),
    };
    let mut o = Opts {
        input,
        out_dir: None,
        out: None,
        json: None,
        preset: None,
        preset_file: None,
        suggest_cfg: None,
        save_preset: None,
        amounts: [None; 6],
        auto: false,
        bypass: false,
        target_lufs: None,
        no_match: false,
        ceiling: None,
        format: None,
        reference: None,
        seed: 1,
        overwrite: false,
        bass_mono: None,
        intensity: None,
        maximizer: None,
        ai_model: None,
        model: None,
        stems_model: None,
        stem_edits: Vec::new(),
        ai_provider: None,
        no_ai_cache: false,
    };
    while let Some(a) = it.next() {
        let mut val = |name: &str| -> Result<String, Fail> {
            it.next()
                .cloned()
                .ok_or_else(|| Fail(2, format!("{name} needs a value")))
        };
        match a.as_str() {
            "--out" => o.out = Some(PathBuf::from(val("--out")?)),
            "--out-dir" => o.out_dir = Some(PathBuf::from(val("--out-dir")?)),
            "--json" => o.json = Some(PathBuf::from(val("--json")?)),
            "--preset" => o.preset = Some(val("--preset")?),
            "--preset-file" => o.preset_file = Some(PathBuf::from(val("--preset-file")?)),
            "--suggest-config" => o.suggest_cfg = Some(PathBuf::from(val("--suggest-config")?)),
            "--save-preset" => o.save_preset = Some(PathBuf::from(val("--save-preset")?)),
            "--auto" => o.auto = true,
            "--bypass" => o.bypass = true,
            "--no-loudness-match" => o.no_match = true,
            "--overwrite" => o.overwrite = true,
            "--stems-model" => o.stems_model = Some(PathBuf::from(val("--stems-model")?)),
            k @ ("--stem-gain" | "--stem-fx" | "--stem-mute" | "--stem-solo") => {
                let v = val(k)?;
                let (name, num) = match v.split_once('=') {
                    Some((n, x)) => (n.to_string(), x.parse::<f32>().map_err(|_| Fail(2, format!("bad number in {k} {v}")))?),
                    None => (v.clone(), 0.0),
                };
                if matches!(k, "--stem-gain" | "--stem-fx") && !v.contains('=') {
                    return fail(2, format!("{k} needs name=value"));
                }
                o.stem_edits.push((k.trim_start_matches("--stem-").to_string(), name, num));
            }
            "--model" => o.model = Some(PathBuf::from(val("--model")?)),
            "--ai-model" => o.ai_model = Some(PathBuf::from(val("--ai-model")?)),
            "--ai-provider" => o.ai_provider = Some(val("--ai-provider")?),
            "--no-ai-cache" => o.no_ai_cache = true,
            "--maximizer" => {
                let v = val("--maximizer")?;
                o.maximizer = Some(v.parse().map_err(|_| Fail(2, format!("bad --maximizer '{v}'")))?);
            }
            "--intensity" => {
                let v = val("--intensity")?;
                o.intensity = Some(v.parse().map_err(|_| Fail(2, format!("bad --intensity '{v}'")))?);
            }
            "--reference" => o.reference = Some(PathBuf::from(val("--reference")?)),
            "--bass-mono" => {
                let v = val("--bass-mono")?;
                o.bass_mono = Some(
                    v.parse()
                        .map_err(|_| Fail(2, format!("bad --bass-mono '{v}'")))?,
                );
            }
            "--target-lufs" => o.target_lufs = Some(val("--target-lufs")?),
            "--ceiling" => {
                let v = val("--ceiling")?;
                o.ceiling = Some(
                    v.parse()
                        .map_err(|_| Fail(2, format!("bad --ceiling '{v}'")))?,
                );
            }
            "--format" => {
                let v = val("--format")?;
                o.format = Some(
                    OutFormat::parse(&v).ok_or_else(|| Fail(2, format!("unknown format '{v}'")))?,
                );
            }
            "--dither-seed" => {
                let v = val("--dither-seed")?;
                o.seed = v
                    .parse()
                    .map_err(|_| Fail(2, format!("bad --dither-seed '{v}'")))?;
            }
            other => {
                if let Some(i) = MODULES.iter().position(|m| other == format!("--{m}")) {
                    let v = val(other)?;
                    let x: f32 = v
                        .parse()
                        .map_err(|_| Fail(2, format!("bad value '{v}' for {other}")))?;
                    if !x.is_finite() || !(0.0..=100.0).contains(&x) {
                        return fail(2, format!("{other} must be within 0..100"));
                    }
                    o.amounts[i] = Some(x);
                } else {
                    return fail(2, format!("unknown option '{other}'"));
                }
            }
        }
    }
    Ok(o)
}

fn load(o: &Opts) -> Result<restore_core::AudioBuffer, Fail> {
    let d = decode_file_ex(&o.input, &DecodeLimits::default()).map_err(|e| Fail(3, e.to_string()))?;
    if let Some(r) = d.original_rate {
        eprintln!("note: {r} Hz is not a native rate; converted to 48000 Hz");
    }
    Ok(d.buf)
}

fn write_json(path: &PathBuf, v: &serde_json::Value) -> Result<(), Fail> {
    std::fs::write(path, serde_json::to_string_pretty(v).unwrap_or_default())
        .map_err(|e| Fail(5, format!("cannot write {}: {e}", path.display())))
}

fn run(args: &[String]) -> Result<(), Fail> {
    match args.first().map(|s| s.as_str()) {
        Some("analyze") => cmd_analyze(&parse(&args[1..])?),
        Some("process") => cmd_process(&parse(&args[1..])?),
        Some("batch") => cmd_batch(&parse(&args[1..])?),
        Some("separate") => cmd_separate(&parse(&args[1..])?),
        Some("--help") | Some("-h") | Some("help") => {
            println!("{USAGE}");
            Ok(())
        }
        _ => fail(2, "expected a command: analyze | process"),
    }
}

fn cmd_analyze(o: &Opts) -> Result<(), Fail> {
    let buf = load(o)?;
    let a = analyze(&buf);
    let sug = suggest(&a, &SuggestConfig::default());
    println!(
        "{} Hz, {} ch, {:.1} s (active {:.1} s)\nLUFS-I {}  LRA {}  TP {:.1} dBTP  peak {:.1} dBFS\ncutoff: {}\nclipping: longest run {} samples",
        a.sample_rate,
        a.channels,
        a.duration_s,
        a.active_s,
        a.loudness.integrated_lufs.map_or("n/a".into(), |v| format!("{v:.1}")),
        a.loudness.lra.map_or("n/a".into(), |v| format!("{v:.1}")),
        a.loudness.true_peak_dbtp,
        a.loudness.sample_peak_db,
        a.cutoff.map_or("none detected".into(), |c| format!("{:.1} kHz ({:.0}% of frames)", c.hz / 1000.0, c.confidence * 100.0)),
        a.clip_run_max,
    );
    println!(
        "\nsuggestion (confidence {:.0}%, unvalidated thresholds):",
        sug.confidence * 100.0
    );
    for r in &sug.reasons {
        println!("  {r}");
    }
    for w in &a.warnings {
        println!("warning: {w}");
    }
    if let Some(p) = &o.json {
        write_json(p, &json!({ "analysis": a, "suggestion": sug }))?;
    }
    Ok(())
}

fn cmd_batch(o: &Opts) -> Result<(), Fail> {
    let out_dir = o.out_dir.clone().ok_or_else(|| Fail(2, "--out-dir is required for batch".into()))?;
    if !o.input.is_dir() {
        return fail(2, format!("not a folder: {}", o.input.display()));
    }
    std::fs::create_dir_all(&out_dir).map_err(|e| Fail(5, format!("cannot create {}: {e}", out_dir.display())))?;
    let mut files: Vec<PathBuf> = std::fs::read_dir(&o.input)
        .map_err(|e| Fail(3, format!("cannot read {}: {e}", o.input.display())))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && p.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "wav" | "flac" | "mp3")))
        .collect();
    files.sort();
    if files.is_empty() {
        return fail(3, "no .wav / .flac / .mp3 files in the folder");
    }
    let ext = o.format.map(|f| f.extension()).unwrap_or("wav");
    let (mut ok, mut failed) = (0usize, 0usize);
    let mut first_code = 0u8;
    for (i, f) in files.iter().enumerate() {
        let stem = f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let mut one = o.clone();
        one.input = f.clone();
        one.out = Some(out_dir.join(format!("{stem}_restored.{ext}")));
        one.json = None;
        println!("[{}/{}] {}", i + 1, files.len(), f.display());
        match cmd_process(&one) {
            Ok(()) => ok += 1,
            Err(Fail(code, msg)) => {
                eprintln!("  failed: {msg}");
                failed += 1;
                if first_code == 0 {
                    first_code = code;
                }
            }
        }
    }
    println!("batch done: {ok} succeeded, {failed} failed");
    if failed > 0 { Err(Fail(first_code, format!("{failed} file(s) failed"))) } else { Ok(()) }
}

fn cmd_process(o: &Opts) -> Result<(), Fail> {
    let out = o
        .out
        .clone()
        .ok_or_else(|| Fail(2, "--out is required".into()))?;
    if out.exists() && !o.overwrite {
        return fail(
            5,
            format!("output exists (use --overwrite): {}", out.display()),
        );
    }
    if let (Ok(a), Ok(b)) = (out.canonicalize(), o.input.canonicalize()) {
        if a == b {
            return fail(2, "output must differ from the input file");
        }
    }

    // Settings: preset -> auto -> explicit flags.
    let mut params: Params = if let Some(pf) = &o.preset_file {
        let s = std::fs::read_to_string(pf)
            .map_err(|e| Fail(2, format!("cannot read {}: {e}", pf.display())))?;
        PresetFile::from_json(&s).map_err(|e| Fail(2, e.to_string()))?
    } else {
        let name = o.preset.as_deref().unwrap_or("neutral");
        Preset::parse(name)
            .ok_or_else(|| Fail(2, format!("unknown preset '{name}'")))?
            .params()
    };
    let t0 = Instant::now();
    let buf = load(o)?;
    let t_decode = t0.elapsed();

    let mut auto_info = None;
    if o.auto {
        let cfg = match &o.suggest_cfg {
            Some(p) => {
                let s = std::fs::read_to_string(p)
                    .map_err(|e| Fail(2, format!("cannot read {}: {e}", p.display())))?;
                serde_json::from_str(&s).map_err(|e| Fail(2, format!("bad suggest config: {e}")))?
            }
            None => SuggestConfig::default(),
        };
        let a = analyze(&buf);
        let s = match &o.reference {
            Some(rp) => {
                let rb = decode_file(rp, &DecodeLimits::default()).map_err(|e| Fail(3, format!("reference: {e}")))?;
                suggest_with_reference(&a, &analyze(&rb), &cfg)
            }
            None => suggest(&a, &cfg),
        };
        if s.applicable {
            params.amounts = s.amounts;
        } else {
            eprintln!("note: Auto skipped: {}", s.reasons.join("; "));
        }
        auto_info = Some(
            json!({ "applied": s.applicable, "confidence": s.confidence, "reasons": s.reasons }),
        );
        for r in &s.reasons {
            println!("auto  {r}");
        }
    }
    let a = &mut params.amounts;
    for (i, v) in o.amounts.iter().enumerate() {
        if let Some(x) = v {
            match i {
                0 => a.clarity = *x,
                1 => a.density = *x,
                2 => a.air = *x,
                3 => a.depth = *x,
                4 => a.punch = *x,
                _ => a.texture = *x,
            }
        }
    }
    if o.bypass {
        params.amounts = restore_core::Amounts::ZERO;
    }
    if let Some(c) = o.ceiling {
        if !(-3.0..=-0.3).contains(&c) {
            return fail(2, "--ceiling must be within -3.0..-0.3");
        }
        params.output.ceiling_dbtp = c;
    }
    match o.target_lufs.as_deref() {
        None | Some("source") => params.output.target_lufs = None,
        Some(v) => {
            let t: f32 = v
                .parse()
                .map_err(|_| Fail(2, format!("bad --target-lufs '{v}'")))?;
            params.output.target_lufs = Some(t);
        }
    }
    if let Some(m) = o.maximizer {
        params.output.maximizer_lufs = Some(m);
    }
    if o.no_match {
        params.output.loudness_match = false;
    }
    let params = params.validated();
    if let Some(p) = &o.save_preset {
        std::fs::write(p, PresetFile::from_params("custom", &params).to_json())
            .map_err(|e| Fail(5, format!("cannot write preset: {e}")))?;
    }

    let mut adv = Advanced::default();
    if let Some(i) = o.intensity {
        adv.intensity = i.clamp(0.0, 3.0);
    }
    if let Some(h) = o.bass_mono {
        adv.bass_mono_hz = h.clamp(0.0, 300.0);
    }
    let t1 = Instant::now();
    let mut ai_notes: Vec<String> = Vec::new();
    let mut ctx: Option<restore_dsp::Context> = None;
    if o.ai_model.is_some() {
        if !(params.enabled.air && params.amounts.air > 0.0) {
            ai_notes.push("AI model ignored: the Air module is off (Amount 0)".into());
        } else {
            let cutoff = analyze(&buf).cutoff.map(|c| c.hz);
            match run_ai(o, &buf, cutoff) {
                Ok((delta, notes)) => {
                    ai_notes.extend(notes);
                    ctx = Some(restore_dsp::Context { cutoff_hz: cutoff, ai_delta: Some(delta) });
                }
                Err(Fail(2, m)) => return fail(2, m),
                // Spec 16.2: a failed or rejected AI result is discarded and the normal DSP continues.
                Err(Fail(_, m)) => ai_notes.push(format!("AI regeneration failed, continuing with the normal DSP: {m}")),
            }
        }
    }
    for n in &ai_notes {
        println!("ai    {n}");
    }
    let (result, mut rep) = if o.stems_model.is_some() {
        match run_stem_render(o, &buf, &params, &adv, ctx.clone()) {
            Ok(r) => r,
            Err(Fail(c, m)) => return Err(Fail(c, m)),
        }
    } else {
        render(&buf, &params, &adv, ctx)
    };
    rep.warnings.extend(ai_notes.iter().filter(|n| n.contains("failed")).cloned());
    let t_proc = t1.elapsed();

    let fmt_out = o.format.unwrap_or_else(|| OutFormat::parse(out.extension().and_then(|e| e.to_str()).unwrap_or("")).unwrap_or(OutFormat::Wav(WavFormat::Pcm24)));
    write_audio(&out, &result, fmt_out, o.overwrite, o.seed).map_err(|e| match e {
        IoError::Exists(_) | IoError::Export(_) => Fail(5, e.to_string()),
        other => Fail(5, other.to_string()),
    })?;

    let fmt = |v: Option<f64>| v.map_or("n/a".to_string(), |x| format!("{x:.1}"));
    println!(
        "wrote {}\n  LUFS in {} -> out {} (trim {:+.1} dB)  true peak {:.2} dBTP  limiter max {:.1} dB\n  decode {:.2}s  process {:.2}s",
        out.display(),
        fmt(rep.source_lufs),
        fmt(rep.output_lufs),
        rep.trim_db,
        rep.true_peak_dbtp,
        rep.limiter.max_reduction_db,
        t_decode.as_secs_f64(),
        t_proc.as_secs_f64(),
    );
    for w in &rep.warnings {
        println!("warning: {w}");
    }
    if let Some(p) = &o.json {
        let am = params.amounts;
        write_json(
            p,
            &json!({
                "input": { "path": o.input.display().to_string(), "sample_rate": buf.sample_rate, "channels": buf.num_channels(), "frames": buf.frames() },
                "output": { "path": out.display().to_string(), "format": fmt_out.label() },
                "settings": { "amounts": {"clarity": am.clarity, "density": am.density, "air": am.air, "depth": am.depth, "punch": am.punch, "texture": am.texture},
                              "ceiling_dbtp": params.output.ceiling_dbtp, "bypass": rep.bypass, "auto": auto_info },
                "result": {
                    "source_lufs": rep.source_lufs, "pre_limiter_lufs": rep.pre_limiter_lufs, "output_lufs": rep.output_lufs,
                    "trim_db": rep.trim_db, "true_peak_dbtp": rep.true_peak_dbtp,
                    "limiter_max_reduction_db": rep.limiter.max_reduction_db, "limiter_mean_reduction_db": rep.limiter.mean_reduction_db,
                    "cutoff_hz": rep.cutoff_hz, "nan_replaced": rep.nan_replaced,
                },
                "timing_s": { "decode": t_decode.as_secs_f64(), "process": t_proc.as_secs_f64() },
                "ai": { "model": o.ai_model.as_ref().map(|p| p.display().to_string()), "used": rep.ai_used, "notes": ai_notes },
                "warnings": rep.warnings,
            }),
        )?;
    }
    Ok(())
}

#[cfg(feature = "ai")]
fn run_ai(o: &Opts, buf: &restore_core::AudioBuffer, cutoff: Option<f32>) -> Result<(std::sync::Arc<restore_core::AudioBuffer>, Vec<String>), Fail> {
    use restore_ai::ort_backend::{OrtModel, Provider};
    use restore_ai::{cache, generate_delta, Manifest};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    let mp = o.ai_model.as_ref().expect("checked by caller");
    let (m, model_path) = Manifest::load(mp).map_err(|e| Fail(2, format!("AI model: {e}")))?;
    let provider = match o.ai_provider.as_deref() {
        None => Provider::Auto,
        Some(p) => Provider::parse(p).ok_or_else(|| Fail(2, format!("unknown --ai-provider '{p}' (auto | cpu | directml | cuda; default auto)")))?,
    };
    let fc = cutoff.map_or(m.default_fc_hz, |c| c.clamp(8_000.0, 12_000.0)).min(0.45 * m.sample_rate.min(buf.sample_rate) as f32);
    let key = cache::key(buf, &m, fc);
    let mut notes = Vec::new();
    if !o.no_ai_cache {
        if let Some(d) = cache::load(&key) {
            if d.frames() == buf.frames() && d.sample_rate == buf.sample_rate && d.num_channels() == buf.num_channels() {
                notes.push("generated delta taken from the cache".to_string());
                return Ok((Arc::new(d), notes));
            }
        }
    }
    let (mut model, fallback) = OrtModel::load(&model_path, &m, provider).map_err(|e| Fail(4, e.to_string()))?;
    if let Some(n) = fallback {
        notes.push(n);
    }
    let started = Instant::now();
    let cancel = AtomicBool::new(false);
    let (delta, st) = generate_delta(buf, &mut model, &m, cutoff, &cancel, &|p| eprint!("\rAI inference {:>3.0}%", p * 100.0))
        .map_err(|e| Fail(4, e.to_string()))?;
    eprintln!();
    notes.push(format!(
        "{} on {}: {} chunks ({} silent), delta from {:.0} Hz, {:+.1} dB re source, {:.1} s",
        m.model_id,
        model.provider.name(),
        st.chunks,
        st.chunks_skipped_silent,
        st.fc_hz,
        st.delta_vs_source_db,
        started.elapsed().as_secs_f64()
    ));
    if !o.no_ai_cache {
        let _ = cache::store(&key, &delta);
    }
    Ok((Arc::new(delta), notes))
}

#[cfg(not(feature = "ai"))]
fn run_ai(_: &Opts, _: &restore_core::AudioBuffer, _: Option<f32>) -> Result<(std::sync::Arc<restore_core::AudioBuffer>, Vec<String>), Fail> {
    fail(2, "this build has no AI support (build with: cargo build --release -p restore-cli --features ai)")
}

#[cfg(feature = "ai")]
fn cmd_separate(o: &Opts) -> Result<(), Fail> {
    use restore_ai::ort_backend::{AnyStem, Provider};
    use restore_ai::{separate, StemManifest};
    use std::sync::atomic::AtomicBool;

    let mp = o.model.as_ref().ok_or_else(|| Fail(2, "--model <stems.manifest.json> is required".into()))?;
    let dir = o.out_dir.clone().ok_or_else(|| Fail(2, "--out-dir is required".into()))?;
    let (m, model_path) = StemManifest::load(mp).map_err(|e| Fail(2, format!("stem model: {e}")))?;
    let provider = match o.ai_provider.as_deref() {
        None => Provider::Auto,
        Some(p) => Provider::parse(p).ok_or_else(|| Fail(2, format!("unknown --ai-provider '{p}'")))?,
    };
    let buf = load(o)?;
    std::fs::create_dir_all(&dir).map_err(|e| Fail(5, format!("cannot create {}: {e}", dir.display())))?;
    let (mut model, fallback) = AnyStem::load(&model_path, &m, provider).map_err(|e| Fail(4, e.to_string()))?;
    if let Some(n) = fallback {
        println!("note: {n}");
    }
    let t = Instant::now();
    let stems = separate(&buf, &mut model, &m, &AtomicBool::new(false), &|p| eprint!("\rseparating {:>3.0}%", p * 100.0)).map_err(|e| Fail(4, e.to_string()))?;
    eprintln!();
    let fmt = o.format.unwrap_or(OutFormat::Wav(WavFormat::Pcm24));
    let stem_of = |p: &std::path::Path| p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let base = stem_of(&o.input);
    for (name, b) in stems.names.iter().zip(&stems.buffers) {
        let out = dir.join(format!("{base}_{name}.{}", fmt.extension()));
        write_audio(&out, b, fmt, o.overwrite, o.seed).map_err(|e| Fail(5, e.to_string()))?;
        println!("wrote {}", out.display());
    }
    // How far the stems are from adding up to the mix (dB re mix RMS).
    let (mut d, mut s) = (0.0f64, 0.0f64);
    for c in 0..buf.num_channels() {
        for i in 0..buf.frames() {
            let sum: f32 = stems.buffers.iter().map(|b| b.channels[c][i]).sum();
            d += ((buf.channels[c][i] - sum) as f64).powi(2);
            s += (buf.channels[c][i] as f64).powi(2);
        }
    }
    println!("{} on {}: {:.1} s for {:.1} s of audio; stems sum to the mix within {:.1} dB", m.model_id, model.provider.name(), t.elapsed().as_secs_f64(), buf.duration_secs(), 10.0 * ((d + 1e-18) / (s + 1e-18)).log10());
    Ok(())
}

#[cfg(not(feature = "ai"))]
fn cmd_separate(_: &Opts) -> Result<(), Fail> {
    fail(2, "this build has no AI support (build with: cargo build --release -p restore-cli --features ai)")
}

#[cfg(feature = "ai")]
fn run_stem_render(
    o: &Opts,
    buf: &restore_core::AudioBuffer,
    params: &Params,
    adv: &Advanced,
    ctx: Option<restore_dsp::Context>,
) -> Result<(restore_core::AudioBuffer, restore_engine::RenderReport), Fail> {
    use restore_ai::ort_backend::{AnyStem, Provider};
    use restore_ai::{cache, separate, StemManifest};
    use restore_engine::{StemControl, StemMix};
    use std::sync::atomic::AtomicBool;

    let mp = o.stems_model.as_ref().expect("checked by caller");
    let (m, model_path) = StemManifest::load(mp).map_err(|e| Fail(2, format!("stem model: {e}")))?;
    let provider = match o.ai_provider.as_deref() {
        None => Provider::Auto,
        Some(p) => Provider::parse(p).ok_or_else(|| Fail(2, format!("unknown --ai-provider '{p}'")))?,
    };
    let key = cache::stems_key(buf, &m);
    let stems = match (!o.no_ai_cache).then(|| cache::load_stems(&key)).flatten() {
        Some(s) if s.buffers.iter().all(|b| b.frames() == buf.frames() && b.num_channels() == buf.num_channels()) => {
            println!("stems taken from the cache");
            s
        }
        _ => {
            let (mut model, note) = AnyStem::load(&model_path, &m, provider).map_err(|e| Fail(4, e.to_string()))?;
            if let Some(n) = note {
                println!("note: {n}");
            }
            let st = separate(buf, &mut model, &m, &AtomicBool::new(false), &|p| eprint!("\rseparating {:>3.0}%", p * 100.0)).map_err(|e| Fail(4, e.to_string()))?;
            eprintln!();
            if !o.no_ai_cache {
                let _ = cache::store_stems(&key, &st);
            }
            st
        }
    };
    let mut ctl = vec![StemControl::default(); stems.names.len()];
    for (kind, name, val) in &o.stem_edits {
        let i = stems.names.iter().position(|n| n == name).ok_or_else(|| Fail(2, format!("unknown stem '{name}' (available: {})", stems.names.join(", "))))?;
        match kind.as_str() {
            "gain" => ctl[i].gain_db = *val,
            "fx" => ctl[i].fx_scale = val.clamp(0.0, 2.0),
            "mute" => ctl[i].mute = true,
            _ => ctl[i].solo = true,
        }
    }
    restore_engine::render_stems_cancellable(buf, &StemMix { stems: &stems.buffers, controls: &ctl }, params, adv, ctx, &AtomicBool::new(false))
        .ok_or_else(|| Fail(130, "cancelled".into()))
}

#[cfg(not(feature = "ai"))]
fn run_stem_render(
    _: &Opts,
    _: &restore_core::AudioBuffer,
    _: &Params,
    _: &Advanced,
    _: Option<restore_dsp::Context>,
) -> Result<(restore_core::AudioBuffer, restore_engine::RenderReport), Fail> {
    fail(2, "this build has no AI support (build with: cargo build --release -p restore-cli --features ai)")
}
