# Downloads the pinned mpv library (LGPL build) into vendor/mpv, and stops if it is not exactly the expected file.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue' # (Windows PowerShell's progress bar slows a download down many times over)
$url = 'https://github.com/zhongfly/mpv-winbuild/releases/download/2026-12-24-af4a2cd749/mpv-dev-lgpl-x86_64-20261224-git-af4a2cd749.7z'
$sha256 = '5ab4db003d5f4b36f51c73ca6260df5b7f84de719239f05c30d5dd7b860dd51a'

$vendor = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\vendor\mpv'))
$target = Join-Path $vendor 'windows-x64'
if (Test-Path (Join-Path $target 'libmpv-2.dll')) { "mpv is already in $target"; exit 0 }
New-Item -ItemType Directory -Force $target | Out-Null

$archive = Join-Path $vendor 'mpv-windows-x64.7z'
Invoke-WebRequest -UseBasicParsing $url -OutFile $archive
$actual = (Get-FileHash $archive -Algorithm SHA256).Hash
if ($actual -ne $sha256) {
    Remove-Item $archive
    throw "The downloaded mpv has the wrong hash: $actual"
}
& "$env:SystemRoot\System32\tar.exe" -xf $archive -C $target
if ($LASTEXITCODE -ne 0) { throw 'mpv could not be extracted' }
Remove-Item $archive
Get-ChildItem $target -Recurse -File | Select-Object @{ n = 'File'; e = { $_.FullName.Substring($target.Length) } }, Length | Format-Table -AutoSize
