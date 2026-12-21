import assert from 'node:assert/strict';
import test from 'node:test';
import { registerDictation } from '../lib/storm-dictate.mjs';

// Model the boundary with the TUI and the microphone, not a second dictation controller.
function session(wake = 'Hey Storm', close = 'Radio over') {
  const events = {}, jobs = [], notices = [], messages = [];
  let key, tool, input, rows, draft = 'Existing draft';
  const ctx = { hasUI: true, mode: 'tui', model: { name: 'Astra' }, isIdle: () => true,
    sessionManager: { getSessionId: () => 'original' }, ui: {
    notify: text => notices.push(text), setWidget: (_, widget) => {
      const component = widget?.({ requestRender: () => { rows = component.render(110); } });
      rows = component?.render(110) ?? [];
    },
    getEditorText: () => draft, pasteToEditor: text => { draft += text; },
    onTerminalInput: listener => { input = listener; return () => { input = undefined; }; },
  } };
  const status = registerDictation({
    sendUserMessage: async (text, options) => {
      messages.push({ text, options, model: ctx.model.name });
      if (ctx.reject) throw new Error('dropped');
    },
    on: (event, handler) => { events[event] = handler; },
    registerCommand() {}, registerShortcut: (name, binding) => {
      assert.equal(name, 'f9');
      key = binding.handler;
    },
    registerTool: spec => { tool = spec.execute; }, typebox: { Type: { Unsafe: schema => schema } },
  }, (send, close) => {
    const job = { send, close, stopped: false };
    jobs.push(job);
    return () => { job.stopped = true; };
  }, undefined, { STORM_VOICE_WAKE: wake, STORM_VOICE_CLOSE: close });
  const event = name => events[name]({}, ctx);
  event('session_start');
  return { ctx, jobs, notices, messages, status, event, draft: () => draft, screen: () => rows.join('\n'), shortcut: () => key(ctx),
    key: data => input?.(data), tool: mode => tool('test', { mode }, undefined, undefined, ctx),
    submit: (text, source = 'interactive') => events.input({ source, text }, ctx) };
}

test('retired commands never start a mic or convert a draft into a chat message', () => {
  const s = session();
  for (const value of ['on', 'always', 'voice', 'default', 'off']) {
    assert.deepEqual(s.submit(`/dictate ${value}`), { handled: true });
    assert.match(s.notices.at(-1), /F8.*\/heystorm/);
  }
  s.submit('/heystorm');
  s.submit('/heystorm always');
  assert.equal(s.status(), 'off');
  assert.equal(s.jobs.length, 0);
  assert.equal(s.draft(), 'Existing draft');
});

test('RPC, subagents, quoted commands and stale confirmations cannot start the mic', async () => {
  const s = session();
  for (const source of ['rpc', 'extension']) assert.equal(s.submit('/heystorm on', source), undefined);
  assert.equal(s.submit('Explain /heystorm on'), undefined);
  s.ctx.agent = { kind: 'sub' };
  s.submit('/heystorm on'); await s.tool('on');
  s.ctx.agent = { kind: 'main' };
  s.ctx.mode = 'rpc';
  s.submit('/heystorm on'); await s.tool('on');
  s.ctx.mode = 'tui';
  s.ctx.ui.confirm = async () => false;
  await s.shortcut();
  await s.tool('on');
  s.ctx.ui.confirm = async () => { s.submit('/heystorm off'); return true; };
  await s.tool('on');
  s.ctx.ui.confirm = async () => { s.event('session_switch'); return true; };
  await s.shortcut();
  assert.equal(s.jobs.length, 0);
  s.ctx.ui.confirm = async () => true;
  await s.shortcut();
  assert.equal(s.jobs.length, 1);
  await s.tool('off');
  assert.ok(s.jobs[0].stopped);
});

test('confirmation and microphone feedback use the configured phrases without starting automatically', async () => {
  const s = session('Hello Atlas', 'End message');
  s.submit('/heystorm');
  assert.match(s.notices.at(-1), /off.*Hello Atlas … End message/);
  assert.equal(s.jobs.length, 0);
  s.ctx.ui.confirm = async (_, prompt) => {
    assert.match(prompt, /Hello Atlas … End message/);
    return true;
  };
  await s.shortcut();
  s.jobs[0].send('listening');
  s.jobs[0].send('pending');
  assert.match(s.screen(), /waiting for End message/);
  assert.doesNotMatch(s.screen(), /Radio over/);
});

