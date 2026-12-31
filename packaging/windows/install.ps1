[CmdletBinding()]
param(
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA 'Programs\SimpleClip'),
    [switch]$NoAutostart,
    [switch]$NoLaunch,
    [switch]$NoPath
)
$ErrorActionPreference = 'Stop'
$src = $PSScriptRoot
if (-not (Test-Path "$src\scd.exe")) { throw "scd.exe not found next to install.ps1 - run this from the dist\SimpleClip folder." }

$ErrorActionPreference = 'Continue'
if (Test-Path "$InstallDir\sc.exe") { & "$InstallDir\sc.exe" quit 2>$null | Out-Null }
$ErrorActionPreference = 'Stop'
$running = { Get-Process scd, sc-gui -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$InstallDir\*" } }
& $running | Where-Object Name -eq 'sc-gui' | ForEach-Object { [void]$_.CloseMainWindow() }
# A clip still being saved gets time to finish.
& $running | Wait-Process -Timeout 25 -ErrorAction SilentlyContinue
& $running | Stop-Process -Force
Start-Sleep -Milliseconds 500

New-Item -ItemType Directory -Force $InstallDir | Out-Null
Get-ChildItem $src -File | Where-Object { $_.Name -ne 'install.ps1' } | Copy-Item -Destination $InstallDir -Force
Copy-Item "$src\install.ps1" $InstallDir -Force
Write-Host "Installed to $InstallDir"

$shell = New-Object -ComObject WScript.Shell
$lnk = $shell.CreateShortcut((Join-Path ([Environment]::GetFolderPath('Programs')) 'SimpleClip.lnk'))
$lnk.TargetPath = "$InstallDir\sc-gui.exe"
$lnk.WorkingDirectory = $InstallDir
$lnk.Description = 'SimpleClip instant replay'
$lnk.Save()

if (-not $NoPath) {
    # Read and written as it is stored, so entries like %USERPROFILE%\bin stay that way.
    $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
    $userPath = [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
    if (($userPath -split ';') -notcontains $InstallDir) {
        $key.SetValue('Path', "$($userPath.TrimEnd(';'));$InstallDir".TrimStart(';'), 'ExpandString')
        # Clearing a variable that isn't there only tells Windows that PATH changed.
        [Environment]::SetEnvironmentVariable('SimpleClipPath', $null, 'User')
        Write-Host "Added $InstallDir to your PATH (open a new terminal to use 'sc')."
    }
}

if ($NoAutostart) {
    # The app starts with Windows unless its settings say otherwise.
    $config = Join-Path $env:APPDATA 'SimpleClip\config\config.toml'
    $settings = if (Test-Path $config) { [IO.File]::ReadAllText($config) } else { "[general]`nautostart = false`n" }
    New-Item -ItemType Directory -Force (Split-Path $config) | Out-Null
    [IO.File]::WriteAllText($config, ($settings -replace '(?m)^autostart = true', 'autostart = false'))
    Remove-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name 'SimpleClip' -ErrorAction SilentlyContinue
}
else {
    Set-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name 'SimpleClip' -Value "`"$InstallDir\scd.exe`""
    Write-Host 'SimpleClip will start when you sign in (switch it off from the tray icon).'
}

if (-not $NoLaunch) {
    Start-Process "$InstallDir\scd.exe"
    Start-Sleep -Seconds 1
    Start-Process "$InstallDir\sc-gui.exe"
}
Write-Host 'SimpleClip is installed. Press Alt+F10 to save a clip.' -ForegroundColor Green
