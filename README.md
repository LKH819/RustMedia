<img alt="RustMedia: a small and lightning fast media player for Windows and Mac. Written in Rust. Drawn as a RustMedia window playing a video of a sunset over mountains" src="assets/readme/cover.png" width="100%">

<p align="center">
  <b>A small and lightning fast media player.</b><br>
  Open a photo or a video, and see nothing else. The rest of the folder is an arrow key away.<br>
  One borderless window for both, written in Rust, for Windows and Mac.
</p>

<table align="center">
  <tr>
    <td align="center" valign="top" width="20%"><h3>12 MB</h3>for the program itself<br><sub>on Windows, plus mpv for videos</sub></td>
    <td align="center" valign="top" width="20%"><h3>0.2 s</h3>to open a 24-megapixel photo<br><sub>with the program not running</sub></td>
    <td align="center" valign="top" width="20%"><h3>8 ms</h3>to the next photo in the folder<br><sub>it was read ahead</sub></td>
    <td align="center" valign="top" width="20%"><h3>37 ms</h3>to the next video<br><sub>1080p, 60 frames a second</sub></td>
    <td align="center" valign="top" width="20%"><h3>0 %</h3>processor use<br><sub>while a photo is shown</sub></td>
  </tr>
</table>

<p align="center">
  <img alt="Windows 11, x64" src="https://img.shields.io/badge/Windows_11-x64-3d3d44?labelColor=232326">
  <img alt="macOS 13 or later, Apple silicon" src="https://img.shields.io/badge/macOS_13+-Apple_silicon-3d3d44?labelColor=232326">
  <img alt="Rust 1.96 or later" src="https://img.shields.io/badge/Rust-1.96+-3d3d44?labelColor=232326&logo=rust&logoColor=white">
  <img alt="Videos are played by mpv" src="https://img.shields.io/badge/video-mpv-3d3d44?labelColor=232326">
  <a href="LICENSE"><img alt="MIT license" src="https://img.shields.io/badge/license-MIT-3d3d44?labelColor=232326"></a>
</p>

<p align="center">
  <a href="https://github.com/LKH819/RustMedia/releases/latest/download/RustMediaPlayer-win-Setup.exe"><img alt="Download for Windows" src="assets/readme/button-windows.svg" height="44"></a>
  <a href="https://github.com/LKH819/RustMedia/releases/latest/download/RustMedia-mac.dmg"><img alt="Download for Mac" src="assets/readme/button-mac.svg" height="44"></a>
  <a href="https://github.com/LKH819/RustMedia/releases/latest/download/RustMediaPlayer-win-Portable.zip"><img alt="Portable zip" src="assets/readme/button-portable.svg" height="44"></a>
</p>

<p align="center">
  <a href="https://discord.gg/FhTHC6fVqA"><img alt="Join the Discord" src="assets/readme/button-discord.svg" height="44"></a>
  <a href="https://buymeacoffee.com/lkhgames"><img alt="Buy me a coffee" src="assets/readme/button-coffee.svg" height="44"></a>
</p>

<table>
  <tr>
    <td width="33%" valign="top">
      <b>Out of the way</b><br>
      No borders, no toolbars, no library to set up. The title bar and controls show when the mouse moves, and fade 1.5 seconds
      after it stops.
    </td>
    <td width="33%" valign="top">
      <b>Photos and videos alike</b><br>
      The same window, keys and mouse for both, in the order File Explorer sorts names. The next file is ready before you ask
      for it.
    </td>
    <td width="33%" valign="top">
      <b>Free and private</b><br>
      No account, no ads, and it reports nothing to anyone. It never changes your files. MIT licensed, every line here to read.
    </td>
  </tr>
</table>

<img alt="RustMedia playing a video, the second of three files in its folder. The title bar, with a button that rotates, and the controls lie over the picture: jump back and forward, pause, the timeline, the volume, the speed and fullscreen" src="assets/readme/video.jpg" width="100%">

<sub>A video, just after the mouse moved. 1.5 seconds later only the picture is left.</sub>

## What it does

- **Images.** JPEG, PNG, WebP, GIF (moving ones too), BMP, TIFF and ICO by itself. HEIC, AVIF, camera RAW and everything else
  that Windows has a decoder for, through Windows. Colour profiles and the camera's orientation are applied.
