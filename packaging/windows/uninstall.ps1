[CmdletBinding()]
param(
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA 'Programs\SimpleClip'),
    [switch]$RemoveData
)
$ErrorActionPreference = 'Continue'

if (Test-Path "$InstallDir\sc.exe") { & "$InstallDir\sc.exe" quit 2>$null | Out-Null }
$running = { Get-Process scd, sc-gui -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$InstallDir\*" } }
& $running | Where-Object Name -eq 'sc-gui' | ForEach-Object { [void]$_.CloseMainWindow() }
# A clip still being saved gets time to finish.
& $running | Wait-Process -Timeout 25 -ErrorAction SilentlyContinue
& $running | Stop-Process -Force
Start-Sleep -Milliseconds 500

Remove-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name 'SimpleClip' -ErrorAction SilentlyContinue
Remove-Item "HKCU:\Software\Classes\AppUserModelId\SimpleClip" -Recurse -ErrorAction SilentlyContinue
Remove-Item (Join-Path ([Environment]::GetFolderPath('Programs')) 'SimpleClip.lnk') -ErrorAction SilentlyContinue

# Read and written as it is stored, so entries like %USERPROFILE%\bin stay that way.
$key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
$userPath = [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
if (($userPath -split ';') -contains $InstallDir) {
    $key.SetValue('Path', (($userPath -split ';' | Where-Object { $_ -and $_ -ne $InstallDir }) -join ';'), 'ExpandString')
    # Clearing a variable that isn't there only tells Windows that PATH changed.
    [Environment]::SetEnvironmentVariable('SimpleClipPath', $null, 'User')
}

$data = Join-Path $env:LOCALAPPDATA 'SimpleClip\data'
foreach ($addon in Get-ChildItem "$data\addons" -Directory -ErrorAction SilentlyContinue) {
    $exe = Join-Path $addon.FullName "sc-$($addon.Name).exe"
    if (-not (Test-Path $exe)) { continue }
    Get-Process "sc-$($addon.Name)" -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe } | Stop-Process -Force
    # These two would delete the keys and the transcripts.
    if ($addon.Name -notin 'share', 'transcribe') {
        Start-Process $exe '--uninstall' -WorkingDirectory $InstallDir -WindowStyle Hidden -Wait
    }
}
foreach ($folder in 'addons', 'logs', 'thumbs', 'update') {
    Remove-Item "$data\$folder" -Recurse -Force -ErrorAction SilentlyContinue
}

# Only SimpleClip's own files: the folder may have been picked with others in it.
$own = 'scd.exe', 'sc.exe', 'sc-gui.exe', 'avcodec-*.dll', 'avformat-*.dll', 'avutil-*.dll', 'swresample-*.dll', 'swscale-*.dll',
    'LICENSE', 'FFMPEG-LICENSE.txt', 'install.ps1', 'uninstall.ps1'
foreach ($name in $own) {
    Get-ChildItem -LiteralPath $InstallDir -Filter $name -File -ErrorAction SilentlyContinue | Remove-Item -Force
}
if (-not (Get-ChildItem -LiteralPath $InstallDir -Force -ErrorAction SilentlyContinue)) {
    Remove-Item -LiteralPath $InstallDir -Force -ErrorAction SilentlyContinue
}

if ($RemoveData) {
    Remove-Item (Join-Path $env:APPDATA 'SimpleClip') -Recurse -Force -ErrorAction SilentlyContinue
    Remove-Item (Join-Path $env:LOCALAPPDATA 'SimpleClip') -Recurse -Force -ErrorAction SilentlyContinue
    Write-Host 'Removed settings, transcripts and sharing keys. Clips in your Videos\SimpleClip folder were left alone.'
}
else {
    Write-Host 'Your clips, settings, bookmarks, notes, transcripts and sharing keys were kept.'
}
Write-Host 'SimpleClip removed.' -ForegroundColor Green
