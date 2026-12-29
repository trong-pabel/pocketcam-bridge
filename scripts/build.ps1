# Builds everything: the camera DLLs, the program, the installer and the portable zip, into dist\.
# Needs Visual Studio 2022 with C++, CMake, Rust (MSVC) and `cargo install tauri-cli --version ^2`.
# REPLAY_BUILD moves the large build folder, for example: $env:REPLAY_BUILD = 'D:\omnicam-replay-target'
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path "$PSScriptRoot\..").Path
$out = if ($env:REPLAY_BUILD) { $env:REPLAY_BUILD } else { "$root\target" }
$env:CARGO_TARGET_DIR = "$out\cargo"
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"

& "$PSScriptRoot\build-native.ps1" -Out $out
Push-Location "$root\app"
try {
    # Keeps this PC's folders, and with them the user name, out of the program. Added to .cargo\config.toml's flags.
    $flags = "$out\release-flags.toml"
    [IO.File]::WriteAllText($flags, "[target.x86_64-pc-windows-msvc]`nrustflags = ['--remap-path-prefix=$env:USERPROFILE=~', '--remap-path-prefix=$root=.', '--remap-path-prefix=$out=build']`n")
    $env:CL = "/d1trimfile:$env:USERPROFILE\" # the same for the Opus C code; cl.exe reads this variable
    cargo tauri build -- --locked --config $flags
    if ($LASTEXITCODE) { throw 'The program or its installer did not build' }
} finally { Pop-Location }

$dist = New-Item -ItemType Directory -Force "$root\dist"
$release = "$out\cargo\release"
$setup = Get-ChildItem "$release\bundle\nsis\*-setup.exe" | Sort-Object LastWriteTime | Select-Object -Last 1
Copy-Item $setup.FullName "$dist\PocketCam-Bridge-setup-x64.exe" -Force

$portable = "$out\portable\PocketCam Bridge"
if (Test-Path $portable) { Remove-Item $portable -Recurse -Force }
foreach ($a in 'x64', 'x86') {
    $d = New-Item -ItemType Directory -Force "$portable\native\$a"
    Copy-Item "$root\app\native\$a\replay_vcam.dll" $d
}
Copy-Item "$release\pocketcam-bridge.exe" $portable
Copy-Item "$root\LICENSE" "$portable\LICENSE.txt"
Copy-Item "$root\THIRD_PARTY_NOTICES.md" "$portable\THIRD_PARTY_NOTICES.txt"
Copy-Item "$root\docs\PORTABLE.txt" "$portable\README.txt"
Compress-Archive $portable "$dist\PocketCam-Bridge-portable-x64.zip" -Force

Get-ChildItem $dist -File | Where-Object Extension -in '.exe', '.zip' | ForEach-Object {
    '{0}  {1}  {2:N1} MB' -f (Get-FileHash $_.FullName).Hash, $_.Name, ($_.Length / 1MB)
} | Tee-Object "$dist\SHA256SUMS.txt"
