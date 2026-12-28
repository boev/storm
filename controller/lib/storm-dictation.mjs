// Sends dictated text when it ends with a phrase from dictation.end. OMP owns the microphone and the
// recognizer; this only reads the editor. It cannot see whether the microphone is on. Speech is text that
// changes at least twice without a key press: typing and pasting come with keys, and a restored draft or an
// external editor changes the text once. So a phrase in your own text never sends it.
const POLL_MS = 150;
const STEADY_MS = 1000; // OMP rewrites its preview while you speak. Act only on text that has settled.
const TYPING_MS = 400;
const REPEAT_MS = 2000;
const NOT_A_KEY = /^\x1b\[(?:[IO]$|<)/; // Window focus and mouse reports.
// The recognizer or you may say the usual start phrase like this. Closer variants need no entry.
const HEARD_AS = new Map([['hey storm', ['^haze storm', '^hello storm', '^k storm', '^okay storm']]]);

const words = text => [...text.matchAll(/[\p{Alphabetic}\p{N}]+/gu)]
  .map(match => ({ text: match[0].toLowerCase(), from: match.index, to: match.index + match[0].length }));

const plain = text => words(text).map(word => word.text).join(' ');

function distance(a, b) {
  let row = Array.from({ length: b.length + 1 }, (_, i) => i);
  for (let i = 1; i <= a.length; i++) {
    const next = [i];
    for (let j = 1; j <= b.length; j++) {
      next[j] = Math.min(next[j - 1] + 1, row[j] + 1, row[j - 1] + (a[i - 1] === b[j - 1] ? 0 : 1));
    }
    row = next;
  }
  return row[b.length];
}

/** The first place where something like one of the phrases was heard. Spaces, punctuation and one wrong letter
 * in four do not matter. A start phrase that is not exact, or is marked ^, must open a sentence: "regarding
 * Haystorm" is no start. */
export function hear(text, phrases, ends = false) {
  const heard = words(text);
  let best;
  // A place that overlaps the first one can fit better: "one over and out submit" ends after "one".
  for (let first = 0; first < heard.length && !(heard[first].from >= best?.to); first++) {
    const opens = /(?:^|[.!?…]\s)\s*$/.test(text.slice(Math.max(0, heard[first].from - 9), heard[first].from));
    for (const marked of phrases) {
      const phrase = marked.replace('^', '');
      if (phrase !== marked && !opens) continue;
      const slack = phrase.length < 6 ? 0 : Math.floor(phrase.length / 4);
      // "On hover and submit" lacks a word of "over and out submit".
      const shortest = phrase.length - (ends ? Math.min(slack, 1) : slack);
      let joined = '';
      for (let last = first; last < heard.length; last++) {
        joined += heard[last].text;
        if (joined.length > phrase.length + slack) break;
        // "Haystorm" may begin a message. A single word never sends one.
        if (joined.length < shortest || (ends && last === first)) continue;
        const wrong = joined === phrase ? 0 : distance(joined, phrase);
        if (wrong > slack || wrong >= best?.wrong) continue;
        if (!ends && wrong && (!opens || joined[0] !== phrase[0])) continue;
        // "Say over and out, then wait" goes on after the phrase, so it is not the end.
        const after = text.slice(heard[last].to);
        if (ends && !/^(\s*[.!?…]|[\s,;:]*$)/.test(after)) continue;
        best = { wrong, from: heard[first].from, to: heard[last].to + after.match(/^(?:[\s.,;:!?…]|[-–](?=\s))*/)[0].length };
      }
    }
  }
  return best;
}

function parse(setting, start = false) {
  return (setting ?? '').split(',').map(phrase => words(phrase).map(word => word.text)).filter(phrase => phrase.length)
    .flatMap(([first, ...rest]) => [
      [first, ...rest].join(' '),
      ...(start ? HEARD_AS.get([first, ...rest].join(' ')) ?? [] : []),
      // The recognizer often loses a short first word such as "Hey".
      ...(start && first.length <= 3 && rest.length ? [`^${rest.join(' ')}`] : []),
    ]).map(phrase => phrase.replaceAll(' ', ''));
}

/** What to send and what stays in the editor. `typed` is the part that did not come from speech. */
export function spoken(text, typed, starts, ends) {
  // Speech was put inside your own text: leave it to you.
  if (!text.startsWith(typed)) return;
  const speech = text.slice(typed.length);
  const end = hear(speech, ends, true);
  if (!end) return;
  const said = speech.slice(0, end.from).replace(/(?:[\s,;:]|\s[-–])+$/, '');
  const left = speech.slice(end.to);
  // Without a start phrase the end phrase does what Enter does: it sends the whole draft.
  if (!starts.length) return { message: (typed + said).trim(), left };
  // A start phrase leaves out earlier talk. If it was not heard, or nothing follows it, send all that was said.
  const start = hear(said, starts);
  const message = start ? said.slice(start.to).trim() || said.slice(0, start.from) && said : said;
  return { message: message.trim(), left: typed + left };
}

export function registerDictation(pi, { start, end, main, now = Date.now }) {
  const starts = parse(start, true);
  const ends = parse(end);
  if (!ends.length) return;
  let text = '';
  let typed = '';
  let changed = 0;
  let changes = 0; // Without a key press since the last one.
  let heardAt; // The change that was already searched for the phrases.
  let key = -Infinity;
  let sent = { text: '', at: -Infinity };
  let timer;
  let unsubscribe;
  const poll = ctx => {
    const current = ctx.ui.getEditorText();
    if (current !== text) {
      const before = text;
      text = current;
      changed = now();
      if (!text || changed - key < TYPING_MS) { typed = text; changes = 0; }
      else if (++changes === 1) {
        typed = before;
        // With noise in the room the recognizer goes on and writes the sentence that was just sent again,
        // complete from the start. New speech begins with a part of a sentence.
        const added = text.slice(typed.length);
        if (text.startsWith(typed) && changed - sent.at < REPEAT_MS && hear(added, ends, true) && sent.text.endsWith(plain(added))) {
          sent.at = changed;
          changes = 0;
          ctx.ui.setEditorText(text = typed);
        }
      }
      return;
    }
    if (!text || !changes || now() - changed < STEADY_MS) return;
    if (changes === 1) {
      if (hear(text, ends, true)) { typed = text; changes = 0; }
      return;
    }
    if (heardAt === changed) return;
    heardAt = changed;
    const result = spoken(text, typed, starts, ends);
    if (!result) return;
    sent = { text: plain(text), at: now() };
    typed = text = result.left;
    changes = 0;
    ctx.ui.setEditorText(text);
    if (result.message) pi.sendUserMessage(result.message, { deliverAs: 'followUp' });
  };
  const begin = (_event, ctx) => {
    if (!main(ctx) || !ctx.hasUI) return;
    text = typed = ctx.ui.getEditorText();
    changes = 0;
    key = -Infinity;
    sent = { text: '', at: -Infinity };
    unsubscribe?.();
    // Every key counts, also one that changes nothing: it opens the external editor or the history.
    unsubscribe = ctx.ui.onTerminalInput?.(data => {
      if (NOT_A_KEY.test(data)) return;
      key = now();
      typed = text;
      changes = 0;
    });
    if (timer) ctx.clearTimer(timer);
    timer = ctx.setInterval(() => poll(ctx), POLL_MS);
  };
  pi.on('session_start', begin);
  pi.on('session_switch', begin);
}
