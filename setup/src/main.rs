//! m3AMRS (m3 AI Music Restoration Studio) のインストーラー兼アンインストーラー (アプリ本体と同じ見た目の、自作のもの)。
//!
//! - 1 つの exe に、アプリの全ファイル (payload.zip) を埋め込んである
//! - 普通に起動 → インストーラー / `Uninstall.exe` として (または --uninstall で) 起動 → アンインストーラー
//! - 既定は管理者権限なし (%LOCALAPPDATA%\Programs\m3AMRS)。「このPCの全員」を選ぶと、許可の画面を出して Program Files へ
//! - 試験用: --silent (画面なし) / --dir <場所> / --no-desktop / --remove-data / --global / --lang ja|en
#![windows_subsystem = "windows"]

use macroquad::prelude::*;
use std::io::{Cursor, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

const NAME: &str = "m3AMRS";
const PUBLISHER: &str = "mashiro3";
const EXE: &str = "m3amrs.exe";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const NO_WINDOW: u32 = 0x0800_0000;

/// 「アプリと機能」の登録先。自分だけ = HKCU / このPCの全員 = HKLM
fn uninst_key(global: bool) -> String {
    format!(r"{}\Software\Microsoft\Windows\CurrentVersion\Uninstall\m3AMRS", if global { "HKLM" } else { "HKCU" })
}

static PAYLOAD: &[u8] = include_bytes!("../payload.zip");
static FONT_RG: &[u8] = include_bytes!("../fonts/LINESeedJP_TTF_Rg.ttf");
static FONT_BD: &[u8] = include_bytes!("../fonts/LINESeedJP_TTF_Bd.ttf");
static MASCOT: &[u8] = include_bytes!("../../dev/assets/chibi_n.png");
static ICON_PNG: &[u8] = include_bytes!("../../dev/assets/icon.png");
static TERMS_JA: &str = include_str!("../terms/ja.txt");

// ---------------------------------------------------------------------------------------------
// 言語 (本体と同じ 8 言語。文字列は i18n.rs)

mod i18n;
use i18n::{LANGS, Lang, fill, tr};

macro_rules! tf {
    ($l:expr, $ja:literal, $en:literal $(, $a:expr)*) => {
        fill(tr($l, $ja, $en), &[$(format!("{}", $a)),*])
    };
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetUserDefaultUILanguage() -> u16;
}

fn system_lang() -> Lang {
    // 日本語のみ対応
    if true {
        return Lang::Ja;
    }
    let id = unsafe { GetUserDefaultUILanguage() };
    // 繁体字: 台湾 0x0404 / 香港 0x0c04 / マカオ 0x1404 / 中立 0x7c04
    if matches!(id, 0x0404 | 0x0c04 | 0x1404 | 0x7c04) {
        return Lang::Tw;
    }
    // 下位 10 ビットが言語
    match id & 0x3ff {
        0x11 => Lang::Ja,
        0x04 => Lang::Zh,
        0x12 => Lang::Ko,
        0x07 => Lang::De,
        0x0c => Lang::Fr,
        0x10 => Lang::It,
        0x0a => Lang::Es,
        _ => Lang::En,
    }
}

// ---------------------------------------------------------------------------------------------
// 配色 (アプリの既定テーマと同じ: ライト / ダーク)

#[derive(Clone, Copy)]
struct Theme {
    dark: bool,
    bg: Color,
    bg2: Color,
    surface: Color,
    border: Color,
    accent: Color,
    accent_fg: Color,
    text: Color,
    muted: Color,
    ok: Color,
    err: Color,
}

fn hex(c: u32, a: f32) -> Color {
    Color::new(((c >> 16) & 255) as f32 / 255.0, ((c >> 8) & 255) as f32 / 255.0, (c & 255) as f32 / 255.0, a)
}

fn alpha(c: Color, a: f32) -> Color {
    Color::new(c.r, c.g, c.b, c.a * a)
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    Color::new(a.r + (b.r - a.r) * t, a.g + (b.g - a.g) * t, a.b + (b.b - a.b) * t, a.a + (b.a - a.a) * t)
}

impl Theme {
    fn light() -> Self {
        Theme {
            dark: false,
            bg: hex(0xFFF7FB, 1.0),
            bg2: hex(0xF5ECFF, 1.0),
            surface: hex(0xFCEBF5, 1.0),
            border: hex(0xEBD9EE, 1.0),
            accent: hex(0xE0509E, 1.0),
            accent_fg: WHITE,
            text: hex(0x2B1A33, 1.0),
            muted: hex(0x84738C, 1.0),
            ok: hex(0x237A35, 1.0),
            err: hex(0xD6336C, 1.0),
        }
    }
    fn dark() -> Self {
        Theme {
            dark: true,
            bg: hex(0x150E1A, 1.0),
            bg2: hex(0x1B1126, 1.0),
            surface: hex(0x1E1526, 1.0),
            border: hex(0x33263F, 1.0),
            accent: hex(0xF06BB8, 1.0),
            accent_fg: hex(0x2A0F1E, 1.0),
            text: hex(0xF6ECF8, 1.0),
            muted: hex(0xA897B4, 1.0),
            ok: hex(0x69DB7C, 1.0),
            err: hex(0xF783AC, 1.0),
        }
    }
}

/// Windows の「アプリのモード」がダークか
fn system_dark() -> bool {
    let out = hidden(Command::new("reg").args(["query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "/v", "AppsUseLightTheme"])).output();
    match out {
        Ok(o) => String::from_utf8_lossy(&o.stdout).lines().any(|l| l.contains("AppsUseLightTheme") && l.trim_end().ends_with("0x0")),
        Err(_) => false,
    }
}

// ---------------------------------------------------------------------------------------------
// 仕事 (インストール / アンインストール)。画面とは別のスレッドで動かす

#[derive(Default)]
struct Progress {
    /// 0..=1000
    pct: AtomicU32,
    done: AtomicBool,
    err: Mutex<Option<String>>,
    label: Mutex<String>,
    /// 管理者権限の別プロセスから、進み具合を伝えるためのファイル
    file: Mutex<Option<PathBuf>>,
}

impl Progress {
    fn set(&self, pct: f32, label: &str) {
        self.pct.store((pct.clamp(0.0, 1.0) * 1000.0) as u32, Ordering::Relaxed);
        *self.label.lock().unwrap() = label.to_string();
        if let Some(f) = self.file.lock().unwrap().as_ref() {
            let _ = std::fs::write(f, format!("{}\n{}", (pct.clamp(0.0, 1.0) * 1000.0) as u32, label));
        }
    }
}

/// パスの区切りを、Windows の \ にそろえる (cmd などが、/ をオプションと読み違えないように)
fn norm(p: &Path) -> PathBuf {
    PathBuf::from(p.to_string_lossy().replace('/', "\\"))
}

fn default_dir() -> PathBuf {
    PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_else(|_| "C:\\".into())).join("Programs").join("mashiro3").join(NAME)
}

fn global_default_dir() -> PathBuf {
    PathBuf::from(std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into())).join("mashiro3").join(NAME)
}

fn hidden(cmd: &mut Command) -> &mut Command {
    cmd.creation_flags(NO_WINDOW)
}

/// 作業の記録 (%TEMP%\m3amrs-setup.log)。止まったときの原因調べ用
fn log(msg: &str) {
    let f = std::env::temp_dir().join("m3amrs-setup.log");
    if let Ok(mut o) = std::fs::OpenOptions::new().create(true).append(true).open(f) {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let _ = writeln!(o, "[{}] pid {} {}", t, std::process::id(), msg);
    }
}

/// 補助の命令を、窓なしで実行して、最大 20 秒待つ (固まっても、全体が止まらないように)。成功したら true
fn run_cmd(cmd: &mut Command, what: &str) -> bool {
    let t0 = std::time::Instant::now();
    let child = hidden(cmd).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn();
    let Ok(mut child) = child else {
        log(&format!("{}: 起動できませんでした", what));
        return false;
    };
    loop {
        match child.try_wait() {
            Ok(Some(s)) => {
                log(&format!("{}: 終了 {:?} ({:.1}s)", what, s.code(), t0.elapsed().as_secs_f32()));
                return s.success();
            }
            Ok(None) => {}
            Err(e) => {
                log(&format!("{}: 待てませんでした {}", what, e));
                return false;
            }
        }
        if t0.elapsed().as_secs() >= 20 {
            let _ = child.kill();
            log(&format!("{}: 20 秒たっても終わらないので止めました", what));
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
}

fn reg_add(global: bool, name: &str, kind: &str, value: &str) -> bool {
    run_cmd(Command::new("reg").args(["add", &uninst_key(global), "/v", name, "/t", kind, "/d", value, "/f"]), &format!("reg add {}", name))
}

/// すでに入っているか (入っていれば、その場所と、全員向けか)
fn installed() -> Option<(PathBuf, bool)> {
    for global in [false, true] {
        let Ok(out) = hidden(Command::new("reg").args(["query", &uninst_key(global), "/v", "InstallLocation"])).output() else { continue };
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        let Some(line) = text.lines().find(|l| l.contains("InstallLocation")) else { continue };
        let Some(v) = line.split("REG_SZ").nth(1) else { continue };
        let p = PathBuf::from(v.trim());
        if p.join(EXE).is_file() {
            return Some((p, global));
        }
    }
    None
}

/// 管理者権限で、このインストーラーを別プロセスとして実行して、終わるまで待つ (Windows の許可の画面が出る)。
/// 進み具合は、ファイル経由で受け取る。許可されなかったときなどは Err
fn run_elevated(args: &str, p: &Progress, l: Lang) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let pf = std::env::temp_dir().join(format!("m3amrs-setup-{}.progress", std::process::id()));
    let _ = std::fs::remove_file(&pf);
    let full_args = format!("{} --progress-file \"{}\"", args, pf.display());
    let script = "try { $p = Start-Process -FilePath $env:KP_EXE -ArgumentList $env:KP_ARGS -Verb RunAs -PassThru -ErrorAction Stop; $p.WaitForExit(); exit $p.ExitCode } catch { Add-Content $env:KP_LOG (\"powershell: \" + $_.Exception.Message); exit 1223 }";
    let mut c = Command::new("powershell");
    c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script]).env("KP_EXE", &exe).env("KP_ARGS", &full_args).env("KP_LOG", std::env::temp_dir().join("m3amrs-setup.log"));
    log(&format!("管理者権限で起動: {}", full_args));
    let mut child = hidden(&mut c).spawn().map_err(|e| tf!(l, "管理者として起動できませんでした: {}", "Could not start with administrator rights: {}", e))?;
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break s;
        }
        if let Ok(t) = std::fs::read_to_string(&pf) {
            let mut it = t.splitn(2, '\n');
            if let (Some(n), Some(label)) = (it.next().and_then(|n| n.trim().parse::<f32>().ok()), it.next()) {
                p.pct.store(n as u32, Ordering::Relaxed);
                *p.label.lock().unwrap() = label.to_string();
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(80));
    };
    let _ = std::fs::remove_file(&pf);
    log(&format!("管理者権限の作業が終わりました: {:?}", status.code()));
    match status.code() {
        Some(0) => {
            // 作業用のプロセスは、最後の「完了」を書いてすぐ終わるので、こちらで 100% にする
            p.pct.store(1000, Ordering::Relaxed);
            *p.label.lock().unwrap() = tr(l, "完了", "Done").to_string();
            Ok(())
        }
        Some(1223) => Err(tr(l, "管理者権限の許可が、キャンセルされました。「このPCの全員」を使うには、許可が必要です。", "The administrator permission was cancelled. It is required to install for all users.").into()),
        c => Err(tf!(l, "管理者権限での作業に失敗しました (コード {})。", "The administrator task failed (code {}).", c.map(|x| x.to_string()).unwrap_or_else(|| "?".into()))),
    }
}

