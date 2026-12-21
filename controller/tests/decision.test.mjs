import assert from 'node:assert/strict';
import test from 'node:test';
import { mkdtempSync, readFileSync, readdirSync, rmSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { DecisionLog, HUMANLESS_POLICY, NORMAL_POLICY } from '../lib/storm-decisions.mjs';
import { fileURLToPath } from 'node:url';

process.env.STORM_THEME = fileURLToPath(new URL('../themes/dusk.json', import.meta.url));
process.env.STORM_VIEW = 'compact';
const { registerStorm, render, renderLaunchBanner, withViewDirectory } = await import('../lib/storm.js');

const launch = { version: '2.0.0', model: 'configured/model', providers: 'both', agents: 5, skills: 6, omp: '19.4.0',
  directory: '~/project/notes' };

test('startup art requires a colored 80-column TTY; compact mode retains launch details', () => {
  const art = readFileSync(new URL('../lib/banner.txt', import.meta.url), 'utf8').replace(/\n+$/u, '').split('\n');
  const rows = renderLaunchBanner(launch, { width: 100, tty: true, color: true, trueColor: false, actualModel: 'actual-model' });
  const plain = rows.map(row => row.replace(/\x1b\[[0-9;]*m/gu, ''));
  assert.equal(plain[0], '');
  assert.deepEqual(plain.slice(1, 1 + art.length).map(row => row.slice(2)), art);
  assert.equal(plain[7], '');
  assert.equal(plain[8], '  ◆ v2.0.0 · actual-model · providers both · 5 agents · 6 skills · Started in: ~/project/notes');
  assert.equal(plain[9], '  powered by omp 19.4.0');
  assert.equal(plain[10], '');
  const expected = [
    '◆ STRM AI · 2.0.0 · configured/model',
    '  providers both · 5 agents · 6 skills · Started in: ~/project/notes',
    '  powered by omp 19.4.0',
  ];
  const narrow = renderLaunchBanner(launch, { width: 79, tty: true, color: true });
  assert.deepEqual(narrow.map(row => row.replace(/\x1b\[[0-9;]*m/gu, '')), expected);
  assert.deepEqual(renderLaunchBanner(launch, { width: 100, tty: true, color: false }), expected);
  assert.deepEqual(renderLaunchBanner(launch, { width: 100, tty: false, color: true }), expected);
  const warned = renderLaunchBanner({...launch, authWarnings: ['Claude not signed in (Reviewer)']},
    { width: 79, tty: true, color: false }).map(row => row.replace(/\x1b\[[0-9;]*m/gu, ''));
  assert.ok(warned.some(row => row.includes('⚠ Claude not signed in (Reviewer)')));
  assert.ok(warned.some(row => row.includes('Sign in from strm ai → Advanced → Setup')));
  assert.ok(rows[1].includes('\x1b[38;5;189m█'));
  assert.ok(rows[1].includes('\x1b[38;5;103m╗'));
  assert.doesNotMatch(rows.join(''), /\x1b\[38;2;/);
  const todo = { phase: 'Install', items: [{ text: 'Check', state: 'done' }, { text: 'Activate', state: 'open' }] };
  assert.match(render({ todo }, 0).at(-1), /Install.*50%/);
});

test('chat status distinguishes live and parked approvals without shifting the task row', () => {
  const plain = row => row.replace(/\x1b\[[0-9;]*m/gu, '');
  const state = {
    mode: 'humanless', view: 'detailed', busy: true,
    agents: [{ state: 'running' }, { state: 'waiting' }, { state: 'parked' }],
    approvals: new Map(),
  };
  const idle = {};
  const parked = { decisions: [{ kind: 'park', review: 'pending' }] };
  assert.equal(plain(render(idle, 0, 140)[0]), 'mode: ◇ normal · orchestrator: ✓ idle · agents: none · view: compact');
  assert.equal(plain(render(state, 0, 140)[0]),
    'mode: ◆ humanless · orchestrator: ● working · agents: 1 working, 1 waiting, 1 parked · view: detailed');
  assert.match(plain(render(parked, 0, 140)[0]), /orchestrator: parked: \/decisions/);
  state.approvals.set('call', 'An active approval prompt');
  assert.match(plain(render(state, 0, 140)[0]), /orchestrator: ⚠ awaiting approval/);
  for (const columns of [22, 80]) {
    const rows = render(state, 0, columns).slice(0, -1).map(plain);
    assert.equal(rows.length, render(idle, 0, columns).length - 1);
    assert.ok(rows.every(row => row.length <= columns));
    assert.match(rows.at(-1), /view: detailed$/);
  }
});

test('live status follows detached jobs and approval prompts through completion', async t => {
  const previous = globalThis.__chainingStormUI;
  delete globalThis.__chainingStormUI;
  t.after(() => {
    if (previous === undefined) delete globalThis.__chainingStormUI;
    else globalThis.__chainingStormUI = previous;
  });
  const listeners = new Map(), bus = new Map(), branch = [];
  let widget;
  registerStorm({
    on: (name, handler) => listeners.set(name, handler),
    events: { on: (name, handler) => { bus.set(name, handler); } },
    registerTool() {}, registerCommand() {}, appendEntry() {},
    typebox: { Type: { Unsafe: schema => schema } },
  });
  const ctx = {
    hasUI: true, ui: { setWidget: (_key, factory) => { widget = factory({}); } },
    sessionManager: { getBranch: () => branch },
    setInterval: () => 1, clearTimer() {},
  };
  const emit = (name, data = {}, context = ctx) => listeners.get(name)(data, context);
  const progress = (id, status, detached) => bus.get('task:subagent:progress')({ progress: { id, status }, detached });
  const status = () => widget.render(140)[0].replace(/\x1b\[[0-9;]*m/gu, '');
  const prompt = { toolCallId: 'approval', toolName: 'bash' };
  await emit('session_start');
  await emit('agent_start');
  await emit('tool_result', { toolName: 'task', details: {
    async: { state: 'running' }, progress: [{ id: 'one', status: 'pending' }],
  } });
  progress('two', 'running', true);
  assert.match(status(), /orchestrator: ● working/);
  await emit('agent_end');
  assert.match(status(), /orchestrator: waiting: background job/);

  emit('tool_approval_requested', prompt, { ...ctx, hasUI: false });
  assert.match(status(), /orchestrator: waiting: background job/);
  emit('tool_approval_requested', prompt);
  assert.match(status(), /orchestrator: ⚠ awaiting approval/);
  emit('tool_approval_resolved', prompt);
  assert.match(status(), /orchestrator: waiting: background job/);
  emit('tool_approval_requested', prompt);
  await emit('agent_end');
  assert.match(status(), /orchestrator: waiting: background job/);

  progress('two', 'aborted', true);
  assert.match(status(), /orchestrator: waiting: background job/);
  progress('one', 'completed', true);
  await emit('tool_result', { toolName: 'task', details: {
    async: { state: 'running' }, progress: [{ id: 'two', status: 'running' }],
  } });
  assert.match(status(), /orchestrator: ✓ idle/);

  progress('old', 'running', true);
  branch.push({ type: 'custom', customType: 'storm-agent', timestamp: new Date().toISOString(),
    data: { id: 'old', status: 'running', detached: true } });
  await emit('session_switch', { type: 'session_switch' });
  assert.match(status(), /orchestrator: ✓ idle/);
});

test('Storm ships color literals only in the theme catalog', () => {
  const root = fileURLToPath(new URL('../', import.meta.url));
  const offenders = [];
  function visit(path) {
    for (const entry of readdirSync(join(root, path), { withFileTypes: true })) {
      if (entry.name.startsWith('.') || (!path && ['themes', 'tests'].includes(entry.name))) continue;
      const file = join(path, entry.name);
      if (entry.isDirectory()) visit(file);
      else if (entry.isFile() && /\.(?:css|html|svg|[cm]?js|ts|py|json|ya?ml)$/u.test(file)
               && /#[a-f\d]{3,4}(?![\w-])|#[a-f\d]{6}(?:[a-f\d]{2})?(?![\w-])/iu.test(readFileSync(join(root, file), 'utf8')))
        offenders.push(file);
    }
  }
  visit('');
  assert.deepEqual(offenders, [], 'move literal colors to controller/themes/');
});

test('Humanless counts specialist launch failures and enforces stall and estimate thresholds', async t => {
  const previous = { chaining: globalThis.__chainingStormUI, ui: process.env.STORM_UI };
  t.after(() => {
    if (previous.chaining === undefined) delete globalThis.__chainingStormUI;
    else globalThis.__chainingStormUI = previous.chaining;
    if (previous.ui === undefined) delete process.env.STORM_UI;
    else process.env.STORM_UI = previous.ui;
  });
  delete process.env.STORM_UI;
  delete globalThis.__chainingStormUI;

  const listeners = new Map();
  const bus = new Map();
  const commands = new Map();
  const tools = new Map();
  let time = 0, tick;
  const messages = [];
  const entries = [];
  const pi = {
    on: (name, handler) => listeners.set(name, handler),
    events: { on: (name, handler) => { bus.set(name, handler); return () => bus.delete(name); } },
    registerCommand: (name, spec) => commands.set(name, spec),
    registerTool: spec => tools.set(spec.name, spec),
    typebox: { Type: { Unsafe: schema => schema } },
    appendEntry: (type, data) => entries.push({ type, data }),
    sendMessage: message => messages.push(message),
  };
  registerStorm(pi, { exec: () => assert.fail('Starting a turn must not call a legacy backend'), now: () => time });
  const ctx = { agent: { kind: 'main' }, ui: { notify() {}, setWidget() {} },
    setInterval: callback => { tick = callback; return 1; }, clearTimer: () => { tick = undefined; } };
  const start = () => listeners.get('before_agent_start')({ systemPrompt: [], reason: 'user' }, ctx);
  assert.ok((await start()).systemPrompt.includes(NORMAL_POLICY));
  await commands.get('mode').handler('humanless', ctx);
  assert.ok((await start()).systemPrompt.includes(HUMANLESS_POLICY));
  const context = listeners.get('context')({ messages: [
    { role: 'custom', customType: 'storm-brain-context', content: 'old workspace snapshot' },
    { role: 'toolResult', toolName: 'brain_find', content: [{ type: 'text', text: 'old private result' }] },
    { role: 'user', content: 'continue' },
  ] });
  assert.deepEqual(context.messages.map(message => message.content), [
    [{ type: 'text', text: 'private brain result withheld' }], 'continue',
  ]);
  const input = { tasks: [
    { agent: 'reviewer', task: 'Review the change' },
    { agent: 'reviewer-b', task: 'Review the change independently' },
  ] };
  const mixedFailure = async callId => {
    listeners.get('tool_call')({ toolName: 'task', toolCallId: callId, input }, ctx);
    await listeners.get('tool_result')({
      toolName: 'task', toolCallId: callId, isError: false,
      details: { results: [
        { index: 0, id: `${callId}-reviewer`, agent: 'reviewer', exitCode: 0, requests: 1 },
        { index: 1, id: `${callId}-reviewer-b`, agent: 'reviewer-b', exitCode: 1, requests: 0, error: 'Model unavailable' },
      ] },
    }, ctx);
  };
  await mixedFailure('first');
  listeners.get('tool_call')({ toolName: 'task', toolCallId: 'second', input }, ctx);
  await listeners.get('tool_result')({
    toolName: 'task', toolCallId: 'second', isError: false,
    details: { async: { state: 'running' }, results: [{ index: 0, agent: 'reviewer', exitCode: 0, requests: 1 }] },
  }, ctx);
  bus.get('task:subagent:progress')({
    detached: true, parentToolCallId: 'second', index: 1,
    progress: { id: 'second-reviewer-b', agent: 'reviewer-b', status: 'failed', requests: 0 },
  });
  assert.ok(messages.some(message => message.content.includes('reviewer-b could not launch in two attempts')));
  const third = listeners.get('tool_call')({ toolName: 'task', toolCallId: 'third', input }, ctx);
  assert.equal(third.block, true);
  assert.match(third.reason, /Two specialist launch attempts already failed/);
  assert.equal(entries.filter(entry => entry.type === 'storm-launch-failures').length, 2);

  await listeners.get('tool_result')({
    toolName: 'todo', details: { op: 'init', phases: [{ name: 'Work', tasks: [{ content: 'Review', status: 'in_progress' }] }] },
  }, ctx);
  await listeners.get('agent_start')({}, ctx);
  const count = text => messages.filter(message => message.content.includes(text)).length;
  time = 15 * 60_000 - 1;
  tick();
  assert.equal(count('No progress for 15 min'), 0);
  time++;
  tick();
  assert.equal(count('No progress for 15 min'), 1);
  time = 30 * 60_000;
  tick();
  tick();
  assert.equal(count('No to-do change for 30 min'), 1);
  assert.equal(count('No progress for 15 min'), 1);

  const estimate = args => tools.get('brief_estimate').execute('brief', args, undefined, undefined, ctx);
  await estimate({ brief: 'Time bound', minutes: 1, usd: 5 });
  time += 119_999;
  tick();
  assert.equal(count('Time bound reached'), 0);
  time++;
  tick();
  assert.equal(count('Time bound reached twice its time estimate'), 1);
  await estimate({ brief: 'Cost bound', minutes: 60, usd: 1 });
  const charge = () => listeners.get('message_end')({ message: { role: 'assistant', usage: { cost: { total: 1 } } } }, ctx);
  charge();
  assert.equal(count('Cost bound reached'), 0);
  charge();
  assert.equal(count('Cost bound reached twice its cost estimate'), 1);
});

const choice = { task: 'Parser', decision: 'Reuse parser', options_considered: ['Existing parser', 'Replacement'], reason: 'Preserve compatibility', reversible: 'yes', undo_steps: ['Restore only parser branch after checking later edits'], files: ['src/parser.mjs'], commits: [], checks: ['Synthetic check: no model run'] };
const approval = { proposed_action: 'Publish release', why_approval: 'External publication', affected_items: ['Publish', 'Announce'], recommendation: 'Review frozen build first' };
function setup(t) {
  const root = mkdtempSync(join(homedir(), 'decision-test-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const open = id => new DecisionLog(join(root, 'session.jsonl'), id, withViewDirectory);
  return { root, open, log: open('run1') };
}
test('call ID binds kind and sanitized payload even after an approval', t => {
  const { log, open } = setup(t);
  log.record('park', approval, 'same');
  log.review('D01', 'approved');
  const resumed = open('run1');
  const equivalent = Object.fromEntries(Object.entries({ ...approval, proposed_action: ' Publish\t release\n' }).reverse());
  assert.equal(resumed.record('park', equivalent, 'same').id, 'D01');
  const bytes = readFileSync(log.path);
  assert.throws(() => resumed.record('park', { ...approval, proposed_action: 'Publish another build' }, 'same'), /different kind or payload/);
  assert.throws(() => resumed.record('record', choice, 'same'), /different kind or payload/);
  assert.deepEqual(readFileSync(log.path), bytes);
});

test('records the selected model on a new native session', t => {
  const keys = ['STORM_UI', 'STORM_RESUMING', 'STORM_SESSION_MODEL', 'STORM_SESSION_NAME'];
  const previous = Object.fromEntries(keys.map(key => [key, process.env[key]]));
  const previousListener = globalThis.__stormSessionModelListener;
  t.after(() => {
    for (const key of keys) {
      if (previous[key] === undefined) delete process.env[key];
      else process.env[key] = previous[key];
    }
    if (previousListener === undefined) delete globalThis.__stormSessionModelListener;
    else globalThis.__stormSessionModelListener = previousListener;
  });
  delete globalThis.__stormSessionModelListener;
  process.env.STORM_UI = 'off';
  process.env.STORM_RESUMING = '0';
  process.env.STORM_SESSION_MODEL = 'openai-codex/sol:high';
  delete process.env.STORM_SESSION_NAME;
  const listeners = new Map();
  const entries = [];
  registerStorm({
    on: (event, listener) => listeners.set(event, listener),
    appendEntry: (type, data) => entries.push({ type, data }),
  });
  listeners.get('session_start')({}, {
    agent: { kind: 'main' },
    sessionManager: { getSessionFile: () => '/tmp/session.jsonl', getBranch: () => [] },
  });
  assert.deepEqual(entries, [{ type: 'storm-session-model', data: { model: 'openai-codex/sol:high' } }]);
  delete globalThis.__stormSessionModelListener;
  registerStorm({
    on: (event, listener) => listeners.set(event, listener),
    appendEntry: (type, data) => entries.push({ type, data }),
    getThinkingLevel: () => 'xhigh',
  });
  listeners.get('session_start')({}, {
    model: { provider: 'local', id: 'native' },
    sessionManager: { getSessionFile: () => '/tmp/native.jsonl' },
  });
  assert.equal(entries.at(-1).data.model, 'local/native:xhigh');
});
