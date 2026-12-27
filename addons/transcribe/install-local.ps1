# Installs this build into your own SimpleClip, without publishing anything.
# -Model is the folder of sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8. It is only needed the first time.
# Remove it again from SimpleClip > Settings > Add-ons.
param([string]$Model)
$ErrorActionPreference = 'Stop'
$addons = if ($env:SC_ADDONS_DIR) { $env:SC_ADDONS_DIR } else { Join-Path $env:LOCALAPPDATA 'SimpleClip\data\addons' }
$to = Join-Path $addons 'transcribe'
$models = Join-Path $to 'model'
$exe = Join-Path $to 'sc-transcribe.exe'

Push-Location $PSScriptRoot
try {
    $ErrorActionPreference = 'Continue'
    & cargo build --release --locked
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
    $ErrorActionPreference = 'Stop'
}
finally { Pop-Location }

New-Item -ItemType Directory -Force $models | Out-Null
foreach ($name in 'encoder.int8.onnx', 'decoder.int8.onnx', 'joiner.int8.onnx', 'tokens.txt') {
    $file = Join-Path $models $name
    if (Test-Path $file) { continue }
    if (-not $Model) { throw "$name is missing. Pass -Model <folder with the speech model>." }
    $from = (Resolve-Path (Join-Path $Model $name)).Path
    try { New-Item -ItemType HardLink -Path $file -Target $from | Out-Null }
    catch { Copy-Item $from $file }
}
$voice = Join-Path $models 'silero_vad.onnx'
if (-not (Test-Path $voice)) {
    $part = "$voice.part"
    [Net.ServicePointManager]::SecurityProtocol = 'Tls12'
    Invoke-WebRequest -UseBasicParsing 'https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/silero_vad.onnx' -OutFile $part
    if ((Get-FileHash $part -Algorithm SHA256).Hash -ne '9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6') {
        Remove-Item $part
        throw 'The voice detector download does not match its checksum.'
    }
    Move-Item $part $voice
}

# Without its manifest SimpleClip lets go of the add-on, and starts it again when the manifest is back.
Remove-Item (Join-Path $to 'manifest.json') -ErrorAction SilentlyContinue
Get-Process sc-transcribe -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe } | Stop-Process -Force
for ($i = 0; ; $i++) {
    try { Copy-Item "$PSScriptRoot\target\release\sc-transcribe.exe" $exe -Force; break }
    catch { if ($i -ge 20) { throw }; Start-Sleep -Milliseconds 250 }
}
Copy-Item "$PSScriptRoot\manifest.json" $to
Write-Host "Installed into $to. SimpleClip starts it within a few seconds." -ForegroundColor Green
