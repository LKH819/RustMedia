# Measures how long files take to open. Medians of 10 runs of the release program (build it with scripts/build.ps1).
#   -File  opened with the program not running
#   -Then  opened after that in the same, running program
param([Parameter(Mandatory)][string]$File, [string]$Then, [int]$Runs = 10)
$ErrorActionPreference = 'Stop'
$program = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\target\release\rustmedia.exe'))
$arguments = "--mute --timings --exit-after-first-frame " + $(if ($Then) { "--then `"$Then`" " }) + "`"$File`""

function Get-Median([double[]]$values) {
    $sorted = @($values | Sort-Object); $middle = [int][Math]::Floor($sorted.Count / 2)
    if ($sorted.Count % 2) { $sorted[$middle] } else { ($sorted[$middle - 1] + $sorted[$middle]) / 2 }
}

$steps = [ordered]@{}
# (one run before counting, so the files and the program are in Windows' cache for every counted run)
foreach ($run in 0..$Runs) {
    $info = New-Object Diagnostics.ProcessStartInfo $program, $arguments
    $info.UseShellExecute = $false; $info.RedirectStandardOutput = $true
    $process = [Diagnostics.Process]::Start($info)
    $reading = $process.StandardOutput.ReadToEndAsync()
    if (-not $process.WaitForExit(15000)) { $process.Kill(); throw "run $run did not finish in 15 s" }
    if ($run -eq 0) { continue }
    $part = 'cold'; $start = 0.0; $seen = 0
    foreach ($line in $reading.Result -split "`r?`n") {
        if ($line -notmatch '^(.+?)  ([\d.]+) ms$') { continue }
        $name = $Matches[1]; $time = [double]$Matches[2]
        # A cold start counts from the process's creation, a second file from when it was asked for.
        if ($name -eq 'requested') { $seen++; if ($seen -eq 2) { $part = 'running'; $start = $time } }
        $key = "$part  $name"
        if (-not $steps.Contains($key)) { $steps[$key] = @() }
        $steps[$key] += $time - $start
    }
}
foreach ($key in $steps.Keys) {
    $values = $steps[$key]
    '{0,-28} {1,7:n1} ms   ({2:n1} to {3:n1})' -f $key, (Get-Median $values), ($values | Measure-Object -Minimum).Minimum, ($values | Measure-Object -Maximum).Maximum
}
