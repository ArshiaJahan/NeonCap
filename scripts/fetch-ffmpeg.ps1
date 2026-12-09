# Places a GPL ffmpeg build where Tauri expects the sidecar:
#   src-tauri/binaries/ffmpeg-<target-triple>.exe
# Uses ffmpeg from PATH if present (unless -Download); otherwise downloads the gyan.dev
# "full" build. The build must include: libsvtav1, libx264, av1_nvenc/hevc_nvenc, hevc_qsv,
# hevc_amf, aac. CI always passes -Download so releases ship a known build.
param([switch]$Download)
$ErrorActionPreference = "Stop"
$root   = Split-Path -Parent $PSScriptRoot
$triple = (rustc -vV | Select-String "^host:").ToString().Split(" ")[1]
$dest   = Join-Path $root "src-tauri\binaries\ffmpeg-$triple.exe"
New-Item -ItemType Directory -Force (Split-Path $dest) | Out-Null

$onPath = Get-Command ffmpeg -ErrorAction SilentlyContinue
if ($onPath -and -not $Download) {
    Copy-Item $onPath.Source $dest -Force
    Write-Host "Copied $($onPath.Source) -> $dest"
} else {
    $zip = Join-Path $env:TEMP "ffmpeg-full.7z"
    $url = "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-full.7z"
    Write-Host "Downloading $url"
    Invoke-WebRequest $url -OutFile $zip
    $out = Join-Path $env:TEMP "ffmpeg-full"
    & 7z x $zip "-o$out" -y | Out-Null
    $exe = Get-ChildItem $out -Recurse -Filter ffmpeg.exe | Select-Object -First 1
    Copy-Item $exe.FullName $dest -Force
    Write-Host "Installed $($exe.FullName) -> $dest"
}
& $dest -hide_banner -encoders | Select-String "libsvtav1|av1_nvenc|hevc_nvenc|libx264" | ForEach-Object { $_.Line.Trim() }
