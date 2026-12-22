import assert from 'node:assert/strict';
import test from 'node:test';
import { registerRTK } from '../lib/rtk.mjs';

test('review definitions bypass RTK; a task title or input cannot opt a coder out', async t => {
  const previous = process.env.STORM_RTK;
  process.env.STORM_RTK = '/fixture/rtk';
  t.after(() => {
    if (previous === undefined) delete process.env.STORM_RTK;
    else process.env.STORM_RTK = previous;
  });
  const hooks = {};
  const rewritten = [];
  registerRTK({ on: (name, handler) => { hooks[name] = handler; } }, async command => {
    rewritten.push(command);
    return { command: `rtk ${command}` };
  });
  const call = (name, command) => hooks.tool_call(
    { toolName: 'bash', input: { command, role: 'reviewer' } },
    { agent: { kind: 'sub', name, id: 'reviewer' }, cwd: '/fixture' },
  );
  for (const role of ['reviewer', 'reviewer-b']) {
    assert.equal(await call(role, 'git diff'), undefined);
    assert.equal(await call(role, 'git diff | head'), undefined);
  }
  assert.equal((await call('coder', 'git diff')).input.command, '/fixture/rtk git diff');
  assert.equal((await call('coder', 'git diff | head')).block, true);
  assert.deepEqual(rewritten, ['git diff']);
});
