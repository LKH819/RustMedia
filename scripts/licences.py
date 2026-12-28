#!/usr/bin/env python3
"""Collects the licences of everything the Mac version is made of into one folder. Stops when a library has none. What
licences.ps1 is for Windows."""
import json
import pathlib
import re
import shutil
import subprocess
import sys

root = pathlib.Path(__file__).resolve().parent.parent
to = pathlib.Path(sys.argv[1])
to.mkdir(parents=True, exist_ok=True)
for path in [*(root / 'licences/mac').glob('*.txt'), root / 'licences/LGPL-2.1.txt', root / 'licences/mpv-copyright.txt']:
    shutil.copy(path, to)
# (its own, beside those of the others)
shutil.copy(root / 'LICENSE', to / 'rustmedia.txt')

SYSTEM = 'aarch64-apple-darwin'


def cargo(*arguments):
    return subprocess.run(['cargo', *arguments], cwd=root, check=True, stdout=subprocess.PIPE, text=True).stdout


# Only what ends up in the program: not what builds or tests it.
used = cargo('tree', '--locked', '-e', 'normal', '--target', SYSTEM, '--prefix', 'none', '-f', '{p}|{l}|{r}')
about = json.loads(cargo('metadata', '--locked', '--format-version', '1', '--filter-platform', SYSTEM))
folders = {f"{package['name']} v{package['version']}": pathlib.Path(package['manifest_path']).parent for package in about['packages']}

text = ['RustMedia contains these libraries and fonts. Where a licence offers a choice, any of its parts may be chosen.\n']
count = 0
for line in sorted({re.sub(r' \((\*|proc-macro)\)', '', line) for line in used.splitlines() if line.strip()}):
    name, licence, source = line.split('|')
    if name.startswith('rustmedia '):
        continue
    folder, crate = folders[name], name.split(' ')[0]
    files = sorted(file for file in folder.iterdir() if file.is_file() and re.match(r'(licen[cs]e|copying|notice|unlicense|copyright)', file.name, re.I))
    files += sorted((folder / 'fonts').glob('*.txt'))
    # Some are published without their licence. Its text, from the project itself, is in licences/crates.
    if crate in ('egui', 'epaint', 'epaint_default_fonts', 'emath', 'ecolor'):
        files.append(root / 'licences/crates/egui.txt')
    elif re.match(r'(objc2|objc-sys|block2)', crate):
        files.append(root / 'licences/crates/objc2.txt')
    elif (root / f'licences/crates/{crate}.txt').is_file():
        files.append(root / f'licences/crates/{crate}.txt')
    if not files:
        sys.exit(f'{name} ({licence}, {source}) has no licence file: put its text into licences/crates')
    text.append(f"\n{'=' * 100}\n{name}    {licence}    {source}\n")
    text += [f"\n--- {file.name}\n{file.read_text(errors='replace').strip()}\n" for file in files]
    count += 1
(to / 'libraries.txt').write_text(''.join(text))
print(f'Licences of {count} libraries and mpv are in {to}')
