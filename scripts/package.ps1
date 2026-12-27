# Builds the installer and the zip into dist\. Needs the .NET SDK, for Velopack's tool. The version is the one in Cargo.toml.
# A release on GitHub needs the installer, the zip, the .nupkg and releases.win.json: copies out there update themselves with the last two.
$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
# (the same as in Cargo.toml)
$velopack = '1.2.161'
$version = [regex]::Match([IO.File]::ReadAllText((Join-Path $root 'Cargo.toml')), '(?m)^version = "(.+)"').Groups[1].Value
if (-not $version) { throw 'Cargo.toml has no version' }

$vpk = Join-Path $root "vendor\vpk-$velopack\vpk.exe"
if (-not (Test-Path $vpk)) {
    dotnet tool install vpk --version $velopack --tool-path (Split-Path $vpk)
    if ($LASTEXITCODE -ne 0) { throw "Velopack's tool could not be downloaded" }
}
& (Join-Path $PSScriptRoot 'build.ps1')

# What gets installed, and nothing else that lies around in target\release.
$files = Join-Path $root 'target\package'
if (Test-Path $files) { Remove-Item -Recurse -Force $files }
New-Item -ItemType Directory $files | Out-Null
Copy-Item (Join-Path $root 'target\release\rustmedia.exe'), (Join-Path $root 'vendor\mpv\windows-x64\libmpv-2.dll') $files
& (Join-Path $PSScriptRoot 'licences.ps1') -To (Join-Path $files 'licences')

# RustMediaPlayer is also in src\platform\windows\install.rs. It names the folder, so it can never change.
$dist = Join-Path $root 'dist'
# Velopack does not make a version again that is there. Only what it made itself is removed.
if (Test-Path $dist) { Get-ChildItem $dist -File | Where-Object { $_.Name -match '^(RustMediaPlayer-.+|RELEASES|(assets|releases)\.win\.json)$' } | Remove-Item }
& $vpk pack --packId RustMediaPlayer --packVersion $version --packDir $files --mainExe rustmedia.exe --packTitle RustMedia `
    --packAuthors LKH819 --icon (Join-Path $root 'assets\rustmedia.ico') --shortcuts StartMenuRoot --runtime win-x64 --outputDir $dist
if ($LASTEXITCODE -ne 0) { throw 'packing failed' }
Get-ChildItem $dist -File | Select-Object Name, @{ n = 'MB'; e = { [Math]::Round($_.Length / 1MB, 1) } } | Format-Table -AutoSize
