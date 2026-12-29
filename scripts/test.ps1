# Unit tests, then the end-to-end checks with headless Edge. Needs Node (development only).
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path "$PSScriptRoot\..").Path
$out = if ($env:REPLAY_BUILD) { $env:REPLAY_BUILD } else { "$root\target" }
$env:CARGO_TARGET_DIR = "$out\cargo"
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
Set-Location $root
cargo test -p replay-core -p replay-vcam --lib
if ($LASTEXITCODE) { throw 'Unit tests failed' }
cargo build --release -p pocketcam-bridge -p replay-core --bins --examples
if ($LASTEXITCODE) { throw 'Build failed' }
foreach ($a in 'x64', 'x86') {
    cmake --build "$out\native\$a" --config Release --target vcam_read | Out-Null
}
$env:APP = "$out\cargo\release\pocketcam-bridge.exe"
$env:VCAM_READ = "$out\native"
node tests\e2e.mjs "$out\cargo\release\examples"
if ($LASTEXITCODE) { throw 'End-to-end checks failed' }
