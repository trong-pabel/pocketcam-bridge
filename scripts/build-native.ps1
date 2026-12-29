# Builds the virtual camera DLLs (64- and 32-bit) into app\native. Needs CMake and Visual Studio 2022 with C++.
param([string]$Out = $(if ($env:REPLAY_BUILD) { $env:REPLAY_BUILD } else { "$PSScriptRoot\..\target" }))
$ErrorActionPreference = 'Stop'
$root = Resolve-Path "$PSScriptRoot\.."
foreach ($a in @(@('x64', 'x64'), @('Win32', 'x86'))) {
    $b = Join-Path $Out "native\$($a[1])"
    cmake -S "$root\native" -B $b -G 'Visual Studio 17 2022' -A $a[0] -DREPLAY_FILTER=ON | Out-Null
    if ($LASTEXITCODE) { throw "CMake could not configure $($a[1])" }
    cmake --build $b --config Release --parallel --target replay_vcam -- /v:minimal /nologo
    if ($LASTEXITCODE) { throw "The $($a[1]) camera did not build" }
    $dst = New-Item -ItemType Directory -Force "$root\app\native\$($a[1])"
    $dll = Get-ChildItem $b -Recurse -Filter replay_vcam.dll | Select-Object -First 1
    Copy-Item $dll.FullName $dst -Force
}
