# インストーラー(自作)を作る。
#   .\build.ps1          AI版 (既定): ONNX Runtime 入り。ステム分離・AI高域補完が使える
#   .\build.ps1 -Light   軽量版: AI機能なし (出力: m3amrs-light-setup-<ver>.exe)
# アプリを release ビルドして payload.zip にまとめ、インストーラーをビルドして out/ に置く
param([switch]$Light)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$dev = "$root/dev"
Push-Location $dev
if ($Light) {
    $bin = "$dev/target/release"
    cargo build --release -p m3amrs -p restore-cli
} else {
    # ONNX Runtime は動的CRT(/MD)なので、+crt-static の設定(.cargo/config.toml)は使わない。RUSTFLAGS を空でない値にして上書きする
    $env:CARGO_TARGET_DIR = "$dev/target-ai"
    $env:RUSTFLAGS = "--cfg ai_build"
    $bin = "$dev/target-ai/release"
    cargo build --release -p m3amrs -p restore-cli --features directml
}
$ok = $LASTEXITCODE

# 依存ライブラリのライセンス一覧 (THIRD_PARTY_LICENSES.txt)
$lic = "$PSScriptRoot/THIRD_PARTY_LICENSES.txt"
if ($ok -eq 0) {
    $meta = cargo metadata --format-version 1 --locked | ConvertFrom-Json
    $rows = $meta.packages | Where-Object { $_.source } | Sort-Object name, version | ForEach-Object {
        $l = if ($_.license) { $_.license } else { 'see crate' }
        '{0} {1}  --  {2}' -f $_.name, $_.version, $l
    }
    $head = @(
        'm3 AI Music Restoration Studio (m3AMRS) - third-party software',
        '',
        'The Rust crates below are statically linked into the application. Each crate is used under the license shown.',
        'ONNX Runtime (Microsoft, MIT License) is linked in the AI edition; the Microsoft Visual C++ runtime DLLs (vcruntime140*.dll, msvcp140.dll) are redistributed app-local.',
        'Icons: Lucide (ISC License), see assets/icons/LICENSE-LUCIDE.',
        'Fonts: LINE Seed JP (SIL Open Font License 1.1), see assets/fonts/OFL-LINESeedJP.txt.',
        'AI models are NOT part of the installer; they are downloaded by the user (see docs/AI.md for their licenses).',
        '',
        '--- Rust crates ---'
    )
    ($head + $rows) | Set-Content -Path $lic -Encoding utf8
}
Pop-Location
Remove-Item Env:\CARGO_TARGET_DIR, Env:\RUSTFLAGS -ErrorAction SilentlyContinue
if ($ok -ne 0) { exit 1 }

# 配るものだけを stage/ に集める
$stage = "$PSScriptRoot/stage"
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item -ItemType Directory -Force "$stage/assets/fonts", "$stage/assets/icons" | Out-Null
Copy-Item "$bin/m3amrs.exe" $stage
Copy-Item "$bin/restore.exe" $stage
Copy-Item $lic $stage
if (-not $Light) {
    # VC++ ランタイムをアプリ内に同梱 (相手のPCに入っていなくても動くように)
    foreach ($d in 'vcruntime140.dll', 'vcruntime140_1.dll', 'msvcp140.dll') {
        $src = Join-Path $env:SystemRoot "System32\$d"
        if (Test-Path $src) { Copy-Item $src $stage } else { Write-Warning "$d が見つかりません" }
    }
}
Copy-Item "$dev/assets/chibi_n.png", "$dev/assets/icon.png", "$dev/assets/icon.ico" "$stage/assets"
Copy-Item "$dev/assets/fonts/*" "$stage/assets/fonts"
Copy-Item "$PSScriptRoot/fonts/OFL-LINESeedJP.txt" "$stage/assets/fonts"
Copy-Item "$dev/assets/icons/LICENSE-LUCIDE" "$stage/assets/icons"

$zip = "$PSScriptRoot/payload.zip"
if (Test-Path $zip) { Remove-Item $zip -Force }
Compress-Archive -Path "$stage/*" -DestinationPath $zip -CompressionLevel Optimal
Remove-Item $stage -Recurse -Force

Set-Location $PSScriptRoot
cargo build --release
if ($LASTEXITCODE -ne 0) { exit 1 }
$ver = (Select-String -Path "$dev/Cargo.toml" -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
New-Item -ItemType Directory -Force out | Out-Null
$name = if ($Light) { "m3amrs-light-setup-$ver.exe" } else { "m3amrs-setup-$ver.exe" }
Copy-Item target/release/m3amrs-setup.exe "out/$name" -Force
Write-Host "setup/out/$name を作りました"
