"""Exercise a real, unconfigured Storm terminal in a disposable, offline home."""
import errno
import json
import os
import pty
import re
import select
import signal
import socket
import subprocess
import sys
import termios
import time
from pathlib import Path


READY = (b'orchestrator:', b'agents:', b'view:')
GUIDANCE = (b'Error: No model selected.', b'Use /login,', b'Then use /model to select a model.')
CSI = re.compile(rb'\x1b\[[0-?]*[ -/]*[@-~]')


def expect(master, start, phase, expected):
    screen = bytearray()
    text = b''
    while (left := start + 30 - time.monotonic()) > 0 and select.select([master], [], [], left)[0]:
        try:
            chunk = os.read(master, 8192)
        except OSError as error:
            if error.errno != errno.EIO:  # Linux PTY EOF
                raise
            break
        if not chunk:
            break
        screen.extend(chunk)
        text = b' '.join(CSI.sub(b'', screen).split())
        if all(part in text for part in expected):
            print(f'{phase}: {time.monotonic() - start:.2f}s, {len(screen)} bytes', flush=True)
            return
    # Report only fixed labels, never terminal contents, paths or typed commands.
    markers = [key for key in (b'Error:', b'Warning:', b'/login', b'/model', b'Working', b'queued',
                               b'permission', b'No API key', b'confirm') if key.lower() in text.lower()]
    missing = [part for part in expected if part not in text] if expected in (READY, GUIDANCE) else ['editor echo']
    raise AssertionError(f'{phase}: {time.monotonic() - start:.2f}s, {len(screen)} bytes, '
                         f'missing={missing}, markers={markers}')


def first_chat(binary):
    start = time.monotonic()
    pid, master = pty.fork()
    if pid == 0:
        termios.tcsetwinsize(0, (48, 160))
        os.execvp(binary, [binary, 'ai', '--new'])
    try:
        expect(master, start, 'Storm startup', READY)
        assert not termios.tcgetattr(master)[3] & termios.ECHO, 'Editor still echoing input'
        prompt = b'matrix-start'
        os.write(master, prompt)
        expect(master, start, 'Editor input', (prompt,))
        os.write(master, b'\r')
        # A fresh buffer: the startup warning cannot satisfy this turn.
        expect(master, start, 'No-provider reply', GUIDANCE)
        assert os.waitid(os.P_PID, pid, os.WEXITED | os.WNOHANG | os.WNOWAIT) is None, 'Chat exited'
    finally:
        os.close(master)
        os.kill(pid, signal.SIGKILL)
        os.waitpid(pid, 0)


assert {name for _, name in socket.if_nameindex()} == {'lo'}
project = Path.home() / 'first-chat'
(project / '.git').mkdir(parents=True)
os.chdir(project)
binary = sys.argv[1]
subprocess.run([binary, 'setup', '--yes'], check=True, timeout=30)
health = json.loads(subprocess.check_output([binary, 'doctor', '--json'], timeout=30))
assert health['ready'] and all(row['status'] == 'ok' for row in health['checks'])
subprocess.run([binary, 'ai', '--new', '--dry-run'], check=True, stdout=subprocess.DEVNULL, timeout=30)
first_chat(binary)
