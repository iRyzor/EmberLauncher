"""Smoke-test the packaged Linux desktop with isolated user settings.

Checks an AppImage (the file, or a folder holding exactly one) or, with
`--command`, an installed package. `--desktop` needs an X11 DISPLAY, such as
`xvfb-run`, and libX11.
"""
import argparse
import ctypes
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import time
import uuid

APP_ID = 'io.ember.stove.launcher'


class ClientMessage(ctypes.Structure):
    _fields_ = [('type', ctypes.c_int), ('serial', ctypes.c_ulong), ('send_event', ctypes.c_int),
                ('display', ctypes.c_void_p), ('window', ctypes.c_ulong),
                ('message_type', ctypes.c_ulong), ('format', ctypes.c_int),
                ('data', ctypes.c_long * 5)]


class Event(ctypes.Union):
    _fields_ = [('client', ClientMessage), ('padding', ctypes.c_long * 24)]


class ClassHint(ctypes.Structure):
    _fields_ = [('name', ctypes.c_char_p), ('cls', ctypes.c_char_p)]


class Attributes(ctypes.Structure):
    _fields_ = [('x', ctypes.c_int), ('y', ctypes.c_int), ('width', ctypes.c_int),
                ('height', ctypes.c_int), ('border', ctypes.c_int), ('depth', ctypes.c_int),
                ('visual', ctypes.c_void_p), ('root', ctypes.c_ulong), ('kind', ctypes.c_int),
                ('bit_gravity', ctypes.c_int), ('win_gravity', ctypes.c_int),
                ('backing_store', ctypes.c_int), ('backing_planes', ctypes.c_ulong),
                ('backing_pixel', ctypes.c_ulong), ('save_under', ctypes.c_int),
                ('colormap', ctypes.c_ulong), ('map_installed', ctypes.c_int),
                ('map_state', ctypes.c_int), ('rest', ctypes.c_long * 8)]


class Display:
    def __init__(self, name):
        x = self.x = ctypes.CDLL('libX11.so.6')
        x.XOpenDisplay.restype = ctypes.c_void_p
        x.XOpenDisplay.argtypes = [ctypes.c_char_p]
        x.XDefaultRootWindow.restype = x.XInternAtom.restype = ctypes.c_ulong
        x.XDefaultRootWindow.argtypes = [ctypes.c_void_p]
        x.XInternAtom.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_int]
        x.XQueryTree.argtypes = [ctypes.c_void_p, ctypes.c_ulong] + [ctypes.c_void_p] * 4
        x.XGetClassHint.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_void_p]
        x.XGetWindowAttributes.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_void_p]
        x.XSendEvent.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int, ctypes.c_long, ctypes.c_void_p]
        x.XFlush.argtypes = [ctypes.c_void_p]
        x.XFree.argtypes = [ctypes.c_void_p]
        # Windows can disappear between listing and querying them.
        self.ignore = ctypes.CFUNCTYPE(ctypes.c_int, ctypes.c_void_p, ctypes.c_void_p)(lambda *_: 0)
        x.XSetErrorHandler(self.ignore)
        self.display = x.XOpenDisplay(name.encode())
        if not self.display:
            raise RuntimeError('Cannot open the X11 display')
        self.root = x.XDefaultRootWindow(self.display)

    def mapped_window(self, window=None):
        """The viewable top-level window whose WM_CLASS is the application id."""
        window = window or self.root
        hint, attributes = ClassHint(), Attributes()
        if self.x.XGetClassHint(self.display, window, ctypes.byref(hint)):
            names = (hint.name, hint.cls)
            if APP_ID.encode() in names and self.x.XGetWindowAttributes(
                    self.display, window, ctypes.byref(attributes)):
                if attributes.map_state == 2 and attributes.width > 100 and attributes.height > 100:
                    return window
        root, parent, count = ctypes.c_ulong(), ctypes.c_ulong(), ctypes.c_uint()
        children = ctypes.POINTER(ctypes.c_ulong)()
        if not self.x.XQueryTree(self.display, window, ctypes.byref(root), ctypes.byref(parent),
                                 ctypes.byref(children), ctypes.byref(count)):
            return None
        found = [children[index] for index in range(count.value)]
        if children:
            self.x.XFree(children)
        return next(filter(None, map(self.mapped_window, found)), None)

    def close(self, window):
        """What a window manager does when the user closes a window."""
        event = Event()
        message = event.client
        message.type, message.window, message.format = 33, window, 32
        message.message_type = self.x.XInternAtom(self.display, b'WM_PROTOCOLS', 0)
        message.data[0] = self.x.XInternAtom(self.display, b'WM_DELETE_WINDOW', 0)
        self.x.XSendEvent(self.display, window, 0, 0, ctypes.byref(event))
        self.x.XFlush(self.display)


def marked(marker):
    """Processes that inherited the marker: pid -> (program name, environment)."""
    found = {}
    for process in Path('/proc').glob('[0-9]*'):
        try:
            environment = dict(item.split('=', 1) for item in
                               (process / 'environ').read_bytes().decode(errors='replace').split('\0') if '=' in item)
            if environment.get('EMBER_CHECK') != marker:
                continue
            command = (process / 'cmdline').read_bytes().split(b'\0')[0]
        except (FileNotFoundError, PermissionError, ProcessLookupError):
            continue
        if command:  # zombies have an empty command line
            found[int(process.name)] = (Path(os.fsdecode(command)).name, environment)
    return found


