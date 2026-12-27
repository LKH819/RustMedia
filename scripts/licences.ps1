# Collects the licences of everything RustMedia is made of into one folder. Stops when a library has none.
param([Parameter(Mandatory)][string]$To)
$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
New-Item -ItemType Directory -Force $To | Out-Null
Copy-Item (Join-Path $root 'licences\*.txt') $To
# (its own, beside those of the others)
Copy-Item (Join-Path $root 'LICENSE') (Join-Path $To 'rustmedia.txt')

Push-Location $root
try {
    # Only what ends up in the program: not what builds or tests it.
    $used = cargo tree --locked -e normal --target x86_64-pc-windows-msvc --prefix none -f '{p}|{l}|{r}'
    if ($LASTEXITCODE -ne 0) { throw 'cargo tree failed' }
    $about = cargo metadata --locked --format-version 1 --filter-platform x86_64-pc-windows-msvc
    if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed' }
} finally { Pop-Location }
$folders = @{}
foreach ($package in ($about | ConvertFrom-Json).packages) { $folders["$($package.name) v$($package.version)"] = Split-Path $package.manifest_path }

$text = New-Object Text.StringBuilder
[void]$text.AppendLine("RustMedia contains these libraries and fonts. Where a licence offers a choice, any of its parts may be chosen.")
$count = 0
foreach ($line in $used | ForEach-Object { $_ -replace ' \(\*\)$', '' -replace ' \(proc-macro\)', '' } | Sort-Object -Unique) {
    $name, $licence, $source = $line.Split('|')
    if ($name -like 'rustmedia *') { continue }
    $folder = $folders[$name]
    if (-not $folder) { throw "cargo does not say where $name is" }
    $files = @(Get-ChildItem $folder -File | Where-Object { $_.Name -match '^(licen[cs]e|copying|notice|unlicense|copyright)' })
    $files += @(Get-ChildItem (Join-Path $folder 'fonts') -File -Filter *.txt -ErrorAction SilentlyContinue)
    # Some are published without their licence. Its text, from the project itself, is in licences\crates.
    if ($name -match '^(egui|epaint|epaint_default_fonts|emath|ecolor) ') { $files += Get-Item (Join-Path $root 'licences\crates\egui.txt') }
    $own = Join-Path $root "licences\crates\$($name.Split(' ')[0]).txt"
    if (($name -notlike 'egui *') -and (Test-Path $own)) { $files += Get-Item $own }
    if (-not $files) { throw "$name has no licence file: put its text into licences\crates" }
    [void]$text.AppendLine().AppendLine('=' * 100).AppendLine("$name    $licence    $source")
    foreach ($file in $files) { [void]$text.AppendLine().AppendLine("--- $($file.Name)").AppendLine([IO.File]::ReadAllText($file.FullName).Trim()) }
    $count++
}
[IO.File]::WriteAllText((Join-Path $To 'libraries.txt'), $text.ToString())
"Licences of $count libraries and mpv are in $To"
