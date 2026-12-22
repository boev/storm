"""Record every host the pinned OMP contacts in a Storm chat. Runs without a network."""
import os
import pty
import select
import signal
import socket
import subprocess
import sys
import threading
import time
from pathlib import Path

EXPECTED = {'api.anthropic.com', 'catalog.stencil.so', 'registry.npmjs.org'}
seen = set()


def record(client):
    with client:
        client.settimeout(5)
        method, target, *_ = client.recv(4096).decode('latin1').split()
        seen.add(target.split('://')[-1].split('/')[0].rsplit(':', 1)[0])
        client.sendall(b'HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n')


def serve(listener):
    while True:
        threading.Thread(target=record, args=(listener.accept()[0],), daemon=True).start()


listener = socket.create_server(('127.0.0.1', 0))
threading.Thread(target=serve, args=(listener,), daemon=True).start()
proxy = f'http://127.0.0.1:{listener.getsockname()[1]}'
project = Path.home() / 'traffic'
(project / '.git').mkdir(parents=True)
os.chdir(project)
binary = sys.argv[1]
subprocess.run([binary, 'setup', '--yes'], check=True, timeout=30, stdout=subprocess.DEVNULL)
for key, value in (('providers', 'claude'), ('models.default', 'anthropic/claude-opus-5-5')):
    subprocess.run([binary, 'config', 'set', key, value], check=True, timeout=30, stdout=subprocess.DEVNULL)
pid, master = pty.fork()
if pid == 0:
    os.environ.update({name: proxy for name in ('HTTPS_PROXY', 'HTTP_PROXY', 'https_proxy', 'http_proxy')},
                      ANTHROPIC_API_KEY='fixture', TERM='xterm-256color', PI_AUTO_QA='1')
    os.execvp(binary, [binary, 'ai', '--new'])


def drain(seconds):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if select.select([master], [], [], 0.2)[0]:
            try:
                os.read(master, 65536)
            except OSError:
                return


try:
    drain(8)
    os.write(master, b'search the web for storms')
    drain(1)
    os.write(master, b'\r')
    drain(12)
finally:
    os.kill(pid, signal.SIGKILL)
    os.waitpid(pid, 0)
print('OMP contacted:', ', '.join(sorted(seen)), flush=True)
assert 'api.anthropic.com' in seen, 'The chosen provider was never called'
assert seen <= EXPECTED, f'Unexpected hosts: {sorted(seen - EXPECTED)}'
