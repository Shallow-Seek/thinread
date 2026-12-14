#!/usr/bin/env python3
"""Inject native Wayland pinch/touch wire events into an isolated real reader.

A transparent Unix socket proxy forwards the compositor connection (including
SCM_RIGHTS). Only this test client's seat advertises touch; no devices or desktop
settings are changed. Requires the Hyprland session used by the other smoke tests.
"""
import argparse
import array
import json
import os
import pathlib
import queue
import select
import socket
import struct
import subprocess
import tempfile
import threading
import time


def words(*values):
    return struct.pack('=' + 'I' * len(values), *values)


def fixed(value):
    return int(round(value * 256)) & 0xffffffff


def event(obj, opcode, payload=b''):
    return words(obj, ((8 + len(payload)) << 16) | opcode) + payload


class Proxy:
    def __init__(self, path):
        self.listener = socket.socket(socket.AF_UNIX)
        self.listener.bind(str(path))
        self.listener.listen(1)
        self.ids = {}
        self.interfaces = {1: 'wl_display'}
        self.surface = None
        self.commands = queue.Queue()
        self.error = None
        self.thread = threading.Thread(target=self.run, daemon=True)
        self.thread.start()

    def run(self):
        try:
            with self.listener.accept()[0] as app, socket.socket(socket.AF_UNIX) as compositor:
                real = os.environ['WAYLAND_DISPLAY']
                compositor.connect(real if real.startswith('/') else str(pathlib.Path(os.environ['XDG_RUNTIME_DIR']) / real))
                buffers = {app: b'', compositor: b''}
                rights = {app: [], compositor: []}
                while True:
                    while not self.commands.empty():
                        app.sendall(self.commands.get_nowait())
                    for source in select.select([app, compositor], [], [], .01)[0]:
                        data, ancillary, _, _ = source.recvmsg(131072, socket.CMSG_SPACE(256 * 4))
                        if not data:
                            return
                        for level, kind, payload in ancillary:
                            assert level == socket.SOL_SOCKET and kind == socket.SCM_RIGHTS
                            descriptors = array.array('i')
                            descriptors.frombytes(payload)
                            rights[source].extend(descriptors)
                        buffers[source] += data
                        while len(buffers[source]) >= 8:
                            obj, header = struct.unpack_from('=II', buffers[source])
                            length, opcode = header >> 16, header & 65535
                            assert length >= 8
                            if len(buffers[source]) < length:
                                break
                            message, buffers[source] = buffers[source][:length], buffers[source][length:]
                            interface = self.interfaces.get(obj)
                            if source is app:
                                if interface == 'wl_display' and opcode == 1:
                                    self.register(struct.unpack_from('=I', message, 8)[0], 'wl_registry')
                                elif interface == 'wl_registry' and opcode == 0:
                                    string_len = struct.unpack_from('=I', message, 12)[0]
                                    name = message[16:16 + string_len - 1].decode()
                                    self.register(struct.unpack_from('=I', message, length - 4)[0], name)
                                elif interface == 'wl_seat' and opcode in (0, 2):
                                    self.register(struct.unpack_from('=I', message, 8)[0], 'wl_pointer' if opcode == 0 else 'wl_touch')
                                elif interface == 'zwp_pointer_gestures_v1' and opcode == 1:
                                    self.register(struct.unpack_from('=I', message, 8)[0], 'pinch')
                            else:
                                if interface == 'wl_seat' and opcode == 0:
                                    capabilities = struct.unpack_from('=I', message, 8)[0]
                                    message = message[:8] + words(capabilities | 4)
                                elif interface == 'wl_pointer' and opcode == 0:
                                    self.surface = struct.unpack_from('=I', message, 12)[0]
                            # The proxy owns the synthetic touch device. The host seat
                            # need not have a physical touchscreen or accept get_touch.
                            if source is app and interface == 'wl_seat' and opcode == 2:
                                # Consume the new ID on the real connection so later IDs
                                # remain valid, but retain it for our synthetic wl_touch.
                                compositor.sendall(event(1, 0, message[8:12]))
                                continue
                            if source is compositor and interface == 'wl_touch':
                                continue
                            if source is compositor and interface == 'wl_display' and opcode == 1 and struct.unpack_from('=I', message, 8)[0] == self.ids.get('wl_touch'):
                                continue
                            if source is app and interface == 'wl_touch':
                                if opcode == 0:
                                    app.sendall(event(1, 1, words(obj)))
                                continue
                            destination = compositor if source is app else app
                            descriptors = rights[source]
                            try:
                                sent = destination.sendmsg([message], [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array('i', descriptors))] if descriptors else [])
                                if sent < len(message):
                                    destination.sendall(message[sent:])
                            finally:
                                for fd in descriptors:
                                    os.close(fd)
                                rights[source] = []
        except Exception as error:
            self.error = error

    def register(self, obj, interface):
        self.ids[interface] = obj
        self.interfaces[obj] = interface

    def pinch(self, opcode, *payload):
        self.commands.put(event(self.ids['pinch'], opcode, words(*payload)))

    def touch(self, opcode, *payload):
        self.commands.put(event(self.ids['wl_touch'], opcode, words(*payload)))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--binary', default='target/release/thinread')
    args = parser.parse_args()

    def hypr(*arguments):
        return subprocess.check_output(['hyprctl', *arguments], text=True)

    def dispatch(expression):
        hypr('eval', 'hl.dispatch(' + expression + ')')

    prior = json.loads(hypr('activewindow', '-j')).get('address')
    cursor = json.loads(hypr('cursorpos', '-j'))
    with tempfile.TemporaryDirectory(prefix='omapdf-pinch-') as temporary:
        root = pathlib.Path(temporary)
        config = root / 'config'
        config.mkdir()
        (config / 'prefs_user.config').write_text('page_layout single\nmax_page_width 800\n')
        library = root / 'library.json'
        proxy = Proxy(root / 'wayland')
        base = [args.binary, '--library', str(library), '--config', str(config)]
        with (root / 'gui.log').open('w+') as log:
            process = subprocess.Popen(base + [str(pathlib.Path('examples/reading-lab.pdf').resolve())], env={**os.environ, 'WAYLAND_DISPLAY': str(root / 'wayland')}, stdout=log, stderr=subprocess.STDOUT)

            def state():
                return json.loads(library.read_text()) if library.exists() else {}

            def wait(predicate):
                deadline = time.monotonic() + 20
                while time.monotonic() < deadline:
                    if proxy.error is not None:
                        log.seek(0)
                        raise AssertionError(repr(proxy.error) + '\n' + log.read() + '\nobjects: ' + repr(proxy.ids))
                    if process.poll() is not None:
                        log.seek(0)
                        raise AssertionError(log.read())
                    if predicate():
                        return
                    time.sleep(.03)
                log.seek(0)
                raise AssertionError('timeout: ' + log.read() + '\nobjects: ' + repr(proxy.ids))

            def remote(command):
                subprocess.run(base + ['--execute-command', command], check=True, timeout=5)

            def location(name):
                remote('add_bookmark ' + name)
                wait(lambda: any(b['name'] == name for b in state().get('bookmarks', [])))
                return next(b['location'] for b in state()['bookmarks'] if b['name'] == name)

            def expect(name, zoom):
                time.sleep(.25)
                result = location(name)
                assert abs(result['zoom'] - zoom) < .012, (name, result, zoom)
                return result

            try:
                # The compositor sees the proxy's socket credentials.
                def clients():
                    return [w for w in json.loads(hypr('clients', '-j')) if w.get('pid') == os.getpid() and w.get('class') == 'io.thinread']
                wait(lambda: clients() and bool(state().get('documents')) and 'pinch' in proxy.ids and 'wl_touch' in proxy.ids)
                window = clients()[0]
                address = json.dumps('address:' + window['address'])
                dispatch('hl.dsp.window.float({action="on",window=' + address + '})')
                dispatch('hl.dsp.window.resize({x=1000,y=800,relative=false,window=' + address + '})')
                time.sleep(.5)
                window = clients()[0]
                dispatch('hl.dsp.focus({window=' + json.dumps('address:' + window['address']) + '})')
                x, y = window['at']
                width, height = window['size']
                pointer = [width // 2, min(height // 2, 500)]
                dispatch(f'hl.dsp.cursor.move({{x={x + pointer[0]},y={y + pointer[1]}}})')
                wait(lambda: proxy.surface is not None)
                remote('goto 1;layout_single;fit_to_page_width;close')
                time.sleep(.5)
                baseline = location('baseline')
                start_width = min(width - 32, 800)
                start_zoom = start_width / 800
                center = (width - start_width) / 2
                logical = [(pointer[0] - center) / start_width - baseline['offset'][0], (pointer[1] - 82) / start_width - baseline['offset'][1]]

                def anchored(result, position):
                    page_width = 800 * result['zoom']
                    inset = (max(width, page_width + 32) - page_width) / 2
                    predicted = [inset + (logical[0] + result['offset'][0]) * page_width, 82 + (logical[1] + result['offset'][1]) * page_width]
                    assert max(abs(a - b) for a, b in zip(predicted, position)) < 2, (predicted, position, result)

                proxy.pinch(0, 1, 0, proxy.surface, 2)
                # Multiple updates in a single burst must accumulate before the next paint.
                for scale in [1.1, 1.2, 1.3, 1.5]:
                    proxy.pinch(1, 0, 0, 0, fixed(scale), 0)
                proxy.pinch(2, 2, 0, 0)
                anchored(expect('touchpad-out', start_zoom * 1.5), pointer)
                proxy.pinch(0, 3, 0, proxy.surface, 2)
                proxy.pinch(1, 0, 0, 0, fixed(.8), 0)
                proxy.pinch(2, 4, 0, 1)  # Cancellation must also finish/save the gesture.
                anchored(expect('touchpad-in', start_zoom * 1.5 * (fixed(.8) / 256)), pointer)

                before_touch = location('before-touch')
                for contact, dx in [(11, -80), (22, 80)]:
                    proxy.touch(0, 5, 0, proxy.surface, contact, fixed(pointer[0] + dx), fixed(pointer[1]))
                proxy.touch(3)
                time.sleep(.1)
                for contact, dx in [(11, -120), (22, 120)]:
                    proxy.touch(2, 0, contact, fixed(pointer[0] + dx + 15), fixed(pointer[1] + 20))
                proxy.touch(3)
                result = expect('touchscreen-out', before_touch['zoom'] * 1.5)
                anchored(result, [pointer[0] + 15, pointer[1] + 20])
                proxy.touch(1, 6, 0, 11)
                proxy.touch(3)
                proxy.touch(2, 0, 22, fixed(pointer[0] + 250), fixed(pointer[1]))
                proxy.touch(3)
                expect('one-finger-no-zoom', result['zoom'])
                proxy.touch(4)  # compositor cancellation, no frame required
                time.sleep(.1)
                # An extra finger interrupts pinch; returning to two starts a fresh baseline.
                for contact, dx in [(31, -50), (32, 50)]:
                    proxy.touch(0, 7, 0, proxy.surface, contact, fixed(pointer[0] + dx), fixed(pointer[1]))
                proxy.touch(3)
                proxy.touch(0, 8, 0, proxy.surface, 33, fixed(pointer[0]), fixed(pointer[1]))
                proxy.touch(3)
                proxy.touch(1, 9, 0, 33)
                proxy.touch(3)
                proxy.touch(4)
                expect('extra-finger-and-cancel', result['zoom'])
                remote('quit')
                process.wait(timeout=5)
                assert process.returncode == 0
                print('PASS: native Wayland touchpad/touchscreen pinch, burst accumulation, moving midpoint anchoring, finger lifts, extra contacts and cancellation')
            finally:
                if process.poll() is None:
                    process.terminate()
                    process.wait(timeout=5)
                proxy.listener.close()
                proxy.thread.join(timeout=2)
                if prior:
                    dispatch('hl.dsp.focus({window=' + json.dumps('address:' + prior) + '})')
                dispatch(f'hl.dsp.cursor.move({{x={cursor["x"]},y={cursor["y"]}}})')


if __name__ == '__main__':
    main()
