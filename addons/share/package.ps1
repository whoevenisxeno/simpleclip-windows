# Builds the Clip sharing package for the add-on shop into dist\share-addon,
# in the layout packaging\addons\publish.ps1 -Dist expects.
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
$root = (Resolve-Path "$here\..\..").Path
$out = Join-Path $root 'dist\share-addon'
$utf8 = New-Object Text.UTF8Encoding($false)

$cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
if (Test-Path $cargoBin) { $env:Path += ";$cargoBin" }

# Link libraries that let the add-on load FFmpeg only when something plays.
if (-not $env:FFMPEG_DIR) { throw 'Set FFMPEG_DIR to the FFmpeg development folder.' }
$oldFfmpeg = $env:FFMPEG_DIR
$env:FFMPEG_DIR = (& "$here\ffmpeg-delay.ps1" -From $oldFfmpeg -To (Join-Path $here 'target\ffmpeg-delay') | Select-Object -Last 1)

# Keeps the builder's user folder out of the program.
$oldFlags = $env:RUSTFLAGS
$env:RUSTFLAGS = "--remap-path-prefix=$env:USERPROFILE=~ --remap-path-prefix=$root=simpleclip"
$target = Join-Path $here 'target\package'
Push-Location $here
try {
    $ErrorActionPreference = 'Continue'
    & cargo build --release --locked --target-dir $target
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
    $ErrorActionPreference = 'Stop'
}
finally {
    Pop-Location
    $env:RUSTFLAGS = $oldFlags
    $env:FFMPEG_DIR = $oldFfmpeg
}

$manifest = [IO.File]::ReadAllText("$here\manifest.json")
$m = $manifest | ConvertFrom-Json
$version = (Select-String -Path "$here\Cargo.toml" -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
if ($m.version -ne $version) { throw "manifest.json says $($m.version) but Cargo.toml says $version." }

Remove-Item $out -Recurse -Force -ErrorAction SilentlyContinue
$packages = Join-Path $out 'packages'
$stage = Join-Path $out 'staging'
New-Item -ItemType Directory -Force $packages, $stage | Out-Null
Copy-Item (Join-Path $target 'release\sc-share.exe') $stage
[IO.File]::WriteAllText((Join-Path $stage 'manifest.json'), $manifest, $utf8)
Copy-Item "$here\SECURITY.md" $stage
$file = "$($m.name)-$version.zip"
$zip = Join-Path $packages $file
Compress-Archive -Path "$stage\*" -DestinationPath $zip
Remove-Item $stage -Recurse -Force

$entry = [pscustomobject][ordered]@{
    id      = $m.name
    title   = $m.title
    about   = $m.about
    version = $version
    min_app = $m.min_app
    url     = "https://raw.githubusercontent.com/whoevenisxeno/simpleclip-windows/addons/packages/$file"
    size    = [int64](Get-Item $zip).Length
    sha256  = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
}
$json = ConvertTo-Json -InputObject ([pscustomobject]@{ addons = [object[]]@($entry) }) -Depth 5
[IO.File]::WriteAllText((Join-Path $out 'catalog.json'), $json + "`n", $utf8)
Write-Host "Packaged $($m.name) $version ($($entry.size) bytes) in $out" -ForegroundColor Cyan
