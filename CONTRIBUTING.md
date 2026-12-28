# Contributing

Bug reports, ideas and pull requests are welcome.

## Reporting a bug

[Open an issue](https://github.com/LKH819/RustMedia/issues/new/choose) with what you did, what happened, and what you expected. If
one particular file causes it, say its format, and attach it only if you are happy for everyone to see it.

## Changing the code

For anything larger than a fix, open an issue first, so that nobody writes something that does not fit.

1. Build it once with `scripts\build.ps1`, or `scripts/build.sh` on a Mac: it also downloads the mpv library that the video tests need.
2. Make the change, with a test where one is possible.
3. Run `cargo test`. The tests draw on a real graphics device, in hidden windows.
4. Open a pull request that says what changes for the person using RustMedia.

RustMedia is meant to stay small and fast. A new feature should cost nothing while it is not used, and
`scripts\bench.ps1 -File <file>`, or `scripts/bench.sh <file>` on a Mac, shows whether opening a file got slower.

By contributing you agree that your work is under the [MIT license](LICENSE).
