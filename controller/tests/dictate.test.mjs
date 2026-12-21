import assert from 'node:assert/strict';
import test from 'node:test';
import { registerDictation } from '../lib/storm-dictate.mjs';

// Model the boundary with the TUI and the microphone, not a second dictation controller.
function session(wake = 'Hey Storm', close = 'Radio over', voice = {}) {
  const events = {}, jobs = [], notices = [], messages = [], shortcuts = {}, conflicts = {};
  let tool, input, rows, draft = 'Existing draft', cursor = 8;
  const ctx = { hasUI: true, mode: 'tui', model: { name: 'Astra' }, isIdle: () => true,
    sessionManager: { getSessionId: () => 'original' }, ui: {
    notify: text => notices.push(text), setWidget: (_, widget) => {
      const component = widget?.({ requestRender: () => { rows = component.render(110); } });
      rows = component?.render(110) ?? [];
    },
    getEditorText: () => draft, pasteToEditor: text => {
      draft = draft.slice(0, cursor) + text + draft.slice(cursor);
      cursor += text.length;
    },
    onTerminalInput: listener => { input = listener; return () => { input = undefined; }; },
  } };
  const { status, duringAuto } = registerDictation({
    sendUserMessage: async (text, options) => {
      messages.push({ text, options, model: ctx.model?.name });
      if (ctx.reject) throw new Error('dropped');
    },
    on: (event, handler) => { events[event] = handler; },
    registerCommand() {}, registerShortcut: (name, binding) => { shortcuts[name] = binding.handler; },
    getShortcutConflict: chord => conflicts[chord],
    registerTool: spec => { tool = spec.execute; }, typebox: { Type: { Unsafe: schema => schema } },
  }, (send, finish, env) => {
    const job = { send, finish, env, stopped: false };
    jobs.push(job);
    return () => { job.stopped = true; return job.closed; };
  }, undefined, { STORM_VOICE_WAKE: wake, STORM_VOICE_CLOSE: close, ...voice });
  const event = name => events[name]({}, ctx);
  event('session_start');
  return { ctx, jobs, notices, messages, status, event, auto: run => duringAuto(ctx, run),
    draft: () => draft, setDraft: (text, at = text.length) => { draft = text; cursor = at; },
    screen: () => rows.join('\n'), shortcut: (name = 'f9') => shortcuts[name]?.(ctx), shortcuts, conflicts,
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

test('Auto waits for capture to close, rejects activation and returns with voice off', async () => {
  const s = session('Hey Storm', 'Radio over', { STORM_VOICE_F8: 'storm' });
  s.submit('/heystorm on');
  const [job] = s.jobs;
  job.send('listening');
  let close, entered = false;
  job.closed = new Promise(resolve => { close = resolve; });
  s.ctx.ui.confirm = async () => assert.fail('Auto must not offer voice activation');
  const auto = s.auto(async () => {
    entered = true;
    assert.equal(s.status(), 'off');
    assert.equal(s.screen(), '');
    await s.shortcut('f9');
    await s.shortcut('f8');
    await s.tool('on');
    s.submit('/heystorm on');
    job.send('question stale');
    return false;
  });
  assert.ok(job.stopped);
  await Promise.resolve();
  assert.equal(entered, false);
  close();
  assert.equal(await auto, false);
  assert.ok(entered);
  assert.equal(s.status(), 'off');
  assert.equal(s.jobs.length, 1);
  assert.deepEqual(s.messages, []);
  s.submit('/heystorm on');
  assert.equal(s.jobs.length, 2);
});

test('Auto cancels pending confirmations even when the viewer fails to open', async () => {
  const s = session();
  let confirm;
  s.ctx.ui.confirm = () => new Promise(resolve => { confirm = resolve; });
  const activation = s.shortcut();
  await assert.rejects(s.auto(async () => { throw new Error('unavailable'); }), /unavailable/);
  confirm(true);
  await activation;
  assert.equal(s.jobs.length, 0);
  s.submit('/heystorm on');
  assert.equal(s.jobs.length, 1);
});

test('handoff and silence discard unfinished speech and never reactivate a chat', () => {
  for (const reason of ['replaced', 'idle']) {
    const s = session();
    s.submit('/heystorm on');
    const [job] = s.jobs;
    job.send('listening');
    job.send('pending');
    job.send(reason);
    job.send('question old turn');
    job.send('listening');
    assert.ok(job.stopped);
    assert.deepEqual(s.messages, []);
    assert.equal(s.status(), 'off');
    assert.equal(s.screen(), '');
    assert.match(s.notices.at(-1), reason === 'idle' ? /silence/ : /another chat/);
    s.submit('/heystorm on');
    assert.equal(s.jobs.length, 2);
  }
});

test('F8 ownership is opt-in and one utterance is inserted at the OMP editor caret', async () => {
  const external = session();
  assert.equal(external.shortcuts.f8, undefined);
  await external.shortcut('f8');
  assert.equal(external.jobs.length, 0);

  const s = session('Hello Atlas', 'End message', {
    STORM_VOICE_F8: 'storm', STORM_VOICE_MODEL: 'base', STORM_VOICE_LANGUAGE: 'auto',
    STORM_VOICE_MICROPHONE: 'alsa_input.usb-01:2',
  });
  s.setDraft('Existing ', 9);
  s.ctx.model = undefined;
  await s.shortcut('f8');
  const [job] = s.jobs;
  assert.deepEqual(job.env, {
    STORM_VOICE_WAKE: 'Hello Atlas', STORM_VOICE_CLOSE: 'End message',
    STORM_VOICE_MODEL: 'base', STORM_VOICE_LANGUAGE: 'auto', STORM_VOICE_MICROPHONE: 'alsa_input.usb-01:2',
    STORM_VOICE_MODE: 'draft',
  });
  assert.match(s.screen(), /Dictate.*Starting.*F8 cancel/);
  job.send('draft please use /new');
  assert.equal(s.draft(), 'Existing please use /new');
  assert.deepEqual(s.messages, []);
  assert.ok(job.stopped);
  assert.equal(s.status(), 'off');
  assert.equal(s.screen(), '');
});

test('F8 cancels its own capture and refuses conflicts, mode crossover and stale transcripts', async () => {
  const conflicted = session('Hey Storm', 'Radio over', { STORM_VOICE_F8: 'storm' });
  conflicted.conflicts.f8 = { kind: 'keybinding' };
  await conflicted.shortcut('f8');
  assert.equal(conflicted.jobs.length, 0);
  assert.match(conflicted.notices.at(-1), /F8 is assigned/);

  const cancelled = session('Hey Storm', 'Radio over', { STORM_VOICE_F8: 'storm' });
  await cancelled.shortcut('f8');
  const [cancelledJob] = cancelled.jobs;
  await cancelled.shortcut('f8');
  assert.ok(cancelledJob.stopped);
  cancelledJob.send('draft too late');
  assert.equal(cancelled.draft(), 'Existing draft');

  const draft = session('Hey Storm', 'Radio over', { STORM_VOICE_F8: 'storm' });
  await draft.shortcut('f8');
  const [draftJob] = draft.jobs;
  draftJob.send('listening');
  await draft.shortcut('f9');
  assert.equal(draft.jobs.length, 1);
  assert.ok(draft.notices.at(-1).includes('cancel it with F8'));
  draftJob.send('question do not send');
  assert.ok(draftJob.stopped);
  assert.deepEqual(draft.messages, []);
  assert.equal(draft.draft(), 'Existing draft');

  const chat = session('Hey Storm', 'Radio over', { STORM_VOICE_F8: 'storm' });
  chat.submit('/heystorm on');
  const [chatJob] = chat.jobs;
  assert.equal(chatJob.env.STORM_VOICE_MODE, 'chat');
  await chat.shortcut('f8');
  assert.equal(chat.jobs.length, 1);
  assert.equal(chatJob.stopped, false);
  chatJob.send('draft do not insert');
  assert.ok(chatJob.stopped);
  assert.deepEqual(chat.messages, []);
  assert.equal(chat.draft(), 'Existing draft');

  const stale = session('Hey Storm', 'Radio over', { STORM_VOICE_F8: 'storm' });
  await stale.shortcut('f8');
  const [staleJob] = stale.jobs;
  stale.event('session_switch');
  staleJob.send('draft late words');
  assert.ok(staleJob.stopped);
  assert.equal(stale.draft(), 'Existing draft');
});

test('F9 confirmations cannot overlap, and F8 cannot start while one is pending', async () => {
  const s = session('Hey Storm', 'Radio over', { STORM_VOICE_F8: 'storm' });
  let accept;
  let confirmations = 0;
  s.ctx.ui.confirm = () => {
    confirmations++;
    return new Promise(resolve => { accept = resolve; });
  };
  const first = s.shortcut('f9');
  await s.shortcut('f9');
  await s.shortcut('f8');
  assert.equal(confirmations, 1);
  assert.equal(s.jobs.length, 0);
  assert.match(s.notices.at(-1), /confirmation is open/);
  accept(true);
  await first;
  assert.equal(s.jobs.length, 1);
  assert.equal(s.jobs[0].env.STORM_VOICE_MODE, 'chat');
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
  assert.equal(job.env.STORM_VOICE_MODE, 'chat');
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
  assert.equal(job.env.STORM_VOICE_MODE, 'chat');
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
