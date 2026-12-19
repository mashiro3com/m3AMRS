# Builds the optional "AI edition" (ONNX Runtime linked in) into target-ai\release.
# It must not use the +crt-static setting of the normal build because the ONNX Runtime binaries use the dynamic CRT;
# the resulting exe therefore needs the Visual C++ runtime on the target PC.
# Add ",directml" or ",cuda" to $features for GPU providers (they need matching runtime DLLs / drivers).
param([string]$features = "ai")
$ErrorActionPreference = 'Stop'
$env:CARGO_TARGET_DIR = "$PSScriptRoot\target-ai"
$env:RUSTFLAGS = "--cfg ai_build"      # a non-empty RUSTFLAGS replaces .cargo\config.toml (no crt-static)
Push-Location $PSScriptRoot
cargo build --release -p m3amrs -p restore-cli --features $features
$code = $LASTEXITCODE
Pop-Location
if ($code -ne 0) { exit $code }
Write-Host "AI edition: $PSScriptRoot\target-ai\release\m3amrs.exe  /  restore.exe"
