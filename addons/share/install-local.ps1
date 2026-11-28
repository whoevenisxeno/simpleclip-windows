# Installs this build into your own SimpleClip, without publishing anything.
# Remove it again from SimpleClip > Settings > Add-ons.
$ErrorActionPreference = 'Stop'
& "$PSScriptRoot\package.ps1"
$root = (Resolve-Path "$PSScriptRoot\..\..").Path
$zip = Get-ChildItem (Join-Path $root 'dist\share-addon\packages\share-*.zip') | Select-Object -First 1
$addons = if ($env:SC_ADDONS_DIR) { $env:SC_ADDONS_DIR } else { Join-Path $env:LOCALAPPDATA 'SimpleClip\data\addons' }
$to = Join-Path $addons 'share'
if (Test-Path $to) {
    try { Remove-Item $to -Recurse -Force }
    catch { throw 'Close the Clip sharing window first.' }
}
New-Item -ItemType Directory -Force $to | Out-Null
Expand-Archive $zip.FullName -DestinationPath $to
Write-Host "Installed into $to. In SimpleClip 7.7.0 and later, Sharing is under Clips. Older versions have a button on Home." -ForegroundColor Green
