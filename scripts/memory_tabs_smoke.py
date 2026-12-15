#!/usr/bin/env python3
"""Open, page through and close several documents; report memory.

Reports the process RSS and the GPU buffers the kernel accounts to the
process (integrated GPUs keep these in system RAM, outside RSS). Runs on
niri, using an isolated library, settings and cache; restores focus.

    scripts/memory_tabs_smoke.py --binary target/release/thinread \
        vector.pdf scan.pdf book.djvu book.epub

The first document stays open; the rest are paged through and closed.
"""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time


def gpu_kib(pid):
    """Sum drm-resident-* across the process's DRM clients."""
    total = 0
    for info in Path(f'/proc/{pid}/fdinfo').iterdir():
        try:
            text = info.read_text()
        except OSError:
            continue
        for match in re.finditer(r'^drm-resident-[\w-]+:\s+(\d+) KiB', text, re.M):
            total += int(match[1])
    return total


def memory(pid):
    status = Path(f'/proc/{pid}/status').read_text()
    rss = int(re.search(r'VmRSS:\s+(\d+)', status)[1])
    return rss // 1024, gpu_kib(pid) // 1024


def run(binary, root, documents, pages, log):
    library = root / 'library.json'
    (root / 'prefs_user.config').write_text('ui_animations 0\npage_layout single\n')
    base = [binary, '--library', str(library), '--config', str(root)]
    env = dict(os.environ, XDG_CACHE_HOME=str(root / 'cache'))
    reader = subprocess.Popen(base + [documents[0]], env=env)

    def remote(*args):
        subprocess.run(base + list(args), env=env, check=True, timeout=15)

    def sample(label):
        assert reader.poll() is None, 'reader exited early'
        rss, gpu = memory(reader.pid)
        log.append({'step': label, 'rss': rss, 'gpu': gpu})
        print(f'{label:<34} RSS {rss:5} MiB   GPU buffers {gpu:5} MiB', flush=True)

    def browse(count):
        for number in range(1, count + 1):
            remote('--execute-command', f'goto {number}')
            time.sleep(0.25)
        time.sleep(1.5)

    try:
        time.sleep(3)
        sample('first document')
        browse(min(pages, 10))
        sample('first document, paged')
        for path in documents[1:]:
            remote(path)
            time.sleep(2.5)
            browse(pages)
            sample(f'opened {Path(path).suffix} {Path(path).name[:16]}')
        peak = log[-1]
        for _ in documents[1:]:
            remote('--execute-command', 'close_tab')
            time.sleep(0.5)
        time.sleep(4)
        sample('closed all but the first')
        remote('--execute-command', 'goto 2')
        time.sleep(4)
        sample('after another redraw and idle')
        remote('--execute-command', 'quit')
        reader.wait(timeout=10)
        return peak
    finally:
        if reader.poll() is None:
            reader.terminate()
            reader.wait(timeout=5)


def niri_focused():
    try:
        return json.loads(subprocess.check_output(['niri', 'msg', '-j', 'focused-window'])).get('id')
    except Exception:
        return None


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--binary', default='target/release/thinread')
    parser.add_argument('--pages', type=int, default=40)
    parser.add_argument('--json', help='write samples here')
    parser.add_argument('documents', nargs='+')
    args = parser.parse_args()
    prior = niri_focused()
    log = []
    try:
        with tempfile.TemporaryDirectory(prefix='thinread-memory-') as temporary:
            run(os.path.abspath(args.binary), Path(temporary), args.documents, args.pages, log)
    finally:
        if prior is not None:
            subprocess.run(['niri', 'msg', 'action', 'focus-window', '--id', str(prior)])
        if args.json:
            Path(args.json).write_text(json.dumps(log, indent=1))
