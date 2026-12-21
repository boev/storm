"""Run inside the CI network namespace. Only the model responses are scripted."""
import errno
import json
import os
import pty
import re
import select
import socket
import subprocess
import sys
import termios
import threading
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

STARTUP_TIMEOUT = 30
ANSI_CSI = re.compile(rb'\x1b\[[0-?]*[ -/]*[@-~]')
CHAT_READY = (b'orchestrator:', b'agents:', b'view:')
# OMP repaints these three paragraphs independently with cursor motion.
TURN_GUIDANCE = (b'Error: No model selected.', b'Use /login,', b'Then use /model to select a model.')


class Model(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        messages = str(req['messages'])
        delta = {'role': 'assistant', 'content': 'ok'}  # provider probes and titles
        if req.get('tools'):
            if 'matrix-resume' in str(req['messages'][-1]) and 'handoff-complete' in messages:
                self.server.resumed = req['model']
                delta['content'] = 'resume-complete'
            elif 'matrix-start' not in messages and 'matrix-child' in messages:
                self.server.child = req['model']
                delta['content'] = 'child-result'
            elif 'child-result' in messages:
                delta['content'] = 'handoff-complete'
            elif 'matrix-start' in str(req['messages'][-1]):
                args = {'context': 'Acceptance', 'tasks': [{'agent': 'coder', 'name': 'Probe',
                        'task': 'matrix-child', 'solutionSpace': 'One answer'}]}
                call = {'index': 0, 'id': 'probe', 'type': 'function',
                        'function': {'name': 'task', 'arguments': json.dumps(args)}}
                delta = {'role': 'assistant', 'tool_calls': [call]}
                self.server.parent = req['model']
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.end_headers()
        stop = 'tool_calls' if 'tool_calls' in delta else 'stop'
        for part, reason in [(delta, None), ({}, stop)]:
            chunk = dict(id='chatcmpl-matrix', object='chat.completion.chunk', created=1,
                         model=req['model'], choices=[dict(index=0, delta=part, finish_reason=reason)])
            self.wfile.write(f'data: {json.dumps(chunk)}\n\n'.encode())
        self.wfile.write(b'data: [DONE]\n\n')


def run(*args):
    return subprocess.check_output([sys.argv[1], *args], timeout=STARTUP_TIMEOUT, text=True)


def wait_for_text(master, expected, deadline, phase):
    screen = bytearray()
    text = b''
    while (remaining := deadline - time.monotonic()) > 0 and select.select([master], [], [], remaining)[0]:
        try:
            chunk = os.read(master, 8192)
        except OSError as error:
            if error.errno != errno.EIO:  # Linux PTY EOF.
                raise
            break
        if not chunk:
            break
        screen.extend(chunk)
        # Styles, line wraps and PTY read boundaries are not part of the message.
        text = b' '.join(ANSI_CSI.sub(b'', screen).split())
        if all(part in text for part in expected):
            return
    missing = [part for part in expected if part not in text]
    raise AssertionError(f'{phase}: missing {missing!r} in {len(screen)} bytes of terminal output')


def empty_chat(*, submit):
    master, slave = pty.openpty()
    try:
        try:
            termios.tcsetwinsize(slave, (48, 160))  # Keep all guidance visible above the editor.
            chat = subprocess.Popen([sys.argv[1], 'ai', '--new'], stdin=slave, stdout=slave, stderr=slave)
        finally:
            os.close(slave)
        with chat:
            try:
                deadline = time.monotonic() + STARTUP_TIMEOUT
                wait_for_text(master, CHAT_READY, deadline, 'Storm startup')
                if submit:
                    # Wait for the editor to render the input before pressing Enter.
                    # Only output from this turn can satisfy the guidance check.
                    prompt = b'matrix-start'
                    os.write(master, prompt)
                    wait_for_text(master, (prompt,), deadline, 'Editor input')
                    os.write(master, b'\r')
                    wait_for_text(master, TURN_GUIDANCE, deadline, 'No-provider reply')
                assert chat.poll() is None, 'Chat exited during the interactive check'
            finally:
                chat.kill()
    finally:
        os.close(master)


providers = sys.argv[2:]
project = Path.home() / 'matrix-project'
(project / '.git').mkdir(parents=True)
os.chdir(project)
# Network isolation is external. OMP --offline additionally locks every
# subagent to the parent provider and cannot exercise a mixed-provider handoff.
assert {name for _, name in socket.if_nameindex()} == {'lo'}
if providers == ['--managed']:
    # Only the loaded Storm extension renders this row, not the native menu or OMP.
    empty_chat(submit=False)
    sys.exit(0)

with HTTPServer(('127.0.0.1', 0), Model) as server:
    server.parent = server.child = None
    threading.Thread(target=server.serve_forever, daemon=True).start()
    if providers:
        agent = Path(os.environ['PI_CODING_AGENT_DIR'])
        agent.mkdir(parents=True, exist_ok=True)
        url = f'http://127.0.0.1:{server.server_port}/v1'
        models = {p: dict(api='openai-completions', baseUrl=url, apiKey='MATRIX_KEY',
                          models=[dict(id='ci-'+p, name='Fixture', contextWindow=128000, maxTokens=4000)])
                  for p in providers}
        (agent / 'models.yml').write_text(json.dumps({'providers': models}))
        if len(providers) == 2:
            profile = Path(os.environ['XDG_CONFIG_HOME']) / 'storm/storm.yml'
            profile.parent.mkdir(parents=True, exist_ok=True)
            profile.write_text('version: 1\nupdate: {on_start: off}\nworkspace_commands: {board: scripts/board}\n')
        plan = Path.cwd() / 'plan.json'
        plan.write_text(run('setup', 'plan', '--json', '--want', f'model:default={providers[0]}/ci-{providers[0]}',
                            '--want', f'model:coder={providers[-1]}/ci-{providers[-1]}'))
        run('setup', 'apply', plan, '--yes')
    else:
        run('setup', '--yes')
    health = json.loads(run('doctor', '--json'))
    assert health['ready'] and all(row['status'] == 'ok' for row in health['checks']), health['checks']
    if providers:
        assert 'handoff-complete' in run('ai', '--new')
        assert server.parent == 'ci-' + providers[0]
        assert server.child == 'ci-' + providers[-1], (server.parent, server.child)
        if len(providers) == 2:
            assert 'scripts/board' in profile.read_text()
            sessions = []
            for path in (agent / 'sessions').glob('*/*.jsonl'):
                with path.open() as stream:
                    header = json.loads(next(stream))
                    if header.get('type') == 'title':
                        header = json.loads(next(stream))
                    if header.get('type') == 'session' and not header.get('isSubagent'):
                        sessions.append(header['id'])
            [session] = sessions
            os.environ['MATRIX_PROMPT'] = 'matrix-resume'
            other = f'{providers[-1]}/ci-{providers[-1]}'
            assert 'resume-complete' in run('ai', '--resume', session, '--model', other)
            assert server.resumed == server.parent
            print('Older profile → delegation → same-model resume:', server.resumed)
    else:
        empty_chat(submit=True)
    print('Setup → doctor → chat:', providers or 'no provider', server.parent, server.child)