fn powershell(script: &str, envs: &[(&str, String)]) {
    let mut c = Command::new("powershell");
    c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script]);
    for (k, v) in envs {
        c.env(k, v);
    }
    run_cmd(&mut c, "powershell");
}

/// zip の中の名前を、安全な相対パスに直す (.. や絶対パス、ドライブ指定は受け付けない)
fn safe_rel(name: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for part in name.replace('\\', "/").split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.contains(':') {
            return None;
        }
        out.push(part);
    }
    if out.as_os_str().is_empty() { None } else { Some(out) }
}

/// 埋め込んだファイルの一覧 (フォルダは含まない)
fn payload_files() -> Vec<PathBuf> {
    let Ok(mut z) = zip::ZipArchive::new(Cursor::new(PAYLOAD)) else { return Vec::new() };
    let mut v = Vec::new();
    for i in 0..z.len() {
        let Ok(f) = z.by_index(i) else { continue };
        if f.is_dir() {
            continue;
        }
        if let Ok(n) = f.name() {
            if let Some(r) = safe_rel(&n) {
                v.push(r);
            }
        }
    }
    v
}

/// 「既定のアプリ」の候補への登録 / 解除 (アプリ自身に頼む。いまのユーザーで実行する必要があるので、画面の側から呼ぶ)
/// 既定のブラウザで URL を開く
fn open_url(url: &str) {
    let _ = hidden(Command::new("cmd").raw_arg(format!("/C start \"\" \"{}\"", url))).spawn();
}

/// Windows の「既定のアプリ」の設定画面を開く (explorer に渡すと、書類フォルダが開いてしまうので、シェルの start を使う)
fn open_default_apps() {
    let _ = hidden(Command::new("cmd").raw_arg("/C start \"\" \"ms-settings:defaultapps?registeredAppUser=m3AMRS\"")).spawn();
}

fn register_types(_dir: &Path, _on: bool) {
    return; // m3AMRS はファイルの関連付けをしない
    #[allow(unreachable_code)]
    let (dir, on) = (_dir, _on);
    let exe = norm(dir).join(EXE);
    if exe.is_file() {
        run_cmd(Command::new(&exe).arg(if on { "--register" } else { "--unregister" }), "m3AMRS --register/--unregister");
    }
}

fn do_install(dir: &Path, desktop: bool, global: bool, l: Lang, p: &Progress) -> Result<(), String> {
    log(&format!("インストール開始: {} (全員向け: {})", dir.display(), global));
    let dir = &norm(dir);
    let dir = dir.as_path();
    p.set(0.0, tr(l, "準備しています", "Getting ready"));
    std::fs::create_dir_all(dir).map_err(|e| tf!(l, "フォルダを作れませんでした: {}", "Could not create the folder: {}", e))?;
    let mut z = zip::ZipArchive::new(Cursor::new(PAYLOAD)).map_err(|e| tf!(l, "インストーラーが壊れています: {}", "The installer is damaged: {}", e))?;
    let total: u64 = (0..z.len()).filter_map(|i| z.by_index(i).ok().map(|f| f.size())).sum::<u64>().max(1);
    let mut done: u64 = 0;
    for i in 0..z.len() {
        let mut f = z.by_index(i).map_err(|e| e.to_string())?;
        if f.is_dir() {
            continue;
        }
        let Some(rel) = f.name().ok().and_then(|n| safe_rel(&n)) else { continue };
        let fname = rel.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        p.set(done as f32 / total as f32 * 0.9, &tf!(l, "{} を書き出しています", "Writing {}", fname));
        let target = dir.join(&rel);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| tf!(l, "フォルダを作れませんでした: {}", "Could not create the folder: {}", e))?;
        }
        let tmp = target.with_file_name(format!("{}.part", fname));
        {
            let mut out = std::fs::File::create(&tmp).map_err(|e| tf!(l, "{} を書けませんでした: {}", "Could not write {}: {}", fname, e))?;
            let mut buf = vec![0u8; 256 * 1024];
            loop {
                let n = f.read(&mut buf).map_err(|e| e.to_string())?;
                if n == 0 {
                    break;
                }
                out.write_all(&buf[..n]).map_err(|e| tf!(l, "{} を書けませんでした: {}", "Could not write {}: {}", fname, e))?;
                done += n as u64;
                p.set(done as f32 / total as f32 * 0.9, &tf!(l, "{} を書き出しています", "Writing {}", fname));
            }
        }
        if std::fs::rename(&tmp, &target).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return Err(tf!(l, "{} を置き換えられませんでした。m3AMRS を終了してから、もう一度お試しください。", "Could not replace {}. Quit m3AMRS and try again.", fname));
        }
    }
    p.set(0.92, tr(l, "仕上げをしています", "Finishing up"));
    // アンインストーラー (このインストーラー自身のコピー)
    if let Ok(me) = std::env::current_exe() {
        let un = dir.join("Uninstall.exe");
        if me != un {
            let _ = std::fs::copy(&me, &un);
        }
    }
    // ショートカット (スタートメニューと、お好みでデスクトップ)
    let script = r#"
