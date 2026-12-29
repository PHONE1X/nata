param(
    [string]$Version = "0.1.1",
    [switch]$SkipBuild
)
$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$bin = Join-Path $root "target\release"
if (-not $SkipBuild) {
    Push-Location $root
    try {
        cargo build --release --locked
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
    } finally {
        Pop-Location
    }
}
$exe = Join-Path $bin "nata-windows.exe"
if (-not (Test-Path $exe)) { throw "Не найден $exe — соберите проект или уберите -SkipBuild" }
$makensis = (Get-Command makensis.exe -ErrorAction SilentlyContinue).Source
if (-not $makensis) {
    foreach ($p in @("${env:ProgramFiles(x86)}\NSIS\makensis.exe", "$env:ProgramFiles\NSIS\makensis.exe")) {
        if (Test-Path $p) { $makensis = $p; break }
    }
}
if (-not $makensis) { throw "NSIS не найден: установите NSIS 3.x (https://nsis.sourceforge.io/)" }
$out = Join-Path $PSScriptRoot "dist"
New-Item -ItemType Directory -Force $out | Out-Null
& $makensis "/DVERSION=$Version" "/DROOT=$root" "/DBIN=$bin" "/DOUTDIR=$out" (Join-Path $PSScriptRoot "installer.nsi")
if ($LASTEXITCODE -ne 0) { throw "makensis failed" }
Write-Host "Готово: $(Join-Path $out "Nata-Windows-Setup-$Version.exe")"
