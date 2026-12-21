import { spawnSync } from 'node:child_process';
import { writeSync } from 'node:fs';
import { resolve } from 'node:path';

let bound = false;

export default function bindResume(api) {
  if (bound) return;
  bound = true;
  const serialized = process.env.STORM_RESUME_GUARD;
  const verifier = process.env.STRM_RESUME_VERIFY_BIN;
  delete process.env.STORM_RESUME_GUARD;
  delete process.env.STRM_RESUME_VERIFY_BIN;
  const releases = [];
  const releaseAll = () => { while (releases.length) releases.pop()(); };
  const refuse = message => {
    releaseAll();
    writeSync(2, `⚠ ${message}\nChoose the session again or start a fresh chat.\n`);
    // Use pinned OMP's native shutdown, not the extension process.exit guard.
    let terminate = process.reallyExit;
    const nativeExit = Symbol.for('omp.postmortem.nativeProcessExit');
    const seen = new Set();
    while (!seen.has(terminate) && typeof Reflect.get(terminate, nativeExit) === 'function') {
      seen.add(terminate);
      terminate = Reflect.get(terminate, nativeExit);
    }
    terminate.call(process, 1);
  };
  try {
    if (!serialized || !verifier) refuse('Session handoff is missing');
    const receipt = JSON.parse(serialized);
    const verify = () => {
      const result = spawnSync(verifier, ['__verify-resume'], {
        input: serialized, timeout: 30000, stdio: ['pipe', 'pipe', 'pipe'],
      });
      if (result.status !== 0) refuse('Session or continuation changed during native-open handoff');
    };
    verify();
    // Claims use the same registry as OMP's session manager, with no release gap.
    const storage = new api.pi.FileSessionStorage();
    for (const session of receipt.family) {
      const release = storage.claimSession(session.id, session.path);
      if (typeof release !== 'function') refuse('Session ownership unavailable');
      releases.push(release);
      if (api.pi.isSessionLeaseHeld(session.id) !== true) refuse('Session ownership could not be established');
    }
    verify();
    let activated = false;
    api.on('session_start', (_event, context) => {
      if (activated) return;
      activated = true;
      const active = context.sessionManager;
      if (!receipt.family.some(session => session.id === active.getSessionId()
          && resolve(session.path) === resolve(active.getSessionFile() || ''))) {
        refuse('Native open did not select a validated session file');
      }
    });
    api.on('session_shutdown', releaseAll);
  } catch {
    refuse('Native resume guard failed');
  }
}