$ws = New-Object -ComObject WScript.Shell
$dir = $env:KP_DIR
$all = $env:KP_GLOBAL -eq '1'
$prog = Join-Path ([Environment]::GetFolderPath($(if ($all) { 'CommonPrograms' } else { 'Programs' }))) $env:KP_NAME
New-Item -ItemType Directory -Force $prog | Out-Null
$s = $ws.CreateShortcut((Join-Path $prog ($env:KP_NAME + '.lnk')))
$s.TargetPath = Join-Path $dir 'm3amrs.exe'; $s.WorkingDirectory = $dir; $s.IconLocation = (Join-Path $dir 'm3amrs.exe') + ',0'; $s.Save()
$u = $ws.CreateShortcut((Join-Path $prog ($env:KP_UNINST + '.lnk')))
$u.TargetPath = Join-Path $dir 'Uninstall.exe'; $u.WorkingDirectory = $dir; $u.Save()
$desk = Join-Path ([Environment]::GetFolderPath($(if ($all) { 'CommonDesktopDirectory' } else { 'Desktop' }))) ($env:KP_NAME + '.lnk')
if ($env:KP_DESKTOP -eq '1') {
  $d = $ws.CreateShortcut($desk)
  $d.TargetPath = Join-Path $dir 'm3amrs.exe'; $d.WorkingDirectory = $dir; $d.IconLocation = (Join-Path $dir 'm3amrs.exe') + ',0'; $d.Save()
} elseif (Test-Path $desk) { Remove-Item $desk -Force }
"#;
    powershell(
        script,
        &[
            ("KP_DIR", dir.display().to_string()),
            ("KP_NAME", NAME.to_string()),
            ("KP_UNINST", tr(l, "m3AMRS をアンインストール", "Uninstall m3AMRS").to_string()),
            ("KP_DESKTOP", if desktop { "1" } else { "0" }.to_string()),
            ("KP_GLOBAL", if global { "1" } else { "0" }.to_string()),
        ],
    );
    p.set(0.97, tr(l, "登録しています", "Registering"));
    // 「アプリと機能」に出す
    let kb = dir_size(dir) / 1024;
    if !reg_add(global, "DisplayName", "REG_SZ", "m3 AI Music Restoration Studio (m3AMRS)") {
        return Err(tr(l, "「アプリと機能」への登録に失敗しました。このPCの全員向けには、管理者権限が必要です。", "Could not register in Apps & features. Installing for all users needs administrator rights.").into());
    }
    reg_add(global, "DisplayVersion", "REG_SZ", VERSION);
    reg_add(global, "Publisher", "REG_SZ", PUBLISHER);
    reg_add(global, "DisplayIcon", "REG_SZ", &dir.join(EXE).display().to_string());
    reg_add(global, "InstallLocation", "REG_SZ", &dir.display().to_string());
    reg_add(global, "UninstallString", "REG_SZ", &format!("\"{}\" --uninstall", dir.join("Uninstall.exe").display()));
    reg_add(global, "EstimatedSize", "REG_DWORD", &kb.to_string());
    reg_add(global, "NoModify", "REG_DWORD", "1");
    reg_add(global, "NoRepair", "REG_DWORD", "1");
    refresh_icons();
    p.set(1.0, tr(l, "完了", "Done"));
    log("インストール完了");
    Ok(())
}

