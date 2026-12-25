# RustMedia

A small, fast viewer for images and videos on Windows. It opens a file in a plain window without borders, browses through the
rest of the folder, and gets out of the way: the title bar and controls show when the mouse moves, and fade after 1.5 seconds.

- **Images:** JPEG, PNG, WebP, GIF (moving ones too), BMP, TIFF and ICO by itself. HEIC, AVIF, camera RAW and everything else
  that Windows has a decoder for through Windows. Colour profiles and the camera's orientation are applied.
- **Videos:** everything [mpv](https://mpv.io) plays, decoded by the graphics card where it can. Audio and subtitle tracks,
  subtitle files beside the video, speeds from 0.25 to 4.
- **Folders:** in the same order as Windows Explorer sorts names, kept up to date while files come and go.

There is no installer yet, a second file opens a second window, and it does not run on a Mac yet. Those come next.

## Use

```
rustmedia.exe <file>
```

A file can also be dropped on the window.

| Key | Image | Video |
|---|---|---|
| Left, Right | previous, next file | previous, next file |
| Shift + Left, Right | | 5 seconds back, forward |
| Up, Down | zoom | volume |
| Space | | play or pause |
| 0, 1 | fit the window, actual size | |
| R, Shift + R | rotate | |
| A, S | | next audio track, next subtitle |
| M | | sound off, on |
| [ and ] | | slower, faster |
| F | fullscreen | fullscreen |
| Esc | leave fullscreen, then close | leave fullscreen, then close |

Ctrl + , opens the settings.

With the mouse, the same for images and videos. The gear in the title bar changes any of it:

| Mouse | At first | Can also be |
|---|---|---|
| Click | play or pause | nothing |
| Double-click | fullscreen | fit / actual size, play or pause, next file, mute, close, nothing |
| Middle-click | fit / actual size | the same as a double-click |
| Scroll | previous, next file | zoom, volume, jump 5 seconds, nothing |
| Ctrl + scroll | zoom | the same as scrolling |
| Side buttons | previous, next file | jump 5 seconds, nothing |

A zoomed picture or video is moved by dragging it.

The settings also have the startup size: as large as the file (at first), the same as last time, maximized, or fullscreen. The choices are kept in `%APPDATA%\RustMedia\settings.toml`.
Dragging moves a zoomed image, and otherwise the window.

## Speed

Medians of 10 runs with `scripts/bench.ps1`, on a Core i9-13900K with a GeForce RTX 4090, Windows 11, files on a local disk and
already in Windows' cache. The photos are 24-megapixel JPEGs, the videos H.264 at 1920 x 1080 and 60 frames a second.

| | Measured | Goal |
|---|---|---|
| Photo, program not running | 209 to 228 ms | under 300 ms |
| Another photo, not read ahead | 75 ms | under 100 ms |
| The next photo in the folder, read ahead | 8 ms | the next screen refresh |
| First video after a photo | 137 ms | under 200 ms |
| The next video | 37 ms | under 200 ms |
| Video, program not running | 341 ms | |
| Processor use while a photo is shown | 0 | 0 |

Of the time from a cold start, about 180 ms are Windows loading the graphics card's driver.

## Build

Needs [Rust](https://rustup.rs) 1.96 or later with the MSVC tools, on 64-bit Windows.

```
powershell -ExecutionPolicy Bypass -File scripts\build.ps1
```

This downloads the pinned mpv library (checked by its hash), builds the program, and puts both in `target\release`. The program
only needs `rustmedia.exe` and `libmpv-2.dll` side by side; without the second one, images still work.

`cargo test` runs the tests. `rustmedia.exe --timings <file>` prints how long each step of opening took.

## What it reads and writes

It never changes your files, uses no network, and reports nothing to anyone. It writes two things:
your settings, in `%APPDATA%\RustMedia\settings.toml`, once you change one, and mpv's translated graphics code, about 60 KB in
`%LOCALAPPDATA%\RustMedia\shaders`, so that later starts are faster. Both can be deleted at any time.

## mpv

Videos are played by libmpv, under the
[GNU Lesser General Public License 2.1 or later](https://github.com/mpv-player/mpv/blob/master/LICENSE.LGPL). It is a separate,
unchanged library that can be replaced by another build. The version used is commit
[`af4a2cd749`](https://github.com/mpv-player/mpv/commit/af4a2cd749), built by
[zhongfly/mpv-winbuild](https://github.com/zhongfly/mpv-winbuild) without GPL parts.