- **Videos.** Everything [mpv](https://mpv.io) plays, decoded by the graphics card where it can. Audio and subtitle tracks,
  subtitle files beside the video, speeds from 0.25 to 4, looping.
- **Folders.** Previous and next in File Explorer's order, kept up to date while files come and go.
- **Zoom and rotate.** Photos and videos both. Zoom goes towards the mouse, dragging moves the picture, and a button in the title
  bar turns it. Only the view turns, never the file.
- **Your mouse and keys, your way.** Choose what a click, the wheel and the side buttons do, and the key for everything else.
- **Windows.** In "Open with" and, if you choose it, the default for your photos and videos.

<img alt="RustMedia showing a photo of the moon over mountains; the title bar gives its name, its size of 1600 x 900, the zoom of 80 percent and its place in the folder, 3 of 3" src="assets/readme/photo.jpg" width="100%">

## Install

**On Windows:** [download RustMediaPlayer-win-Setup.exe](https://github.com/LKH819/RustMedia/releases/latest/download/RustMediaPlayer-win-Setup.exe)
(about 60 MB) and open it. It installs for you only, without questions and without administrator rights.

If Windows says "Windows protected your PC", click **More info**, then **Run anyway**: the installer is not code-signed yet.

**On a Mac** (Apple silicon, macOS 13 or later):
[download RustMedia-mac.dmg](https://github.com/LKH819/RustMedia/releases/latest/download/RustMedia-mac.dmg), open it, and drag
RustMedia into Applications. It is not signed by Apple, so macOS stops it the first time you open it. Then go to System Settings ›
Privacy & Security, scroll down and click **Open Anyway**. Its differences are under [On a Mac](#on-a-mac).

**To open files with a double-click** on Windows, press **Choose default apps** in RustMedia's empty window or in its settings.
Only you can choose that, on Windows' own page.

<details>
<summary><b>Portable, updating, another folder, uninstalling</b></summary>

- **Portable:** the
  [zip](https://github.com/LKH819/RustMedia/releases/latest/download/RustMediaPlayer-win-Portable.zip) runs without installing.
  Extract all of it into a folder you will keep, and open `RustMedia.exe` there. **Choose default apps** works in it too: it adds
  this copy to Windows' list of apps first. After moving the folder, press it once more, and what you chose works again.
- **Updating:** RustMedia updates itself, installed or portable. After you close it, and at most once a day, it looks here for a
  newer version, downloads it, and puts it in place once no window has been open for half a minute. Your settings and defaults
  stay. **Check for updates** in the settings, under **General**, looks and downloads at once, and says what it found. To do it all
  yourself, turn off **Auto-update** there, and run a newer installer, or extract a newer zip over the old folder. Version 0.1.0
  cannot update itself yet, so the step from there is yours.
- **Another folder:** it goes into `%LOCALAPPDATA%\RustMediaPlayer`, or elsewhere with
  `RustMediaPlayer-win-Setup.exe --installto <folder>`.
- **Uninstall** it like any app, from Windows' Settings › Apps. That removes its file types, your settings and everything else it
  wrote. For the portable copy, run `current\rustmedia.exe --veloapp-uninstall` in its folder, which does the same, and then delete
  the folder.

</details>

## On a Mac

The same program, with a Mac's habits:

- <kbd>Cmd</kbd> takes the place of <kbd>Ctrl</kbd>: <kbd>Cmd</kbd> + <kbd>,</kbd> for the settings, <kbd>Cmd</kbd> + scroll to
  zoom. <kbd>Cmd</kbd> + <kbd>W</kbd> and <kbd>Cmd</kbd> + <kbd>Q</kbd> close it.
- Pinching on the touchpad zooms.
- There is one window. A file opened from Finder replaces the one that is shown.
- HEIC, AVIF, camera RAW and everything else that Preview opens are read by macOS.
- To make it the default, select a file in Finder, press <kbd>Cmd</kbd> + <kbd>I</kbd>, choose RustMedia under **Open with**, and
  press **Change All**.
- It does not update itself, and never uses the network. **Check for updates** in the settings opens the download page in your
  browser: download a newer version there, and replace the one in Applications.
- It keeps your settings in `~/Library/Application Support/RustMedia` and mpv's graphics code in `~/Library/Caches/RustMedia`.

## Keys and mouse

Open a file with RustMedia, drop one on its window, or run `rustmedia.exe <file>`.

These are the keys at first. The tab **Keys** in the settings changes any of them but <kbd>Esc</kbd>: click a key, then press the
new one, with <kbd>Ctrl</kbd>, <kbd>Alt</kbd> or <kbd>Shift</kbd> if you like. A key that was taken moves to its new action.

| Key | Image | Video |
|---|---|---|
| <kbd>←</kbd> <kbd>→</kbd> | previous, next file | previous, next file |
| <kbd>Shift</kbd> + <kbd>←</kbd> <kbd>→</kbd> | | jump back, forward |
| <kbd>↑</kbd> <kbd>↓</kbd> | zoom | volume |
| <kbd>Space</kbd> | | play or pause |
| <kbd>0</kbd> <kbd>1</kbd> | fit the window, actual size | |
| <kbd>R</kbd>, <kbd>Shift</kbd> + <kbd>R</kbd> | rotate right, left | rotate right, left |
| <kbd>A</kbd> <kbd>S</kbd> | | next audio track, next subtitle |
| <kbd>M</kbd> | | sound off, on |
| <kbd>[</kbd> <kbd>]</kbd> | | slower, faster |
| <kbd>F</kbd> | fullscreen | fullscreen |
| <kbd>Esc</kbd> | leave fullscreen, then close | leave fullscreen, then close |
| <kbd>Ctrl</kbd> + <kbd>,</kbd> | settings | settings |

The mouse does the same for images and videos, and the settings change any of it:

| Mouse | At first | Can also be |
|---|---|---|
| Click | play or pause | nothing |
| Double-click | fullscreen | fit / actual size, play or pause, next file, mute, close, nothing |
| Middle-click | fit / actual size | the same as a double-click |
| Scroll | previous, next file | zoom, volume, jump back / forward, nothing |
| <kbd>Ctrl</kbd> + scroll | zoom | the same as scrolling |
| Side buttons | previous, next file | jump back / forward, nothing |

Dragging moves a zoomed picture, and otherwise the window. Scrolling on the volume always changes the volume.

<img alt="The settings, open over a video, with the tabs Playback, Mouse, Keys and General. Keys is open: a list of what each key does, such as R to rotate right, and each can be changed" src="assets/readme/settings.jpg" width="100%">

<details>
<summary><b>The other settings</b></summary>

- **Audio and subtitles** of the open video.
- **Jump:** 5 seconds at first, 3 to 60. The two buttons beside play, the keys and the mouse all use it.
- **Loop videos:** off at first, so they stop at their end.
- **Startup size:** as large as the file (at first), the same as last time, maximized, or fullscreen.
- **Auto-update:** on at first. Off means that RustMedia uses the network only when you press **Check for updates**.
- **Check for updates**, beside the version: looks for a newer one now, downloads it, and installs it after you close RustMedia.
- **Reset to defaults** resets the open tab only.

A window opens where the last one was closed, on the same screen. It opens in the middle until you have moved one, and when that
screen is no longer connected. The volume, and whether the sound is off, are remembered too.

</details>

## How fast, and how small

| | Measured | Goal |
|---|--:|--:|
| Photo, program not running | **209 to 228 ms** | under 300 ms |
| Another photo, not read ahead | **75 ms** | under 100 ms |
| The next photo in the folder, read ahead | **8 ms** | the next screen refresh |
| First video after a photo | **137 ms** | under 200 ms |
| The next video | **37 ms** | under 200 ms |
| Video, program not running | **341 ms** | |
| Processor use while a photo is shown | **0** | 0 |

The program is 12 MB on Windows. With mpv, which plays the videos, the download is 52 MB as a zip and 59 MB as an installer. On a Mac
it is 21 MB in all.

<details>
<summary><b>How it was measured</b></summary>

Medians of 10 runs with [`scripts/bench.ps1`](scripts/bench.ps1), on one machine: Core i9-13900K, GeForce RTX 4090, Windows 11,
December 2026. The files are on a local disk and already in Windows' cache. The photos are 24-megapixel JPEGs, the videos H.264 at
1920 x 1080 and 60 frames a second.

Of the time from a cold start, about 180 ms are Windows loading the graphics card's driver.

`rustmedia.exe --timings <file>` prints how long each step of opening took on your own PC.

On a MacBook Pro with M1 Max, macOS 27, with [`scripts/bench.sh`](scripts/bench.sh) and files of the same kinds, in the table's order:
237, 88, 9, 178, 50 and 365 ms.

</details>

## What it reads and writes

RustMedia never changes your files, and reports nothing to anyone. It uses the network only to update itself: at most once a day it
asks GitHub for the newest version. GitHub sees your IP address then, as with any download, and nothing else about you or your
computer. With **Auto-update** off, it asks only when you press **Check for updates**, and otherwise uses no network at all.

It writes these things, and all can be deleted at any time:

- your settings, in `%APPDATA%\RustMedia\settings.toml`, once you change one, the volume, or where the window is;
- mpv's translated graphics code, about 60 KB in `%LOCALAPPDATA%\RustMedia\shaders`, so that later starts are faster;
- the newest version (about 50 MB) and when it last looked for one, in the folder `packages` beside the program;
- what the updater did, in `%LOCALAPPDATA%\velopack`.

The installer also enters its file types into your own part of the registry, under `Software\Classes` and `Software\RustMedia`. The
portable copy does so only when you press **Choose default apps**.
Uninstalling removes all of it, except that last small log.

## Build from source

You need [Rust](https://rustup.rs) 1.96 or later with the MSVC tools, on 64-bit Windows.

```powershell
git clone https://github.com/LKH819/RustMedia
cd RustMedia
powershell -ExecutionPolicy Bypass -File scripts\build.ps1
```

This downloads the pinned mpv library (checked by its hash), builds the program, and puts both in `target\release`. The program only
needs `rustmedia.exe` and `libmpv-2.dll` side by side; without the second one, images still work.

On a Mac with Apple silicon you need Rust and Xcode's command line tools (`xcode-select --install`):

```bash
git clone https://github.com/LKH819/RustMedia
cd RustMedia
scripts/package.sh
```

This downloads the pinned parts of mpv and FFmpeg's source (all checked by their hashes), builds them and the program, and leaves a
disk image in `dist`. Open it and drag RustMedia into Applications.

<details>
<summary><b>The installer, the tests, and where things are</b></summary>

`scripts\package.ps1` builds the installer and the portable zip into `dist`. It also needs the
[.NET SDK](https://dotnet.microsoft.com/download), for the tool of [Velopack](https://velopack.io), which it downloads.
`cargo test` runs the tests.

| | |
|---|---|
| `src/app.rs` | the window and its events, with [winit](https://github.com/rust-windowing/winit) |
| `src/session.rs` | the open file, and moving through its folder |
| `src/keys.rs` | the shortcut keys |
| `src/image/` | decoding images on other threads, and reading ahead |
| `src/video/` | mpv, controlled from a thread of its own |
| `src/gpu/` | drawing with Direct3D 11, or OpenGL on a Mac |
| `src/ui.rs` | the title bar, controls and settings, with [egui](https://github.com/emilk/egui) |
| `src/platform/` | what is particular to Windows and to the Mac |

</details>

## Status

This is version 0.5. The Mac version does not update itself. On Windows a second file still opens a second window.
That comes next.

Found a bug, or missing something? [Open an issue](https://github.com/LKH819/RustMedia/issues). To change the code yourself, see
[CONTRIBUTING.md](CONTRIBUTING.md).

## License

MIT, see [LICENSE](LICENSE).

Videos are played by libmpv, a separate and unchanged library under the
[GNU Lesser General Public License 2.1 or later](https://github.com/mpv-player/mpv/blob/master/LICENSE.LGPL), which you can replace
with another build. The version used is commit [`af4a2cd749`](https://github.com/mpv-player/mpv/commit/af4a2cd749), built by
[zhongfly/mpv-winbuild](https://github.com/zhongfly/mpv-winbuild) without GPL parts. It contains FFmpeg under version 3 of that
license. The Mac version's mpv is 0.42 from [MPVKit](https://github.com/mpvkit/MPVKit), also without GPL parts, with FFmpeg 9.1 built
by `scripts/fetch-mpv.sh`. The folder [`licences`](licences) has the texts, and an installed copy has those of every library in the
program.
