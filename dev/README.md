# m3 AI Music Restoration Studio (m3AMRS)

AI 生成音楽などの完成済み 2mix を、ローカルで聴きやすく整えるデスクトップアプリ（Windows）。実装仕様は `../SPEC.md`。

## インストーラーを作る

```powershell
cd ..\setup
.\build.ps1        # → setup\out\m3amrs-setup-<version>.exe
```

日本語のみのインストーラー（m3imdl のインストーラーがベース）。アプリ、CLI、アセット、ライセンス一覧を同梱します。

## 開発

```powershell
cargo test --workspace --release
cargo build --release              # target\release\m3amrs.exe (GUI) / restore.exe (CLI)
cargo run --release --example gen_fixtures -- fixtures   # 合成テスト音源
```

Rust 1.100.1（`rust-toolchain.toml`）。GPUI 0.3.0 のビルドには最近の stable が必要です。

## GUI

`m3amrs.exe [音源ファイル]`。WAV / FLAC / MP3 を開く（ドラッグ＆ドロップ可）。

| 操作 | 内容 |
|---|---|
| 調整 | 6 モジュール、全体の強さ、マキシマイザー、低域モノ化、True Peak 上限 |
| プリセット | 6 種 + JSON の保存/読み込み |
| 解析 | Auto Analyze、参照曲との比較 |
| 設定 | 出力デバイス、書き出し形式（WAV/FLAC）、書き出しの音量 |
| 波形 | クリックでシーク、Shift+ドラッグでループ範囲 |
| キー | Space 再生/停止、Ctrl+O 開く、Ctrl+E 書き出し、Ctrl+Z/Y 元に戻す/やり直し |

設定は `%APPDATA%\m3AMRS\settings.json` に保存されます。

## CLI

```powershell
restore analyze in.wav --json analysis.json
restore process in.wav --preset neutral --out out.wav
restore process in.mp3 --auto --reference ref.flac --out out.flac
restore process in.wav --maximizer -10 --out loud.wav       # 音圧を -10 LUFS まで
restore process in.wav --bypass --out copy.wav --format wav-f32
```

終了コード: 0 成功 / 2 引数不正 / 3 デコード / 4 処理 / 5 書き出し。既存の出力には `--overwrite` が必要。

## 構成

| パス | 役割 |
|---|---|
| `crates/restore-core` | AudioBuffer、パラメータ、プリセット |
| `crates/restore-dsp` | フィルタ、4x オーバーサンプリング、6 モジュール、リミッター |
| `crates/restore-analysis` | EBU R128、スペクトル特徴、カットオフ推定、Auto / 参照曲提案 |
| `crates/restore-io` | デコード、SRC、WAV / FLAC 書き出し |
| `crates/restore-engine` | オフライン一括レンダリング（マキシマイザー含む） |
| `crates/restore-ai` | optional ONNX high-frequency regeneration (AI edition only) |
| `apps/desktop` | GUI（GPUI + cpal） |
| `apps/cli` | `restore` コマンド |
| `../setup` | インストーラー |

実装状況・仕様との差分・未実装は `docs/STATUS.md`。
