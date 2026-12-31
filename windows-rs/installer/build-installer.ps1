param(
    [string]$Version = "0.3.0",
    [switch]$SkipBuild
)
$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$bin = Join-Path $root "target\release"
if (-not $SkipBuild) {
    Push-Location $root
    try {
        $models = Join-Path $root "target\bundle-models"
        cargo run --release --locked --example install_models -- $models
        if ($LASTEXITCODE -ne 0) { throw "TinyASR download/verification failed" }
        $previous = $env:DIKTOCLICK_MODELS
        $env:DIKTOCLICK_MODELS = $models
        try { cargo build --release --locked --features bundled }
        finally { $env:DIKTOCLICK_MODELS = $previous }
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
Write-Host "Готово: $(Join-Path $out "DiktoClick-Setup-$Version.exe")"
