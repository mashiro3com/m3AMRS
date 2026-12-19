# インストーラー(自作)を作る: アプリを release ビルドして payload.zip にまとめ、インストーラーをビルドして out/ に置く
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$dev = "$root/dev"
Push-Location $dev
cargo build --release -p m3amrs -p restore-cli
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
        'Icons: Lucide (ISC License), see assets/icons/LICENSE-LUCIDE.',
        'Fonts: LINE Seed JP (SIL Open Font License 1.1), see assets/fonts/OFL-LINESeedJP.txt.',
        '',
        '--- Rust crates ---'
    )
    ($head + $rows) | Set-Content -Path $lic -Encoding utf8
}
Pop-Location
if ($ok -ne 0) { exit 1 }

# 配るものだけを stage/ に集める
$stage = "$PSScriptRoot/stage"
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item -ItemType Directory -Force "$stage/assets/fonts", "$stage/assets/icons" | Out-Null
Copy-Item "$dev/target/release/m3amrs.exe" $stage
Copy-Item "$dev/target/release/restore.exe" $stage
Copy-Item $lic $stage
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
Copy-Item target/release/m3amrs-setup.exe "out/m3amrs-setup-$ver.exe" -Force
Write-Host "setup/out/m3amrs-setup-$ver.exe を作りました"
