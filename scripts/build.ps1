# Builds the release program and puts mpv beside it, so target\release\rustmedia.exe runs as it is.
$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
& (Join-Path $PSScriptRoot 'fetch-mpv.ps1')
# The compiler writes where each library lies into the program, and with that the name of whoever builds it. This shortens it.
# (added to the flags in .cargo\config.toml, which RUSTFLAGS would replace)
$libraries = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$flags = "target.x86_64-pc-windows-msvc.rustflags=['--remap-path-prefix=$libraries=cargo']"
Push-Location $root
try { cargo build --release --config $flags; if ($LASTEXITCODE -ne 0) { throw 'the build failed' } } finally { Pop-Location }
$beside = Join-Path $root 'target\release\libmpv-2.dll'
if (-not (Test-Path $beside)) {
    # (a hard link: the library is 100 MB, and this way it is on the disk once)
    New-Item -ItemType HardLink -Path $beside -Target (Join-Path $root 'vendor\mpv\windows-x64\libmpv-2.dll') | Out-Null
}
"Built $root\target\release\rustmedia.exe"