fn dir_size(dir: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    rd.flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => dir_size(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

fn do_uninstall(dir: &Path, remove_data: bool, global: bool, l: Lang, p: &Progress) -> Result<(), String> {
    log(&format!("アンインストール開始: {} (全員向け: {})", dir.display(), global));
    let dir = &norm(dir);
    let dir = dir.as_path();
    p.set(0.05, tr(l, "ファイルを削除しています", "Removing files"));
    let names = payload_files();
    let n = names.len().max(1);
    for (i, rel) in names.iter().enumerate() {
        let f = dir.join(rel);
        if f.exists() {
            std::fs::remove_file(&f).map_err(|e| {
                let name = rel.display().to_string();
                tf!(l, "{} を削除できません。m3AMRS を終了してから、もう一度お試しください。({})", "Could not remove {}. Quit m3AMRS and try again. ({})", name, e)
            })?;
        }
        p.set(0.05 + 0.5 * (i + 1) as f32 / n as f32, &tf!(l, "{} を削除しました", "Removed {}", rel.display()));
    }
    // 空になったフォルダを、深いほうから片づける (空でなければ、そのまま残る)
    let mut dirs: Vec<PathBuf> = names.iter().filter_map(|r| r.parent().map(|p| p.to_path_buf())).filter(|p| !p.as_os_str().is_empty()).collect();
    dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    dirs.dedup();
    for d in dirs {
        let mut cur = Some(d);
        while let Some(c) = cur.filter(|c| !c.as_os_str().is_empty()) {
            let _ = std::fs::remove_dir(dir.join(&c));
            cur = c.parent().map(|p| p.to_path_buf());
        }
    }
    p.set(0.6, tr(l, "ショートカットを削除しています", "Removing shortcuts"));
    let script = r#"
$all = $env:KP_GLOBAL -eq '1'
$prog = Join-Path ([Environment]::GetFolderPath($(if ($all) { 'CommonPrograms' } else { 'Programs' }))) $env:KP_NAME
if (Test-Path $prog) { Remove-Item $prog -Recurse -Force }
$desk = Join-Path ([Environment]::GetFolderPath($(if ($all) { 'CommonDesktopDirectory' } else { 'Desktop' }))) ($env:KP_NAME + '.lnk')
if (Test-Path $desk) { Remove-Item $desk -Force }
"#;
    powershell(script, &[("KP_NAME", NAME.to_string()), ("KP_GLOBAL", if global { "1" } else { "0" }.to_string())]);
    p.set(0.75, tr(l, "登録を削除しています", "Removing registration"));
    run_cmd(Command::new("reg").args(["delete", &uninst_key(global), "/f"]), "reg delete");
    p.set(0.85, tr(l, "ユーザーのデータを確認しています", "Checking your data"));
    if !global {
        remove_user_data(remove_data);
    }
    refresh_icons();
    p.set(1.0, tr(l, "完了", "Done"));
    log("アンインストール完了");
    Ok(())
}

/// ユーザーごとのデータの削除: 設定 (%APPDATA%\m3AMRS)
fn remove_user_data(on: bool) {
    if !on {
        return;
    }
    for var in ["APPDATA", "LOCALAPPDATA"] {
        if let Ok(v) = std::env::var(var) {
            let _ = std::fs::remove_dir_all(Path::new(&v).join("m3AMRS"));
        }
    }
}

/// 自分自身 (Uninstall.exe) とフォルダを、終了したあとに消す
fn self_delete(dir: &Path) {
    let dir = &norm(dir);
    let un = dir.join("Uninstall.exe");
    // 自分が終了して、ファイルの鍵が外れるまで、繰り返し消そうとする (最大 60 秒)
    let parent = dir.parent().filter(|p| p.file_name().map(|n| n.to_string_lossy().eq_ignore_ascii_case(PUBLISHER)).unwrap_or(false)).map(|p| format!(" & rmdir \"{}\" >nul 2>&1", p.display())).unwrap_or_default();
    let cmd = format!("for /l %i in (1,1,60) do @if exist \"{u}\" (del /f /q \"{u}\" >nul 2>&1 & ping -n 2 127.0.0.1 >nul) & rmdir \"{d}\" >nul 2>&1{p}", u = un.display(), d = dir.display(), p = parent);
    let _ = hidden(Command::new("cmd").raw_arg(format!("/C \"{}\"", cmd))).spawn();
}

// ---------------------------------------------------------------------------------------------
// 描画の部品 (角丸・ピル・やわらかい影。アプリの rounded_md / rounded_full と同じ)

use std::cell::{Cell, OnceCell};

/// 文字の書体。LINE Seed JP は日本語・英数字・ヨーロッパの言語、簡体字は Noto Sans SC、繁体字は LINE Seed TW、韓国語は LINE Seed KR (本体と同じ割り当て)
#[derive(Clone, Copy, PartialEq)]
enum Face {
    Jp,
    Sc,
    Tw,
    Ko,
}

fn face_of(l: Lang) -> Face {
    match l {
        Lang::Zh => Face::Sc,
        Lang::Tw => Face::Tw,
        Lang::Ko => Face::Ko,
        _ => Face::Jp,
    }
}

/// 埋め込んだ zip の中から、1 ファイルを取り出す (フォントは、アプリのファイルの assets/fonts にあるものを使い回す)
fn payload_bytes(rel: &str) -> Option<Vec<u8>> {
    let mut z = zip::ZipArchive::new(Cursor::new(PAYLOAD)).ok()?;
    for i in 0..z.len() {
        let mut f = z.by_index(i).ok()?;
        if f.is_dir() {
            continue;
        }
        if f.name().ok().and_then(|n| safe_rel(&n)).map(|p| p == Path::new(rel)).unwrap_or(false) {
            let mut v = Vec::with_capacity(f.size() as usize);
            f.read_to_end(&mut v).ok()?;
            return Some(v);
        }
    }
    None
}

struct Ui {
    /// [日本語・簡体・繁体・韓国語 の Rg, Bd]。日本語以外は、使うときに読み込む
    fonts: [OnceCell<Option<Font>>; 8],
    mascot: Texture2D,
    th: Theme,
    lang: Cell<Lang>,
}

impl Ui {
    fn font(&self, face: Face, bold: bool) -> &Font {
        let idx = match face {
            Face::Jp => 0,
            Face::Sc => 2,
            Face::Tw => 4,
            Face::Ko => 6,
        } + bold as usize;
        let f = self.fonts[idx].get_or_init(|| match idx {
            0 => load_ttf_font_from_bytes(FONT_RG).ok(),
            1 => load_ttf_font_from_bytes(FONT_BD).ok(),
            _ => {
                let b = if bold { "Bd" } else { "Rg" };
                let name = match face {
                    Face::Sc => format!("assets/fonts/NotoSansSC-{}.otf", if bold { "Bold" } else { "Regular" }),
                    Face::Tw => format!("assets/fonts/LINESeedTW_OTF_{b}.otf"),
                    _ => format!("assets/fonts/LINESeedKR-{b}.otf"),
                };
                payload_bytes(&name).and_then(|b| load_ttf_font_from_bytes(&b).ok())
            }
        });
        match f {
            Some(f) => f,
            // 読み込めなければ、日本語の書体で代用 (読めない文字は欠けるが、止まらない)
            None => self.fonts[bold as usize].get().and_then(|f| f.as_ref()).expect("font"),
        }
    }
    fn cur(&self) -> Face {
        face_of(self.lang.get())
    }
    fn text(&self, s: &str, x: f32, y: f32, size: f32, c: Color, bold: bool) {
        self.text_face(self.cur(), s, x, y, size, c, bold);
    }
    fn text_face(&self, face: Face, s: &str, x: f32, y: f32, size: f32, c: Color, bold: bool) {
        let dpi = screen_dpi_scale();
        let q = (size * dpi).round().max(1.0) as u16;
        draw_text_ex(s, x, y, TextParams { font: Some(self.font(face, bold)), font_size: q, font_scale: size / q as f32, color: c, ..Default::default() });
    }
    fn width(&self, s: &str, size: f32, bold: bool) -> f32 {
        self.width_face(self.cur(), s, size, bold)
    }
    fn width_face(&self, face: Face, s: &str, size: f32, bold: bool) -> f32 {
        let dpi = screen_dpi_scale();
        let q = (size * dpi).round().max(1.0) as u16;
        measure_text(s, Some(self.font(face, bold)), q, size / q as f32).width
    }
    fn text_c(&self, s: &str, cx: f32, y: f32, size: f32, c: Color, bold: bool) {
        self.text(s, cx - self.width(s, size, bold) * 0.5, y, size, c, bold);
    }
    /// 長い文字列を、幅に収まるように、まん中を省略する
    fn fit(&self, s: &str, size: f32, max: f32) -> String {
        if self.width(s, size, false) <= max {
            return s.to_string();
        }
        let chars: Vec<char> = s.chars().collect();
        let mut keep = chars.len();
        while keep > 8 {
            keep -= 1;
            let head = keep / 3;
            let t: String = chars[..head].iter().collect::<String>() + "…" + &chars[chars.len() - (keep - head)..].iter().collect::<String>();
            if self.width(&t, size, false) <= max {
                return t;
            }
        }
        s.to_string()
    }
    /// 幅で折り返した行の一覧 (空白のある言語は、単語の切れ目で)
    fn lines(&self, s: &str, size: f32, maxw: f32) -> Vec<String> {
        let by_word = !matches!(self.lang.get(), Lang::Ja | Lang::Zh | Lang::Tw);
        let mut out = Vec::new();
        let mut line = String::new();
        for ch in s.chars() {
            line.push(ch);
            if self.width(&line, size, false) > maxw {
                if "、。，．,.」』）)！？!?：；".contains(ch) {
                    continue; // 行頭に来ないよう、行末にぶら下げる
                }
                if let Some(sp) = line.rfind(' ').filter(|sp| by_word && *sp > 0 && ch != ' ') {
                    let rest = line.split_off(sp + 1);
                    out.push(line.trim_end().to_string());
                    line = rest;
                } else {
                    let last = line.pop();
                    out.push(line.clone());
                    line = last.map(|l| l.to_string()).unwrap_or_default();
                }
            }
        }
        out.push(line);
        out
    }
    /// 幅で折り返して書く (空白のある言語は、単語の切れ目で)。次の行の位置を返す
    fn wrap(&self, s: &str, x: f32, mut y: f32, size: f32, maxw: f32, lh: f32, c: Color) -> f32 {
        let mut line = String::new();
        for ch in s.chars() {
            line.push(ch);
            if self.width(&line, size, false) > maxw {
                if let Some(sp) = line.rfind(' ').filter(|sp| *sp > 0 && ch != ' ') {
                    let rest = line.split_off(sp + 1);
                    self.text(line.trim_end(), x, y, size, c, false);
                    line = rest;
                } else {
                    let last = line.pop();
                    self.text(&line, x, y, size, c, false);
                    line = last.map(|l| l.to_string()).unwrap_or_default();
                }
                y += lh;
            }
        }
        self.text(&line, x, y, size, c, false);
        y + lh
    }
}

const SEG: usize = 16;

/// 角丸の長方形の輪郭 (点は 4 * (SEG + 1) 個。半径が違っても、個数は同じ)
fn rr_pts(x: f32, y: f32, w: f32, h: f32, r: f32) -> Vec<Vec2> {
    let w = w.max(0.0);
    let h = h.max(0.0);
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let corners = [(x + w - r, y + r, -90.0f32), (x + w - r, y + h - r, 0.0), (x + r, y + h - r, 90.0), (x + r, y + r, 180.0)];
    let mut v = Vec::with_capacity(4 * (SEG + 1));
    for (cx, cy, a0) in corners {
        for i in 0..=SEG {
            let a = (a0 + 90.0 * i as f32 / SEG as f32).to_radians();
            v.push(vec2(cx + a.cos() * r, cy + a.sin() * r));
        }
    }
    v
}

/// 角丸の塗り。上から下へのグラデーション (同じ色なら単色)
fn fill_rr(x: f32, y: f32, w: f32, h: f32, r: f32, top: Color, bottom: Color) {
    let pts = rr_pts(x, y, w, h, r);
    let col = |py: f32| mix(top, bottom, ((py - y) / h.max(1.0)).clamp(0.0, 1.0));
    let mut vertices = vec![Vertex::new(x + w * 0.5, y + h * 0.5, 0.0, 0.0, 0.0, col(y + h * 0.5))];
    for p in &pts {
        vertices.push(Vertex::new(p.x, p.y, 0.0, 0.0, 0.0, col(p.y)));
    }
    let n = pts.len() as u16;
    let mut indices = Vec::with_capacity(pts.len() * 3);
    for i in 0..n {
        indices.extend_from_slice(&[0, 1 + i, 1 + (i + 1) % n]);
    }
    draw_mesh(&Mesh { vertices, indices, texture: None });
}

fn rr(x: f32, y: f32, w: f32, h: f32, r: f32, c: Color) {
    fill_rr(x, y, w, h, r, c, c);
}

/// 角丸の縁取り (内側へ th の太さ)
fn stroke_rr(x: f32, y: f32, w: f32, h: f32, r: f32, th: f32, c: Color) {
    let outer = rr_pts(x, y, w, h, r);
    let inner = rr_pts(x + th, y + th, w - th * 2.0, h - th * 2.0, (r - th).max(0.0));
    let n = outer.len();
    let mut vertices = Vec::with_capacity(n * 2);
    for i in 0..n {
        vertices.push(Vertex::new(outer[i].x, outer[i].y, 0.0, 0.0, 0.0, c));
        vertices.push(Vertex::new(inner[i].x, inner[i].y, 0.0, 0.0, 0.0, c));
    }
    let mut indices = Vec::with_capacity(n * 6);
    for i in 0..n as u16 {
        let (a, b, c2, d) = (i * 2, i * 2 + 1, ((i + 1) % n as u16) * 2, ((i + 1) % n as u16) * 2 + 1);
        indices.extend_from_slice(&[a, b, c2, b, d, c2]);
    }
    draw_mesh(&Mesh { vertices, indices, texture: None });
}

/// やわらかい影 (重ねた角丸)
fn shadow(th: &Theme, x: f32, y: f32, w: f32, h: f32, r: f32, u: f32) {
    let base = if th.dark { hex(0x000000, 0.0) } else { hex(0x2B7FB0, 0.035) };
    for i in 1..=9 {
        let e = i as f32 * 2.0 * u;
        rr(x - e, y - e + 8.0 * u, w + e * 2.0, h + e * 2.0, r + e, base);
    }
}

fn grad_rect(x: f32, y: f32, w: f32, h: f32, top: Color, bottom: Color) {
    let v = |px, py, c: Color| Vertex::new(px, py, 0.0, 0.0, 0.0, c);
    draw_mesh(&Mesh { vertices: vec![v(x, y, top), v(x + w, y, top), v(x + w, y + h, bottom), v(x, y + h, bottom)], indices: vec![0, 1, 2, 0, 2, 3], texture: None });
}

fn hash(n: u32) -> f32 {
    let mut x = n.wrapping_mul(0x9E3779B1) ^ 0x85EBCA6B;
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B3C6D);
    x ^= x >> 12;
    (x & 0xffff) as f32 / 65535.0
}

/// 背景: ごく淡い水色→ラベンダーの面に、アルバムアートのような、ゆっくり漂う丸いボケ
fn background(th: &Theme, t: f32, u: f32) {
    let (w, h) = (screen_width(), screen_height());
    grad_rect(0.0, 0.0, w, h, th.bg, th.bg2);
    let tints = if th.dark { [(hex(0x4FA8E8, 1.0), 0.06), (hex(0x8B7CFF, 1.0), 0.06), (hex(0xF783AC, 1.0), 0.04)] } else { [(hex(0xB5E0FF, 1.0), 0.55), (hex(0xD6C6FF, 1.0), 0.50), (hex(0xFFD6EC, 1.0), 0.50)] };
    for i in 0..11u32 {
        let r = (28.0 + hash(i + 300) * 92.0) * u;
        let px = hash(i + 100) * (w + r) + (t * (0.18 + hash(i + 700) * 0.2) + i as f32 * 1.7).sin() * 18.0 * u;
        let py = hash(i + 200) * (h + r) + (t * (0.15 + hash(i + 800) * 0.2) + i as f32 * 2.3).cos() * 14.0 * u;
        let (c, a) = tints[(i % 3) as usize];
        circle(px - r * 0.3, py - r * 0.3, r, alpha(c, a * (0.5 + hash(i + 400) * 0.5)));
    }
}

struct Button {
    r: Rect,
    label: String,
    primary: bool,
}

/// ピル型のボタン。押されたら true
fn button(ui: &Ui, b: &Button, m: Vec2, click: bool, u: f32) -> bool {
    let th = &ui.th;
    let hot = b.r.contains(m);
    let rad = b.r.h * 0.5;
    if b.primary {
        let c = if hot { mix(th.accent, if th.dark { WHITE } else { hex(0x0B2230, 1.0) }, 0.10) } else { th.accent };
        if !th.dark {
            rr(b.r.x, b.r.y + 3.0 * u, b.r.w, b.r.h, rad, hex(0xE0509E, 0.22));
        }
        rr(b.r.x, b.r.y, b.r.w, b.r.h, rad, c);
        ui.text_c(&b.label, b.r.x + b.r.w * 0.5, b.r.y + b.r.h * 0.5 + 5.5 * u, 15.0 * u, th.accent_fg, true);
    } else {
        rr(b.r.x, b.r.y, b.r.w, b.r.h, rad, if hot { mix(th.surface, th.accent, 0.08) } else { th.surface });
        stroke_rr(b.r.x, b.r.y, b.r.w, b.r.h, rad, if hot { 1.6 } else { 1.2 }, if hot { th.accent } else { th.border });
        ui.text_c(&b.label, b.r.x + b.r.w * 0.5, b.r.y + b.r.h * 0.5 + 5.0 * u, 13.5 * u, th.text, false);
    }
    hot && click
}


/// 切り替えスイッチ (アプリの設定画面と同じ形)。押されたら反転した値を返す
fn switch(ui: &Ui, x: f32, y: f32, label: &str, on: bool, m: Vec2, click: bool, u: f32) -> bool {
    let th = &ui.th;
    let (tw, tk) = (40.0 * u, 22.0 * u);
    let hit = Rect::new(x - 4.0 * u, y - 5.0 * u, tw + 14.0 * u + ui.width(label, 13.5 * u, false).min(300.0 * u) + 8.0 * u, tk + 10.0 * u);
    let hot = hit.contains(m);
    rr(x, y, tw, tk, tk * 0.5, if on { th.accent } else { mix(th.border, th.muted, if hot { 0.35 } else { 0.2 }) });
    let kx = if on { x + tw - tk + 3.0 * u } else { x + 3.0 * u };
    circle(kx + (tk - 6.0 * u) * 0.5, y + tk * 0.5, (tk - 6.0 * u) * 0.5, if on { th.accent_fg } else { th.bg });
    let lab = ui.fit(label, 13.5 * u, screen_width() - 36.0 * u - (x + tw + 14.0 * u));
    ui.text(&lab, x + tw + 14.0 * u, y + 16.5 * u, 13.5 * u, th.text, false);
    if hot && click { !on } else { on }
}

/// 進み具合の棒 (アプリのシークバーと同じ: 丸い棒と、先の丸いつまみ)
fn progress_bar(th: &Theme, x: f32, y: f32, w: f32, h: f32, v: f32, u: f32) {
    rr(x, y, w, h, h * 0.5, th.border);
    let fw = (w * v.clamp(0.0, 1.0)).max(h);
    rr(x, y, fw, h, h * 0.5, th.accent);
    circle(x + fw - h * 0.5, y + h * 0.5, 7.5 * u, th.accent);
    circle(x + fw - h * 0.5, y + h * 0.5, 3.0 * u, th.accent_fg);
}

/// 利用規約の本文を、行ごとに並べる (■ で始まる行は見出し。空行は、あき)
fn layout_terms(ui: &Ui, text: &str, size: f32, maxw: f32) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    for para in text.lines() {
        if para.trim().is_empty() {
            out.push((String::new(), false));
            continue;
        }
        let bold = para.starts_with('■');
        for l in ui.lines(para, size, maxw) {
            out.push((l, bold));
        }
    }
    out
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Welcome,
    Terms,
    Working,
    Done,
    UWelcome,
    UWorking,
    UDone,
}

