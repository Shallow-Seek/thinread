#!/usr/bin/env python3
"""Exercise raster eviction on Hyprland. NVIDIA accounting is optional."""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import time


def hypr(*args):
    return subprocess.check_output(['hyprctl', *args], text=True)


def dispatch(expr):
    hypr('eval', 'hl.dispatch(' + expr + ')')


def memory(pid):
    status = Path(f'/proc/{pid}/status').read_text()
    rss = int(re.search(r'VmRSS:\s+(\d+)', status)[1]) // 1024
    gpu = None
    if shutil.which('nvidia-smi'):
        result = subprocess.run(['nvidia-smi'], capture_output=True, text=True, timeout=5)
        match = re.search(rf'\s{pid}\s+[CG+]+\s+.*?\s(\d+)MiB\s*\|', result.stdout)
        if match:
            gpu = int(match[1])
    return rss, gpu


def run(binary, root):
    library = root / 'library.json'
    (root / 'prefs_user.config').write_text(
        'max_page_width 950\nui_animations 0\npage_layout single\n'
    )
    base = [binary, '--library', str(library), '--config', str(root)]
    env = dict(os.environ, XDG_CACHE_HOME=str(root / 'cache'))
    fixture = Path(__file__).resolve().parents[1] / 'examples/large-reading-lab.pdf'
    reader = subprocess.Popen(base + [str(fixture)], env=env)

    def remote(command):
        subprocess.run(base + ['--execute-command', command], env=env, check=True, timeout=10)

    def wait_for_page(number):
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            assert reader.poll() is None, 'reader exited early'
            if library.exists():
                docs = json.loads(library.read_text())['documents']
                if docs and next(iter(docs.values()))['page'] == number - 1:
                    return
            time.sleep(.02)
        raise AssertionError(f'page {number} was never saved')

    try:
        wait_for_page(1)
        time.sleep(1)
        samples = []
        for number in range(1, 122):
            remote(f'goto {number}')
            wait_for_page(number)
            # Leave time for presentation between IPC requests.
            time.sleep(.115)
            if number % 15 == 1:
                rss, gpu = memory(reader.pid)
                print(f'Page {number:3}   RSS {rss} MiB   GPU {gpu if gpu else "unavailable"}', flush=True)
                if number >= 61:
                    samples.append((rss, gpu))
        remote('quit')
        assert reader.wait(timeout=10) == 0
        # Allow for allocator chunks while rejecting another cache-sized rise.
        for name, values in zip(('RSS', 'GPU'), zip(*samples)):
            if None not in values:
                assert values[-1] - values[0] < 128, f'{name} growth after warmup in MiB: {values}'
    finally:
        if reader.poll() is None:
            reader.terminate()
            reader.wait(timeout=5)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--binary', default='target/release/thinread')
    args = parser.parse_args()
    prior = json.loads(hypr('activewindow', '-j')).get('address')
    cursor = json.loads(hypr('cursorpos', '-j'))
    try:
        with tempfile.TemporaryDirectory(prefix='omapdf-memory-') as temporary:
            run(args.binary, Path(temporary))
    finally:
        if prior:
            dispatch('hl.dsp.focus({window=' + json.dumps('address:' + prior) + '})')
        dispatch(f'hl.dsp.cursor.move({{x={cursor["x"]},y={cursor["y"]}}})')
