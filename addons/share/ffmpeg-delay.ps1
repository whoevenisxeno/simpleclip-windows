# Makes a copy of an FFmpeg development folder whose link libraries are in
# Microsoft's own format, which is what lets the add-on load FFmpeg only when
# something is played. Prints the folder to use as FFMPEG_DIR.
param([Parameter(Mandatory)][string]$From, [Parameter(Mandatory)][string]$To)
$ErrorActionPreference = 'Stop'
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vs = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
$lib = Get-ChildItem "$vs\VC\Tools\MSVC\*\bin\Hostx64\x64\lib.exe" | Sort-Object FullName | Select-Object -Last 1
if (-not $lib) { throw 'lib.exe from the Visual Studio C++ tools was not found.' }
New-Item -ItemType Directory -Force "$To\lib", "$To\bin" | Out-Null
Copy-Item "$From\include" $To -Recurse -Force
Copy-Item "$From\bin\*.dll" "$To\bin" -Force
foreach ($def in Get-ChildItem "$From\lib\*.def") {
    $name = $def.BaseName -replace '-\d+$', ''
    & $lib.FullName /nologo /machine:x64 "/def:$($def.FullName)" "/name:$($def.BaseName).dll" "/out:$To\lib\$name.lib" | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "lib.exe failed for $name" }
}
Write-Output $To