/// 左のカード: スプラッシュと同じマスコットと、3 つのドット
fn left_card(ui: &Ui, t: f32, h: f32, u: f32, busy: bool) {
    let th = &ui.th;
    let (x, y, w, ch) = (24.0 * u, 24.0 * u, 276.0 * u, h - 48.0 * u);
    shadow(th, x, y, w, ch, 22.0 * u, u);
    fill_rr(x, y, w, ch, 22.0 * u, mix(th.surface, th.bg, 0.35), th.surface);
    stroke_rr(x, y, w, ch, 22.0 * u, 1.2, th.border);
    let cx = x + w * 0.5;
    let cy = y + ch * 0.42;
    // アルバムアートのような、重なった丸
    circle(cx, cy, 116.0 * u, if th.dark { alpha(hex(0x8B7CFF, 1.0), 0.16) } else { hex(0xD6C6FF, 0.45) });
    circle(cx, cy, 94.0 * u, if th.dark { alpha(th.accent, 0.12) } else { hex(0xFFFFFF, 0.75) });
    let size = 265.0 * u;
    let bob = (t * 2.0).sin() * 4.0 * u;
    draw_texture_ex(&ui.mascot, cx - size * 0.5, cy - size * 0.5 + bob - 6.0 * u, WHITE, DrawTextureParams { dest_size: Some(vec2(size, size)), rotation: (t * 1.5).sin() * 0.025, ..Default::default() });
    // スプラッシュと同じ 3 つのドット
    let phase = (t * if busy { 3.0 } else { 1.6 }) as i32 % 3;
    for i in 0..3 {
        let on = i == phase;
        let r = if on { 4.5 } else { 3.0 } * u;
        circle(cx + (i as f32 - 1.0) * 18.0 * u, y + ch - 52.0 * u, r, alpha(th.accent, if on { 1.0 } else { 0.45 }));
    }
    let v = format!("v{} · {}", VERSION, PUBLISHER);
    ui.text_c(&v, cx, y + ch - 22.0 * u, 11.5 * u, th.muted, false);
}

/// 窓とタスクバーのアイコン (アプリと同じ icon.png を 3 つの大きさにする)
fn window_icon() -> Option<macroquad::miniquad::conf::Icon> {
    let img = image::load_from_memory(ICON_PNG).ok()?.to_rgba8();
    let px = |n: u32| image::imageops::resize(&img, n, n, image::imageops::FilterType::Lanczos3).into_raw();
    let (s, m, b) = (px(16), px(32), px(64));
    Some(macroquad::miniquad::conf::Icon { small: s.try_into().ok()?, medium: m.try_into().ok()?, big: b.try_into().ok()? })
}

fn window_conf() -> Conf {
    Conf {
        icon: window_icon(),
        window_title: "m3AMRS Setup".to_owned(),
        window_width: 800,
        window_height: 500,
        window_resizable: false,
        high_dpi: true,
        sample_count: 4,
        ..Default::default()
    }
}

/// 試験用の引数
struct Args {
    uninstall: bool,
    silent: bool,
    dir: Option<PathBuf>,
    desktop: bool,
    remove_data: bool,
    global: bool,
    no_register: bool,
    lang: Option<Lang>,
    progress_file: Option<PathBuf>,
}

fn parse_args() -> Args {
    let mut a = Args { uninstall: false, silent: false, dir: None, desktop: true, remove_data: false, global: false, no_register: false, lang: None, progress_file: None };
    let me_is_uninstaller = std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase() == "uninstall.exe")).unwrap_or(false);
    a.uninstall = me_is_uninstaller;
    let mut it = std::env::args().skip(1);
    while let Some(x) = it.next() {
        match x.as_str() {
            "--uninstall" => a.uninstall = true,
            "--silent" => a.silent = true,
            "--dir" => a.dir = it.next().map(PathBuf::from),
            "--no-desktop" => a.desktop = false,
            "--remove-data" => a.remove_data = true,
            "--global" => a.global = true,
            "--no-register" => a.no_register = true,
            "--lang" => a.lang = it.next().and_then(|v| Lang::from_code(&v)),
            "--progress-file" => a.progress_file = it.next().map(PathBuf::from),
            _ => {}
        }
    }
    a
}