test('the mic line follows real speech, decoding, handoff and stop without leaking words', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const s = session();
  s.submit('/heystorm on');
  const [job] = s.jobs;
  job.send('listening');
  const ready = s.screen();
  assert.match(ready, /Hey Storm.*─+.*Ready/);
  t.mock.timers.tick(1000);
  assert.equal(s.screen(), ready);
  job.send('level 2');
  const first = s.screen();
  assert.match(first, /▂.*Speaking/);
  job.send('level 7');
  assert.match(s.screen(), /▂▇.*Speaking/);
  job.send('level 0');
  job.send('transcribing');
  assert.match(s.screen(), /─+.*Transcribing/);
  job.send('pending');
  assert.match(s.screen(), /Listening.*waiting for Radio over/);
  job.send('reset');
  assert.match(s.screen(), /expired/);
  job.send('question private words');
  assert.match(s.screen(), /Sending/);
  await Promise.resolve();
  t.mock.timers.tick(500);
  assert.match(s.screen(), /Sent/);
  assert.doesNotMatch(s.screen(), /private words/);
  t.mock.timers.tick(1800);
  assert.match(s.screen(), /Ready/);
  s.ctx.isIdle = () => false;
  job.send('question second');
  await Promise.resolve();
  t.mock.timers.tick(500);
  assert.match(s.screen(), /Queued/);
  await s.shortcut();
  t.mock.timers.tick(3000);
  assert.equal(s.screen(), '');
});

test('background voice stays on across turns, missed wakes and repeated on requests', async () => {
  const s = session();
  assert.deepEqual(s.submit('/heystorm on'), { handled: true });
  const [job] = s.jobs;
  job.send('listening');
  s.key('\x1b[O');
  job.send('pending');
  assert.match(s.screen(), /waiting for Radio over.*F9 stop.*Astra/);
  assert.deepEqual(s.messages, []);
  job.send('question think it over and explain');
  await Promise.resolve();
  job.send('listening');
  job.send('missed');
  assert.match(s.screen(), /no wake phrase detected.*messages 1/);
  s.submit('/heystorm on');
  assert.equal(s.jobs.length, 1);
  s.ctx.isIdle = () => false;
  s.ctx.model = { name: 'Another model' };
  job.send('listening');
  job.send('question /new');
  assert.deepEqual(s.messages, [
    { text: 'think it over and explain', options: undefined, model: 'Astra' },
    { text: '/new', options: { deliverAs: 'followUp' }, model: 'Another model' },
  ]);
  await Promise.resolve();
  assert.match(s.screen(), /Sending.*messages 2/);
  assert.doesNotMatch(JSON.stringify(await s.tool()), /think it over|\/new/);
  assert.equal(s.draft(), 'Existing draft');
  assert.equal(job.stopped, false);
  await s.shortcut();
  job.send('listening');
  job.send('question stale');
  assert.ok(job.stopped);
  assert.equal(s.messages.length, 2);
});

test('a second phrase during prompt startup queues even before the chat reports busy', () => {
  const s = session();
  s.submit('/heystorm on');
  const [job] = s.jobs;
  job.send('listening');
  job.send('question first');
  assert.match(s.screen(), /messages 1/);
  job.send('cancelled');
  assert.match(s.screen(), /message discarded.*messages 1/);
  job.send('question next');
  assert.match(s.screen(), /messages 2/);
  assert.deepEqual(s.messages.map(m => [m.text, m.options]), [
    ['first', undefined], ['next', { deliverAs: 'followUp' }],
  ]);
});

test('a different session, cancellation, a missing model or bad framing cannot receive a voice message', () => {
  for (const stop of [s => s.event('session_switch'), s => s.event('session_shutdown'),
    s => s.event('session_clear'), s => s.key('\x1a'), s => s.key('\x03'),
    s => s.key('\x1b[122;5u'), s => s.key('\x1b[99;5:1u'),
    s => s.event('session_before_switch'), s => s.event('session_before_tree'), s => s.event('session_before_branch'),
    s => s.submit('/heystorm off'), s => s.submit('/dictate off'),
    s => { s.ctx.sessionManager.getSessionId = () => 'different'; },
    s => { s.ctx.model = undefined; }, s => s.jobs[0].send('error Missing local model'),
    s => s.jobs[0].send('text unexpected')]) {
    const s = session();
    s.submit('/heystorm on');
    const [job] = s.jobs;
    job.send('listening');
    stop(s);
    job.send('question late');
    assert.ok(job.stopped);
    assert.deepEqual(s.messages, []);
    assert.equal(s.draft(), 'Existing draft');
  }
});

test('cancelled session navigation and failed restarts leave an accurate microphone indicator', () => {
  const s = session();
  s.submit('/heystorm on');
  s.jobs[0].send('listening');
  s.event('session_before_tree');
  assert.equal(s.status(), 'off');
  assert.equal(s.screen(), '');
  s.ctx.model = undefined;
  s.submit('/heystorm on');
  assert.equal(s.jobs.length, 1);
  assert.equal(s.screen(), '');
  assert.match(s.notices.at(-1), /active chat model/);
});

test('voice requests require consent and rejected delivery stops without replay or draft fallback', async () => {
  const s = session();
  s.ctx.ui.confirm = async () => false;
  await s.tool('on');
  s.submit('/heystorm on', 'extension');
  assert.equal(s.jobs.length, 0);
  s.ctx.ui.confirm = async () => true;
  await s.tool('on');
  s.ctx.reject = true;
  s.jobs[0].send('listening');
  s.jobs[0].send('question once only');
  await Promise.resolve();
  assert.ok(s.jobs[0].stopped);
  assert.match(s.notices.at(-1), /delivery failed/);
  assert.equal(s.messages.length, 1);
  assert.equal(s.draft(), 'Existing draft');
});