def check_desktop(command, temporary, env, appimage=None):
    if not env.get('DISPLAY'):
        raise RuntimeError('Desktop check requires DISPLAY, e.g. xvfb-run')
    marker = uuid.uuid4().hex
    env = dict(env, EMBER_CHECK=marker)
    env.pop('WAYLAND_DISPLAY', None)
    display = Display(env['DISPLAY'])
    log = temporary / 'desktop.log'
    with log.open('wb') as output:
        process = subprocess.Popen(command, cwd=temporary, env=env, stdin=subprocess.DEVNULL,
                                   stdout=output, stderr=output, start_new_session=True)
    try:
        deadline = time.monotonic() + 60
        window = engine = None
        while not (window and engine):
            if process.poll() is not None:
                raise RuntimeError('Packaged desktop exited during startup')
            if time.monotonic() > deadline:
                missing = 'map its window' if not window else 'start its private engine'
                raise RuntimeError(f'Desktop did not {missing}')
            window = window or display.mapped_window()
            engine = next((environment for name, environment in marked(marker).values()
                           if name == 'stove-engine'), None)
            time.sleep(.2)
        # Wine, xdg-open and the browser inherit this environment.
        leaked = [name for name in ('LD_LIBRARY_PATH', 'LD_PRELOAD', 'GDK_BACKEND', 'GDK_PIXBUF_MODULE_FILE',
                                    'GTK_PATH', 'GIO_MODULE_DIR', 'XDG_DATA_DIRS')
                  if engine.get(name) != env.get(name)]
        if leaked:
            raise RuntimeError(f'Launcher environment leaks into the engine: {leaked}')
        if appimage and engine.get('APPIMAGE') != str(appimage):
            raise RuntimeError('APPIMAGE does not reach the application')
        time.sleep(3)  # it must also survive drawing its first frames
        if process.poll() is not None or not display.mapped_window():
            raise RuntimeError('Packaged desktop did not stay open')
        display.close(window)
        try:
            status = process.wait(timeout=40)
        except subprocess.TimeoutExpired:
            raise RuntimeError('Desktop did not exit after its window was closed') from None
        if status:
            raise RuntimeError(f'Desktop exited with status {status}')
        deadline = time.monotonic() + 10
        while marked(marker):
            if time.monotonic() > deadline:
                names = sorted(name for name, _ in marked(marker).values())
                raise RuntimeError(f'Processes left behind: {names}')
            time.sleep(.2)
    except RuntimeError:
        print(log.read_text(errors='replace')[-4000:])
        raise
    finally:
        for pid in marked(marker):
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        process.wait()


def isolated_environment(temporary):
    env = dict(os.environ)
    for name in ('HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME', 'XDG_RUNTIME_DIR', 'TMPDIR'):
        folder = temporary / name.lower()
        folder.mkdir(mode=0o700)
        env[name] = str(folder)
    env['EMBER_GAME_ROOT'] = str(temporary / 'absent-library')
    return env


def check(image, desktop=False):
    image = Path(image).resolve(strict=True)
    image.chmod(image.stat().st_mode | 0o100)
    with tempfile.TemporaryDirectory(prefix='ember-appimage-check-') as directory:
        temporary = Path(directory)
        env = isolated_environment(temporary)
        extraction = subprocess.run([str(image), '--appimage-extract'], cwd=temporary,
                                    stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
                                    timeout=120, env=env)
        if extraction.returncode:
            raise RuntimeError('AppImage extraction failed')
        bundle = temporary / 'squashfs-root'
        engines = list(bundle.rglob('engine/stove-engine'))
        if len(engines) != 1:
            raise RuntimeError('Expected one packaged private engine')
        engine = engines[0]
        native = engine.parent.parent / 'native'
        for name in ('pipe-bridge.exe', 'webview-probe.exe'):
            if not (native / name).is_file():
                raise RuntimeError(f'Missing packaged resource: {name}')
        if any(bundle.rglob('libwebkit*')) or any(bundle.rglob('libgtk*')):
            raise RuntimeError('The native app must not carry GTK or WebKit')
        result = subprocess.run([str(engine), '--root', str(temporary / 'absent-library'),
                                 '--helper', str(native / 'pipe-bridge.exe')],
                                input='{"action":"state"}\n{"action":"shutdown"}\n',
                                text=True, capture_output=True, timeout=30, env=env)
        if result.returncode:
            raise RuntimeError('Extracted private engine failed to start')
        responses = [json.loads(line) for line in result.stdout.splitlines()]
        if len(responses) != 2 or responses[0]['connected'] or any(game['game_installed'] for game in responses[0]['games'].values()):
            raise RuntimeError('Unexpected isolated engine state')
        if (temporary / 'absent-library').exists():
            raise RuntimeError('Smoke check created a game library')
        if desktop:
            # Extract-and-run works without FUSE and still sets APPIMAGE.
            check_desktop([str(image)], temporary, dict(env, APPIMAGE_EXTRACT_AND_RUN='1'), image)
        print(json.dumps({'appimage': image.name, 'engine_ready': True,
                          'desktop_startup': desktop, 'account_accessed': False}))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('artifact', type=Path, nargs='?')
    parser.add_argument('--desktop', action='store_true')
    parser.add_argument('--command', help='check an installed launcher instead of an AppImage')
    args = parser.parse_args()
    if args.command:
        with tempfile.TemporaryDirectory(prefix='ember-desktop-check-') as directory:
            check_desktop([args.command], Path(directory), isolated_environment(Path(directory)))
        print(json.dumps({'command': args.command, 'desktop_startup': True}))
    else:
        if not args.artifact:
            parser.error('an artifact or --command is required')
        images = list(args.artifact.rglob('*.AppImage')) if args.artifact.is_dir() else [args.artifact]
        if len(images) != 1:
            raise SystemExit('Expected exactly one AppImage artifact')
        check(images[0], args.desktop)