/// 画面なし (--silent) のときは、窓を一切作らない (管理者権限の作業用に起動されるとき、黒い窓が一瞬出ないように)。
/// そのため、macroquad の main 属性は使わず、必要なときだけ窓を作る
fn main() {
    let args = parse_args();
    // 画面なしの試験 (終了コード 0 = 成功)
    if args.silent {
        let l = args.lang.unwrap_or_else(system_lang);
        let p = Progress::default();
        *p.file.lock().unwrap() = args.progress_file.clone();
        let r = if args.uninstall {
            let dir = args.dir.clone().or_else(|| std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf()))).unwrap_or_else(default_dir);
            if !args.no_register {
                register_types(&dir, false);
            }
            let r = do_uninstall(&dir, args.remove_data, args.global, l, &p);
            if r.is_ok() {
                self_delete(&dir);
            }
            r
        } else {
            let dir = args.dir.clone().unwrap_or_else(|| if args.global { global_default_dir() } else { default_dir() });
            let r = do_install(&dir, args.desktop, args.global, l, &p);
            if r.is_ok() && !args.no_register {
                register_types(&dir, true);
            }
            r
        };
        std::process::exit(if r.is_ok() { 0 } else { 1 });
    }
    macroquad::Window::from_config(window_conf(), run(args));
}

