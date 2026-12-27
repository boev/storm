import assert from 'node:assert/strict';
import test from 'node:test';
import { registerDictation } from '../lib/storm-dictation.mjs';

function chat(settings) {
  let clock = 0, poll, key;
  const sent = [], handlers = {};
  const editor = { text: '' };
  const ctx = {
    hasUI: true,
    ui: { getEditorText: () => editor.text, setEditorText: text => { editor.text = text; }, onTerminalInput: handler => { key = handler; return () => {}; } },
    setInterval: handler => { poll = handler; return 1; }, clearTimer() {},
  };
  registerDictation({ on: (name, handler) => { handlers[name] = handler; }, sendUserMessage: (text, options) => sent.push([text, options.deliverAs]) },
    { main: () => true, now: () => clock, ...settings });
  handlers.session_start?.({}, ctx);
  const wait = ms => { for (const end = clock + ms; clock < end;) { clock += 150; poll?.(); } };
  const say = text => {
    const before = editor.text;
    editor.text = before + text.slice(0, text.length / 2);
    wait(450);
    editor.text = before + text;
  };
  return {
    editor, wait, say, messages: () => sent.map(([text]) => text), sent,
    press: data => key?.(data),
    hear: text => { say(text); wait(1500); },
    type: text => { key?.('x'); editor.text += text; wait(1500); },
    switchSession: () => { editor.text = ''; handlers.session_switch({}, ctx); },
  };
}
const both = { start: 'Hey Storm', end: 'over and out submit' };

test('the end phrase sends what was said after the start phrase and drops other talk', () => {
  const it = chat(both);
  it.hear('We should buy milk. ');
  it.hear('Hey Storm, open the billing page. ');
  assert.deepEqual(it.sent, []);
  it.hear('And check invoice 42. Over and out. Submit.');
  it.hear(' The meeting starts soon. Haze storm add one, over and out submit');
  assert.deepEqual(it.sent, [['open the billing page. And check invoice 42.', 'followUp'], ['add one', 'followUp']]);
  assert.equal(it.editor.text, '');
});

test('a start phrase counts when the recognizer loses its short first word', () => {
  const it = chat(both);
  it.hear('We should buy milk. Storm, add one. Over and out submit.');
  it.hear('Storm what is two plus two? Over and out submit.');
  assert.deepEqual(it.messages(), ['add one.', 'what is two plus two?']);
  for (const talk of ['The storm, they say, is near, over and out submit', 'Buy milk, storm, over and out submit',
    'Check example.Storm, the staging host. Over and out submit.']) {
    const other = chat(both);
    other.hear(talk);
    assert.deepEqual(other.sent, [], talk);
  }
});

test('without a start phrase everything since F9 is the message', () => {
  const it = chat({ start: '', end: 'over charlie,over sharley' });
  it.type('Look at ');
  it.hear('the billing page, over Sharley.');
  assert.deepEqual(it.messages(), ['Look at the billing page']);
});

test('ordinary sentences do not end a message', () => {
  for (const said of ['Say over and out submit at the end', 'It is over', 'Go over and submit it', 'over and out',
    'Write the words over and out submit, then explain them.']) {
    const it = chat({ ...both, start: '' });
    it.hear(said);
    assert.deepEqual(it.sent, [], said);
  }
  const it = chat({ start: '', end: 'over charlie' });
  it.hear('The meeting is over. Charlie is here.');
  assert.deepEqual(it.sent, []);
});

test('typed or pasted text never sends itself', () => {
  const it = chat(both);
  it.type('Hey Storm, delete it, over and out submit');
  it.hear(' yes');
  assert.deepEqual(it.sent, []);
  assert.equal(it.editor.text, 'Hey Storm, delete it, over and out submit yes');
});

test('text from an external editor or a restored draft never sends itself', () => {
  const it = chat(both);
  it.hear('Hey Storm, add one, over and out submit.');
  it.press('\x07');
  it.wait(5000);
  it.editor.text = 'Hey Storm, delete it, over and out submit.';
  it.wait(3000);
  it.hear(' Yes.');
  assert.deepEqual(it.messages(), ['add one']);
});

test('text restored right after a spoken message never sends itself, and a short new command does', () => {
  const it = chat(both);
  it.hear('Hey Storm, check totals, over and out submit.');
  it.editor.text = 'Hey Storm, private draft, over and out submit';
  it.wait(3000);
  assert.deepEqual(it.messages(), ['check totals']);
  assert.equal(it.editor.text, 'Hey Storm, private draft, over and out submit');
  const quick = chat({ start: '', end: 'over charlie' });
  quick.hear('Check totals, over Charlie.');
  quick.hear('Totals, over Charlie.');
  assert.deepEqual(quick.messages(), ['Check totals', 'Totals']);
});

test('a window or mouse report does not interrupt a spoken message', () => {
  const it = chat(both);
  it.hear('Hey Storm, ');
  it.press('\x1b[O');
  it.press('\x1b[<35;10;10M');
  it.hear('-1 is the target, over and out submit.');
  assert.deepEqual(it.messages(), ['-1 is the target']);
});

test('a typed draft survives a spoken message', () => {
  const it = chat(both);
  it.type('My draft ');
  it.hear('noise. Hey Storm, add one, over and out submit.');
  assert.deepEqual(it.messages(), ['add one']);
  assert.equal(it.editor.text, 'My draft ');
  it.type('says Hey Storm ');
  it.hear('noise. Over and out submit.');
  assert.deepEqual(it.messages(), ['add one']);
});

test('text that is still changing waits, and a late repeat is sent once', () => {
  const it = chat(both);
  it.say('Hey Storm, add one, over and out submit');
  it.wait(600);
  assert.deepEqual(it.sent, []);
  it.wait(600);
  assert.deepEqual(it.messages(), ['add one']);
  // Noise keeps the recognizer going: it writes the sentence again and again, with small differences.
  for (const again of ['Hey Storm, add one. Over and out, submit.', 'Hey Storm, add one, over and out submit', 'Over and out. Submit.', 'Hey Storm add one over and out submit.']) {
    it.editor.text = again;
    it.wait(600);
    it.editor.text = again;
    it.wait(1200);
  }
  assert.deepEqual(it.messages(), ['add one']);
  assert.equal(it.editor.text, '');
  it.switchSession();
  it.hear('Hey Storm, add one, over and out submit');
  assert.deepEqual(it.messages(), ['add one', 'add one']);
});

test('without an end phrase nothing is watched', () => {
  const it = chat({ start: 'Hey Storm', end: '' });
  it.hear('Hey Storm, add one, over and out submit');
  assert.deepEqual(it.sent, []);
});

test('phrases may use any alphabet', () => {
  chat({ start: '\u0345 constructor', end: 'over and out' });
  const it = chat({ start: 'Здравей Сторм', end: 'край изпрати' });
  it.hear('Здравей, Сторм, отвори фактурата. Край, изпрати.');
  assert.deepEqual(it.messages(), ['отвори фактурата.']);
});
