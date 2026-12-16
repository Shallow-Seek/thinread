#!/usr/bin/env python3
"""Install or remove Thinread's portable artifact and desktop assets.

Build as your own user first (`make portable`), then install as root:
    sudo python3 scripts/install.py --prefix /usr/local
Existing files are backed up beside themselves and replaced atomically.
"""
import argparse
import datetime
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
parser.add_argument('--prefix', default='/usr/local')
parser.add_argument('--destdir', default='')
parser.add_argument('--uninstall', action='store_true', help='remove the installed files instead')
args = parser.parse_args()
root = Path(__file__).resolve().parent.parent
prefix = Path(args.destdir) / args.prefix.lstrip('/') if args.destdir else Path(args.prefix)
stamp = datetime.datetime.now(datetime.timezone.utc).strftime('%Y%m%dT%H%M%S%fZ')
executable = str(Path(args.prefix) / 'bin/thinread')

desktop = (root / 'assets/io.thinread.desktop').read_text()
desktop = desktop.replace('Exec=thinread %F', f'Exec={executable} %F')
desktop = desktop.replace('TryExec=thinread', f'TryExec={executable}')
files = [
    (root / 'dist/thinread', 'bin/thinread', 0o755, None),
    (root / 'tools/dsh-ask/thinread-dsh-ask.mjs', 'bin/thinread-dsh-ask', 0o755, None),
    (root / 'tools/ask-clipboard/thinread-ask-clipboard', 'bin/thinread-ask-clipboard', 0o755, None),
    (None, 'share/applications/io.thinread.desktop', 0o644, desktop.encode()),
    (root / 'assets/icons/logo.svg', 'share/icons/hicolor/scalable/apps/io.thinread.svg', 0o644, None),
    (root / 'assets/icons/logo.png', 'share/icons/hicolor/512x512/apps/io.thinread.png', 0o644, None),
    (root / 'assets/prefs.config', 'share/thinread/prefs.config', 0o644, None),
    (root / 'assets/keys.config', 'share/thinread/keys.config', 0o644, None),
] + [
    (root / source, 'share/licenses/thinread/' + name, 0o644, None)
    for source, name in [
        ('LICENSE', 'LICENSE'),
        ('THIRD_PARTY.md', 'THIRD_PARTY.md'),
        ('assets/icons/LICENSE', 'LUCIDE-LICENSE'),
        ('assets/AGPL-3.0.txt', 'MUPDF-AGPL-3.0'),
        ('assets/fonts/OFL.txt', 'FONT-OFL'),
        ('assets/fonts/Noto-OFL.txt', 'NOTO-OFL'),
        ('assets/fonts/Droid-NOTICE', 'DROID-NOTICE'),
    ]
]


def install(source, relative, mode, data):
    destination = prefix / relative
    destination.parent.mkdir(parents=True, exist_ok=True)
    if destination.exists() or destination.is_symlink():
        backup = destination.with_name(destination.name + '.backup-' + stamp)
        shutil.copy2(destination, backup, follow_symlinks=True)
    fd, staging = tempfile.mkstemp(prefix='.' + destination.name + '-', dir=destination.parent)
    try:
        with os.fdopen(fd, 'wb') as output:
            output.write(source.read_bytes() if data is None else data)
            output.flush()
            os.fsync(output.fileno())
            os.fchmod(output.fileno(), mode)
        os.replace(staging, destination)
    finally:
        if os.path.exists(staging):
            os.unlink(staging)


def refresh_desktop_caches():
    """Let launchers and "Open with" menus see the entry; never change defaults."""
    if args.destdir:
        return
    applications = prefix / 'share/applications'
    if shutil.which('update-desktop-database'):
        subprocess.run(['update-desktop-database', str(applications)], check=False)
    icons = prefix / 'share/icons/hicolor'
    if (icons / 'index.theme').exists() and shutil.which('gtk-update-icon-cache'):
        subprocess.run(['gtk-update-icon-cache', '-q', str(icons)], check=False)


if args.uninstall:
    for _, relative, _, _ in files:
        path = prefix / relative
        if path.exists() or path.is_symlink():
            path.unlink()
            print('removed', path)
    for directory in ['share/thinread', 'share/licenses/thinread']:
        try:
            (prefix / directory).rmdir()
        except OSError:
            pass
    refresh_desktop_caches()
    raise SystemExit(0)

portable = root / 'dist/thinread'
release = root / 'target/release/thinread'
if not portable.is_file():
    raise SystemExit('dist/thinread is missing: run `make portable` as your own user first')
if release.is_file() and release.stat().st_mtime > portable.stat().st_mtime:
    raise SystemExit('dist/thinread is older than the release build: run `make portable` first')
for file in files:
    install(*file)
refresh_desktop_caches()
print(f'Installed Thinread under {prefix}')