async fn run(args: Args) {
    let dark = match std::env::var("KP_SETUP_THEME").ok().as_deref() {
        Some("dark") => true,
        Some("light") => false,
        _ => system_dark(),
    };
    let ui = Ui {
        fonts: Default::default(),
        lang: Cell::new(Lang::En),
        mascot: {
            let t = Texture2D::from_file_with_format(MASCOT, None);
            t.set_filter(FilterMode::Linear);
            t
        },
        th: if dark { Theme::dark() } else { Theme::light() },
    };
    let th = ui.th;
    let mut lang = Lang::Ja;

    let existing_info = installed();
    let existing = existing_info.as_ref().map(|e| e.0.clone());
    // 入れ方: 自分だけ / このPCの全員 (管理者権限)。すでに入っていれば、その入れ方
    let mut global = args.global || existing_info.as_ref().map(|e| e.1).unwrap_or(false);
    let mut dir = args.dir.clone().or_else(|| existing.clone()).unwrap_or_else(|| if global { global_default_dir() } else { default_dir() });
    let mut dir_custom = args.dir.is_some() || existing.is_some();
    let uninstall_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())).unwrap_or_else(default_dir);
    let uninstall_global = existing_info.as_ref().map(|e| e.1).unwrap_or(false) || uninstall_dir.starts_with(std::env::var("ProgramFiles").unwrap_or_else(|_| "?".into()));
    let mut page = if args.uninstall { Page::UWelcome } else { Page::Welcome };
    let mut desktop = true;
    let mut open_defaults = false;
    let mut rm_data = false;
    let mut dd_open = std::env::var("KP_SETUP_DD").is_ok();
    let mut terms_scroll = 0.0f32;
    let mut terms_lines: Option<(Lang, Vec<(String, bool)>)> = None;
    let progress: Arc<Progress> = Arc::new(Progress::default());
    let mut shown_pct = 0.0f32;
    let t0 = get_time();

    // 試験用: ページを指定してスクリーンショットを撮る
    let shot = std::env::var("KP_SETUP_SHOT").ok();
    if let Ok(p) = std::env::var("KP_SETUP_PAGE") {
        page = match p.as_str() {
            "working" => Page::Working,
            "terms" => Page::Terms,
            "done" => Page::Done,
            "uwelcome" => Page::UWelcome,
            "uworking" => Page::UWorking,
            "udone" => Page::UDone,
            "error" => {
                *progress.err.lock().unwrap() = Some("m3amrs.exe を置き換えられませんでした。m3AMRS を終了してから、もう一度お試しください。".into());
                Page::Done
            }
            _ => page,
        };
        if matches!(page, Page::Working | Page::UWorking) {
            progress.set(0.42, "ファイルを書き出しています");
        }
    }

    loop {
        let t = (get_time() - t0) as f32;
        let (w, h) = (screen_width(), screen_height());
        let u = h / 500.0;
        let m = {
            let (mx, my) = mouse_position();
            vec2(mx, my)
        };
        let click_raw = is_mouse_button_pressed(MouseButton::Left);
        let click = click_raw && !dd_open;
        ui.lang.set(lang);

        background(&th, t, u);
        let busy = matches!(page, Page::Working | Page::UWorking);
        left_card(&ui, t, h, u, busy);
        let cx0 = 336.0 * u; // 右側の左端
        let cw = w - cx0 - 36.0 * u;

        // 言語の切り替え (右上のドロップダウンのボタン。開いた一覧は、最後に重ねて描く)
        let (dbw, dbh) = (144.0 * u, 30.0 * u);
        let (dbx, dby) = (w - 36.0 * u - dbw, 26.0 * u);
        let dd_btn = Rect::new(dbx, dby, dbw, dbh);
        if false {
            let hot = dd_btn.contains(m);
            rr(dbx, dby, dbw, dbh, dbh * 0.5, if hot || dd_open { mix(th.surface, th.accent, 0.08) } else { th.surface });
            stroke_rr(dbx, dby, dbw, dbh, dbh * 0.5, 1.2, if hot || dd_open { th.accent } else { th.border });
            ui.text_face(face_of(lang), lang.name(), dbx + 16.0 * u, dby + dbh * 0.5 + 4.8 * u, 12.5 * u, th.text, false);
            let (ax, ay, s) = (dbx + dbw - 20.0 * u, dby + dbh * 0.5, 4.5 * u);
            if dd_open {
                draw_triangle(vec2(ax - s, ay + s * 0.5), vec2(ax + s, ay + s * 0.5), vec2(ax, ay - s * 0.6), th.muted);
            } else {
                draw_triangle(vec2(ax - s, ay - s * 0.5), vec2(ax + s, ay - s * 0.5), vec2(ax, ay + s * 0.6), th.muted);
            }
            if click_raw && hot {
                dd_open = !dd_open;
            }
        }

        // 見出し
        ui.text(NAME, cx0, 92.0 * u, 36.0 * u, th.text, true);
        let sub = match page {
            Page::Welcome | Page::Terms | Page::Working | Page::Done => if existing.is_some() { tr(lang, "アップデート", "Update") } else { tr(lang, "インストーラー", "Installer") },
            _ => tr(lang, "アンインストーラー", "Uninstaller"),
        };
        {
            let sw = ui.width(sub, 11.5 * u, true) + 26.0 * u;
            rr(cx0, 106.0 * u, sw, 22.0 * u, 11.0 * u, alpha(th.accent, if th.dark { 0.18 } else { 0.13 }));
            ui.text(sub, cx0 + 13.0 * u, 121.5 * u, 11.5 * u, if th.dark { th.accent } else { mix(th.accent, th.text, 0.25) }, true);
        }
        ui.text("m3 AI Music Restoration Studio", cx0, 150.0 * u, 12.5 * u, th.muted, false);

        let mut next: Option<Page> = None;
        let by = h - 68.0 * u; // ボタンの行
        let primary = |label: String| Button { r: Rect::new(cx0 + cw - 190.0 * u, by, 190.0 * u, 46.0 * u), label, primary: true };
        let secondary = |label: String| Button { r: Rect::new(cx0, by, 120.0 * u, 46.0 * u), label, primary: false };

        match page {
            Page::Welcome => {
                ui.text(tr(lang, "インストール先", "Install location"), cx0, 176.0 * u, 12.0 * u, th.muted, false);
                let fw = cw - 100.0 * u;
                rr(cx0, 186.0 * u, fw, 40.0 * u, 13.0 * u, th.surface);
                stroke_rr(cx0, 186.0 * u, fw, 40.0 * u, 13.0 * u, 1.2, th.border);
                ui.text(&ui.fit(&dir.display().to_string(), 13.0 * u, fw - 32.0 * u), cx0 + 16.0 * u, 211.0 * u, 13.0 * u, th.text, false);
                if button(&ui, &Button { r: Rect::new(cx0 + cw - 88.0 * u, 186.0 * u, 88.0 * u, 40.0 * u), label: tr(lang, "変更", "Browse").into(), primary: false }, m, click, u) {
                    if let Some(p) = rfd::FileDialog::new().set_title(tr(lang, "インストール先のフォルダを選んでください", "Choose an install folder")).pick_folder() {
                        // 選んだフォルダの中に、専用のフォルダを作る (他のファイルと混ざらないように)
                        dir = if p.file_name().map(|n| n.to_string_lossy().eq_ignore_ascii_case(NAME)).unwrap_or(false) { p } else { p.join(NAME) };
                        dir_custom = true;
                    }
                }
                // 入れ方 (すでに入っているときは、いまの入れ方のまま)
                ui.text(tr(lang, "インストールする人", "Install for"), cx0, 258.0 * u, 12.0 * u, th.muted, false);
                let scope_locked = existing.is_some();
                let (sx, sy, sw, sh) = (cx0, 268.0 * u, cw, 38.0 * u);
                rr(sx, sy, sw, sh, sh * 0.5, th.surface);
                stroke_rr(sx, sy, sw, sh, sh * 0.5, 1.2, th.border);
                for (i, (label, g)) in [(tr(lang, "自分だけ", "Just me"), false), (tr(lang, "このPCの全員 (管理者権限)", "Everyone on this PC (admin)"), true)].iter().enumerate() {
                    let seg = Rect::new(sx + i as f32 * sw * 0.5, sy, sw * 0.5, sh);
                    let on = global == *g;
                    if on {
                        rr(seg.x + 3.0 * u, seg.y + 3.0 * u, seg.w - 6.0 * u, seg.h - 6.0 * u, (seg.h - 6.0 * u) * 0.5, th.accent);
                    }
                    let c = if on { th.accent_fg } else if scope_locked { alpha(th.muted, 0.5) } else { th.text };
                    ui.text_c(label, seg.x + seg.w * 0.5, seg.y + seg.h * 0.5 + 5.0 * u, 13.0 * u, c, on);
                    if click && seg.contains(m) && !scope_locked && global != *g {
                        global = *g;
                        if !dir_custom {
                            dir = if global { global_default_dir() } else { default_dir() };
                        }
                    }
                }
                desktop = switch(&ui, cx0, 328.0 * u, tr(lang, "デスクトップにショートカットを作る", "Create a desktop shortcut"), desktop, m, click, u);
                let note = if existing.is_some() {
                    tr(lang, "いまの版を上書きします。設定は、そのまま残ります。", "This replaces the installed version. Your settings and history are kept.")
                } else {
                    tr(lang, "設定は、ユーザーごとのフォルダ (AppData) に入り、更新しても残ります。", "Settings and history live in your AppData folder and survive updates.")
                };
                let ny = ui.wrap(note, cx0, 374.0 * u, 12.0 * u, cw, 18.0 * u, th.muted);
                if global {
                    ui.wrap(tr(lang, "インストールを押すと、Windows の許可の画面が出ます。", "Windows will ask for permission when you press Install."), cx0, ny + 4.0 * u, 12.0 * u, cw, 18.0 * u, th.ok);
                }
                if button(&ui, &primary(if existing.is_some() { tr(lang, "アップデート", "Update").into() } else { tr(lang, "インストール", "Install").into() }), m, click, u) || (shot.is_none() && !dd_open && is_key_pressed(KeyCode::Enter)) {
                    next = Some(Page::Terms);
                }
                if button(&ui, &secondary(tr(lang, "閉じる", "Close").into()), m, click, u) {
                    break;
                }
            }
            Page::Terms => {
                ui.text(tr(lang, "利用規約", "Terms of Use"), cx0, 170.0 * u, 18.0 * u, th.text, true);
                let (bx, ty, bw, bh) = (cx0, 184.0 * u, cw, by - 184.0 * u - 14.0 * u);
                let (pad, fs, lh) = (16.0 * u, 12.5 * u, 19.5 * u);
                if terms_lines.as_ref().map(|t| t.0 != lang).unwrap_or(true) {
                    let text = TERMS_JA;
                    terms_lines = Some((lang, layout_terms(&ui, text, fs, bw - pad * 2.0 - 12.0 * u)));
                }
                let lines = &terms_lines.as_ref().unwrap().1;
                let total = lines.len() as f32 * lh;
                let view = bh - pad * 2.0;
                let max_scroll = (total - view).max(0.0);
                if !dd_open {
                    if m.x >= bx && m.x <= bx + bw && m.y >= ty && m.y <= ty + bh {
                        let wy = mouse_wheel().1;
                        if wy != 0.0 {
                            terms_scroll -= wy.signum() * lh * 3.0;
                        }
                    }
                    if is_key_pressed(KeyCode::Down) {
                        terms_scroll += lh;
                    }
                    if is_key_pressed(KeyCode::Up) {
                        terms_scroll -= lh;
                    }
                    if is_key_pressed(KeyCode::PageDown) {
                        terms_scroll += view;
                    }
                    if is_key_pressed(KeyCode::PageUp) {
                        terms_scroll -= view;
                    }
                }
                terms_scroll = terms_scroll.clamp(0.0, max_scroll);
                rr(bx, ty, bw, bh, 14.0 * u, th.surface);
                stroke_rr(bx, ty, bw, bh, 14.0 * u, 1.2, th.border);
                // 箱の外にはみ出さないように切り取って、本文を書く
                let dpi = screen_dpi_scale();
                let clip = (((bx + 2.0 * u) * dpi) as i32, ((ty + 2.0 * u) * dpi) as i32, ((bw - 4.0 * u) * dpi) as i32, ((bh - 4.0 * u) * dpi) as i32);
                unsafe { get_internal_gl() }.quad_gl.scissor(Some(clip));
                for (i, (l, bold)) in lines.iter().enumerate() {
                    let y = ty + pad + i as f32 * lh - terms_scroll;
                    if y < ty - lh || y > ty + bh + lh {
                        continue;
                    }
                    ui.text(l, bx + pad, y + lh * 0.72, fs, if *bold { th.text } else { mix(th.text, th.muted, 0.25) }, *bold);
                }
                unsafe { get_internal_gl() }.quad_gl.scissor(None);
                // スクロールバー
                if max_scroll > 0.0 {
                    let (sx, sy) = (bx + bw - 10.0 * u, ty + pad);
                    rr(sx, sy, 4.0 * u, view, 2.0 * u, alpha(th.border, 0.8));
                    let thumb = (view * view / total).max(28.0 * u);
                    let ty2 = sy + (view - thumb) * (terms_scroll / max_scroll);
                    rr(sx, ty2, 4.0 * u, thumb, 2.0 * u, th.accent);
                }
                let agree = if existing.is_some() { tr(lang, "同意してアップデート", "Agree and update") } else { tr(lang, "同意してインストール", "Agree and install") };
                if button(&ui, &Button { r: Rect::new(cx0 + cw - 250.0 * u, by, 250.0 * u, 46.0 * u), label: agree.into(), primary: true }, m, click, u) {
                    next = Some(Page::Working);
                }
                if button(&ui, &secondary(tr(lang, "もどる", "Back").into()), m, click, u) {
                    next = Some(Page::Welcome);
                }
            }
            Page::Working | Page::UWorking => {
                let v = progress.pct.load(Ordering::Relaxed) as f32 / 1000.0;
                shown_pct += (v - shown_pct) * (1.0 - (-get_frame_time() * 10.0).exp());
                let title = if page == Page::Working { tr(lang, "インストールしています…", "Installing…") } else { tr(lang, "削除しています…", "Removing…") };
                ui.text(title, cx0, 198.0 * u, 20.0 * u, th.text, true);
                progress_bar(&th, cx0, 222.0 * u, cw, 10.0 * u, shown_pct, u);
                let pct = format!("{}%", (shown_pct * 100.0).round() as i32);
                ui.text(&pct, cx0 + cw - ui.width(&pct, 12.5 * u, false), 262.0 * u, 12.5 * u, th.muted, false);
                let label = progress.label.lock().unwrap().clone();
                ui.text(&ui.fit(&label, 12.5 * u, cw - 60.0 * u), cx0, 262.0 * u, 12.5 * u, th.muted, false);
                if progress.done.load(Ordering::Relaxed) && shown_pct > 0.985 {
                    next = Some(if page == Page::Working { Page::Done } else { Page::UDone });
                }
            }
            Page::Done => {
                let err = progress.err.lock().unwrap().clone();
                match err {
                    None => {
                        // 丸いチェック
                        circle(cx0 + 17.0 * u, 196.0 * u, 17.0 * u, th.ok);
                        let (cx, cy) = (cx0 + 17.0 * u, 196.0 * u);
                        draw_line(cx - 7.0 * u, cy + 0.5 * u, cx - 2.0 * u, cy + 6.0 * u, 2.8, WHITE);
                        draw_line(cx - 2.0 * u, cy + 6.0 * u, cx + 8.0 * u, cy - 6.0 * u, 2.8, WHITE);
                        ui.text(tr(lang, "インストールが終わりました", "Installation complete"), cx0 + 46.0 * u, 203.0 * u, 21.0 * u, th.text, true);
                        ui.wrap(tr(lang, "さっそく、曲を開いて音を整えてみましょう", "Let's download your favorite videos and music"), cx0 + 46.0 * u, 232.0 * u, 13.0 * u, cw - 46.0 * u, 20.0 * u, th.muted);
                        let site = tr(lang, "mashiro3.com を開く", "Visit mashiro3.com");
                        let sw = ui.width(site, 13.5 * u, false) + 44.0 * u;
                        if button(&ui, &Button { r: Rect::new(cx0, 338.0 * u, sw, 40.0 * u), label: site.into(), primary: false }, m, click, u) {
                            open_url("https://mashiro3.com");
                        }
                        if button(&ui, &primary(tr(lang, "起動する", "Launch").into()), m, click, u) {
                            let _ = Command::new(norm(&dir).join(EXE)).current_dir(norm(&dir)).spawn();
                            if open_defaults {
                                open_default_apps();
                            }
                            break;
                        }
                        if button(&ui, &secondary(tr(lang, "閉じる", "Close").into()), m, click, u) {
                            if open_defaults {
                                open_default_apps();
                            }
                            break;
                        }
                    }
                    Some(e) => {
                        circle(cx0 + 17.0 * u, 196.0 * u, 17.0 * u, th.err);
                        ui.text_c("!", cx0 + 17.0 * u, 203.0 * u, 20.0 * u, WHITE, true);
                        ui.text(tr(lang, "インストールできませんでした", "Could not install"), cx0 + 46.0 * u, 203.0 * u, 21.0 * u, th.text, true);
                        ui.wrap(&e, cx0, 244.0 * u, 13.0 * u, cw, 21.0 * u, th.muted);
                        if button(&ui, &primary(tr(lang, "もどる", "Back").into()), m, click, u) {
                            *progress.err.lock().unwrap() = None;
                            progress.done.store(false, Ordering::Relaxed);
                            shown_pct = 0.0;
                            next = Some(Page::Welcome);
                        }
                        if button(&ui, &secondary(tr(lang, "閉じる", "Close").into()), m, click, u) {
                            break;
                        }
                    }
                }
            }
            Page::UWelcome => {
                ui.text(&tf!(lang, "{} を削除します", "Remove {}", NAME), cx0, 188.0 * u, 20.0 * u, th.text, true);
                ui.text(&ui.fit(&uninstall_dir.display().to_string(), 12.5 * u, cw), cx0, 214.0 * u, 12.5 * u, th.muted, false);
                rm_data = switch(&ui, cx0, 256.0 * u, tr(lang, "設定も削除する", "Also delete settings, history and caches"), rm_data, m, click, u);
                if uninstall_global {
                    ui.text(tr(lang, "このPCの全員向けに入っています。", "Installed for everyone on this PC."), cx0, 322.0 * u, 12.0 * u, th.ok, false);
                    ui.text(tr(lang, "アンインストールを押すと、Windows の許可の画面が出ます。", "Windows will ask for permission when you press Uninstall."), cx0, 342.0 * u, 12.0 * u, th.ok, false);
                }
                if button(&ui, &primary(tr(lang, "アンインストール", "Uninstall").into()), m, click, u) {
                    next = Some(Page::UWorking);
                }
                if button(&ui, &secondary(tr(lang, "キャンセル", "Cancel").into()), m, click, u) {
                    break;
                }
            }
            Page::UDone => {
                let err = progress.err.lock().unwrap().clone();
                match err {
                    None => {
                        circle(cx0 + 17.0 * u, 196.0 * u, 17.0 * u, th.ok);
                        let (cx, cy) = (cx0 + 17.0 * u, 196.0 * u);
                        draw_line(cx - 7.0 * u, cy + 0.5 * u, cx - 2.0 * u, cy + 6.0 * u, 2.8, WHITE);
                        draw_line(cx - 2.0 * u, cy + 6.0 * u, cx + 8.0 * u, cy - 6.0 * u, 2.8, WHITE);
                        ui.text(tr(lang, "削除しました", "Removed"), cx0 + 46.0 * u, 203.0 * u, 21.0 * u, th.text, true);
                        ui.wrap(tr(lang, "ご利用ありがとうございました。", "Thank you for using m3AMRS."), cx0 + 46.0 * u, 232.0 * u, 13.0 * u, cw - 46.0 * u, 20.0 * u, th.muted);
                    }
                    Some(e) => {
                        circle(cx0 + 17.0 * u, 196.0 * u, 17.0 * u, th.err);
                        ui.text_c("!", cx0 + 17.0 * u, 203.0 * u, 20.0 * u, WHITE, true);
                        ui.text(tr(lang, "削除できませんでした", "Could not remove"), cx0 + 46.0 * u, 203.0 * u, 21.0 * u, th.text, true);
                        ui.wrap(&e, cx0, 244.0 * u, 13.0 * u, cw, 21.0 * u, th.muted);
                    }
                }
                if button(&ui, &primary(tr(lang, "閉じる", "Close").into()), m, click, u) {
                    break;
                }
            }
        }

        if let Some(n) = next {
            if n == Page::Terms {
                terms_scroll = 0.0;
            }
            match n {
                Page::Working => {
                    let (p, d, dk, gl, l) = (progress.clone(), dir.clone(), desktop, global, lang);
                    progress.done.store(false, Ordering::Relaxed);
                    shown_pct = 0.0;
                    std::thread::spawn(move || {
                        let r = if gl {
                            // 管理者権限の別プロセスに任せる (「既定のアプリ」への登録は、いまのユーザーで、こちらでする)
                            run_elevated(&format!("--silent --global --no-register --lang {} --dir \"{}\"{}", l.code(), d.display(), if dk { "" } else { " --no-desktop" }), &p, l)
                        } else {
                            do_install(&d, dk, false, l, &p)
                        };
                        match r {
                            Ok(()) => {
                                p.set(0.99, tr(l, "「既定のアプリ」に登録しています", "Registering file types"));
                                register_types(&d, true);
                                p.set(1.0, tr(l, "完了", "Done"));
                            }
                            Err(e) => *p.err.lock().unwrap() = Some(e),
                        }
                        p.done.store(true, Ordering::Relaxed);
                    });
                }
                Page::UWorking => {
                    let (p, d, rd, gl, l) = (progress.clone(), uninstall_dir.clone(), rm_data, uninstall_global, lang);
                    progress.done.store(false, Ordering::Relaxed);
                    shown_pct = 0.0;
                    std::thread::spawn(move || {
                        // 「既定のアプリ」の登録は、ファイルを消す前に、いまのユーザーで解除する
                        register_types(&d, false);
                        let r = if gl {
                            // 管理者権限の側は、プログラムの削除だけ。ユーザーのデータは、こちら (いまのユーザー) で消す
                            let r = run_elevated(&format!("--uninstall --silent --global --no-register --lang {} --dir \"{}\"", l.code(), d.display()), &p, l);
                            if r.is_ok() {
                                remove_user_data(rd);
                            }
                            r
                        } else {
                            do_uninstall(&d, rd, false, l, &p)
                        };
                        if let Err(e) = r {
                            *p.err.lock().unwrap() = Some(e);
                        }
                        p.done.store(true, Ordering::Relaxed);
                    });
                }
                _ => {}
            }
            page = n;
        }

        // 開いた言語の一覧 (いちばん上に重ねる)
        if dd_open {
            let (ih, pad) = (30.0 * u, 6.0 * u);
            let list = Rect::new(dbx, dby + dbh + 6.0 * u, dbw, ih * LANGS.len() as f32 + pad * 2.0);
            shadow(&th, list.x, list.y, list.w, list.h, 16.0 * u, u);
            rr(list.x, list.y, list.w, list.h, 16.0 * u, th.surface);
            stroke_rr(list.x, list.y, list.w, list.h, 16.0 * u, 1.2, th.border);
            for (i, lg) in LANGS.iter().enumerate() {
                let item = Rect::new(list.x + pad, list.y + pad + i as f32 * ih, list.w - pad * 2.0, ih);
                let hot = item.contains(m);
                let on = *lg == lang;
                if hot || on {
                    rr(item.x, item.y + 1.0 * u, item.w, item.h - 2.0 * u, 10.0 * u, alpha(th.accent, if hot { 0.18 } else { 0.10 }));
                }
                ui.text_face(face_of(*lg), lg.name(), item.x + 12.0 * u, item.y + ih * 0.5 + 4.8 * u, 12.5 * u, if on { if th.dark { th.accent } else { mix(th.accent, th.text, 0.25) } } else { th.text }, on);
                if on {
                    circle(item.x + item.w - 14.0 * u, item.y + ih * 0.5, 3.2 * u, th.accent);
                }
                if click_raw && hot {
                    lang = *lg;
                    dd_open = false;
                }
            }
            if click_raw && !list.contains(m) && !dd_btn.contains(m) {
                dd_open = false;
            }
            if is_key_pressed(KeyCode::Escape) {
                dd_open = false;
            }
        }

        if let Some(path) = &shot {
            if t > 1.2 {
                get_screen_data().export_png(path);
                break;
            }
        }
        next_frame().await;
    }
    // 削除が終わったときだけ、自分自身 (Uninstall.exe) を消す。キャンセルで閉じたときは、そのまま残す
    if args.uninstall && page == Page::UDone && progress.err.lock().unwrap().is_none() {
        self_delete(&uninstall_dir);
    }
}

/// なめらかな円 (macroquad の draw_circle は 20 角形で、大きいとカクつくため)
fn circle(cx: f32, cy: f32, r: f32, c: Color) {
    rr(cx - r, cy - r, r * 2.0, r * 2.0, r, c);
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn SHChangeNotify(event: i32, flags: u32, a: *const std::ffi::c_void, b: *const std::ffi::c_void);
}

/// Windows のアイコンキャッシュを更新する (同じ場所の exe のアイコンを差し替えても、デスクトップ・タスクバーの古い絵が残らないように)
fn refresh_icons() {
    unsafe { SHChangeNotify(0x0800_0000, 0, std::ptr::null(), std::ptr::null()) }; // SHCNE_ASSOCCHANGED
    let _ = hidden(Command::new("ie4uinit.exe").arg("-show")).spawn();
}
