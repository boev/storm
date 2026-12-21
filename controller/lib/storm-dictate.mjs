import { spawn } from 'node:child_process';
import { createInterface } from 'node:readline';

const usage = '/heystorm on | off';
const flat = '──────────';
const migration = `F8 · Dictate draft · F9 · Hey Storm · ${usage}`;
const display = text => text.replace(/[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/gu, ' ').trim();
const voiceKeys = ['STORM_VOICE_WAKE', 'STORM_VOICE_CLOSE', 'STORM_VOICE_MODEL', 'STORM_VOICE_LANGUAGE', 'STORM_VOICE_MICROPHONE'];

function capture(receive, finish, selectedEnv) {
  const child = spawn(process.env.STRM_EXTENSION_CLI, ['__dictate', '--voice-chat'], {
    cwd: '/', env: { HOME: process.env.HOME, XDG_DATA_HOME: process.env.XDG_DATA_HOME, ...selectedEnv },
    stdio: ['pipe', 'pipe', 'ignore'],
  });
  const lines = createInterface({ input: child.stdout, crlfDelay: Infinity });
  lines.on('line', receive);
  child.once('error', () => finish('Could not launch local dictation.'));
  child.once('close', code => finish(code === 0 ? '' : 'Local dictation failed. Check Bubblewrap, PipeWire and Whisper.'));
  // The worker watches this pipe even while loading and decoding. EOF also covers a crashed TUI.
  const closed = new Promise(resolve => child.once('close', resolve));
  return () => {
    child.stdin.destroy();
    return closed;
  };
}

export function registerDictation(pi, start = capture, wrap = text => [text], env = process.env) {
  const { STORM_VOICE_WAKE: wake, STORM_VOICE_CLOSE: close } = env;
  const pattern = wake && close ? `${wake} … ${close}` : 'Voice phrases unavailable';
  let active, generation = 0, pending, auto = false, closing;
  const local = ctx => !auto && ctx.hasUI && ctx.mode === 'tui' && ctx.agent?.kind !== 'sub';
  const phase = job => job.wave ? 'Speaking' : job.phase;
  const status = mode => {
    const job = active && (!mode || active.mode === mode) ? active : undefined;
    if (!job) return 'off';
    return job.mode === 'draft' ? `draft · ${phase(job)}` : `on · ${phase(job)} · messages ${job.count}`;
  };
  const workerEnv = mode => Object.fromEntries([
    ...voiceKeys.filter(key => typeof env[key] === 'string').map(key => [key, env[key]]),
    ['STORM_VOICE_MODE', mode],
  ]);
  const show = ctx => {
    const job = active;
    if (!job) return ctx.ui.setWidget('storm-dictate', undefined, { placement: 'aboveEditor' });
    if (job.ui) return job.ui.requestRender();
    ctx.ui.setWidget('storm-dictate', ui => {
      job.ui = ui;
      return {
        render(width) {
          if (job !== active) return [];
          const compact = width < 58;
          const meter = (job.wave || flat).slice(compact ? -6 : 0);
          const draft = job.mode === 'draft';
          const name = compact ? 'Mic' : draft ? 'Dictate' : 'Hey Storm';
          const hint = !draft && job.open ? ` · waiting for ${close}` : '';
          const model = display(ctx.model?.name || 'current chat');
          const info = compact || draft ? '' : ` · messages ${job.count} · ${model}`;
          const control = draft ? 'F8 cancel' : 'F9 stop';
          return wrap(`● ${name}  ${meter}  ${phase(job)}${hint} · ${control}${info}`, width);
        },
        invalidate() {},
        dispose() { job.ui = undefined; },
      };
    }, { placement: 'aboveEditor' });
  };
  const stop = () => {
    generation++;
    pending = undefined;
    const job = active;
    active = undefined;
    clearTimeout(job?.timer);
    if (job?.cancel) closing = job.cancel();
    job?.unsubscribe?.();
  };
  const off = (_event, ctx) => {
    stop();
    if (local(ctx)) show(ctx);
  };
  const duringAuto = async (ctx, run) => {
    if (auto) return false;
    auto = true;
    try {
      stop();
      show(ctx);
      await closing;
      return await run();
    } finally {
      auto = false;
    }
  };
  const stopChat = ctx => {
    if (active?.mode === 'chat' || pending) stop();
    if (local(ctx)) show(ctx);
  };
  const activate = (ctx, mode = 'chat') => {
    if (active) {
      if (active.mode === mode) return show(ctx);
      ctx.ui.notify(mode === 'draft' ? 'Hey Storm is active · stop it with F9 before using F8.'
        : 'Dictate is active · cancel it with F8 before using Hey Storm.', 'warning');
      return;
    }
    if (pending) {
      ctx.ui.notify('Hey Storm confirmation is open · finish or cancel it first.', 'warning');
      return;
    }
    if (mode === 'chat' && (!wake || !close)) {
      return ctx.ui.notify('Relaunch with an updated Storm launcher for voice phrases.', 'error');
    }
    if (mode === 'chat' && (!ctx.model || typeof pi.sendUserMessage !== 'function')) {
      return ctx.ui.notify('Hey Storm requires an active chat model.', 'error');
    }
    if (start === capture && !process.env.STRM_EXTENSION_CLI) {
      return ctx.ui.notify('Start Storm with strm ai to use local dictation.', 'error');
    }
    generation++;
    const job = { mode, phase: 'Starting', session: ctx.sessionManager.getSessionId(), sending: 0, count: 0 };
    active = job;
    const setPhase = (label, duration, next) => {
      clearTimeout(job.timer);
      job.phase = label;
      show(ctx);
      if (duration) {
        job.timer = setTimeout(() => {
          if (active === job) next();
        }, duration);
        job.timer.unref?.();
      }
    };
    const ready = () => setPhase('Ready');
    const result = label => setPhase(label, 1800, ready);
    const finish = message => {
      if (active !== job) return;
      off(null, ctx);
      if (message) ctx.ui.notify(message, 'error');
    };
    const submit = async words => {
      if (!words || !ctx.model || ctx.sessionManager.getSessionId() !== job.session) {
        return finish('Voice message not sent. Check the current chat and model.');
      }
      try {
        // sendUserMessage can remain pending for the full agent turn.
        const busy = job.sending > 0 || !ctx.isIdle();
        job.sending++;
        let delivered = false;
        setPhase('Sending', 500, () => result(delivered ? (busy ? 'Queued' : 'Sent') : 'Submitted'));
        const delivery = pi.sendUserMessage(words, busy ? { deliverAs: 'followUp' } : undefined);
        job.count++;
        show(ctx);
        await delivery;
        delivered = true;
      } catch {
        finish('Voice delivery failed. Check chat history before repeating.');
      } finally {
        job.sending--;
      }
    };
    const receive = line => {
      if (active !== job) return;
      if (line.startsWith('error ')) return finish(line.slice(6));
      if (line === 'replaced' || line === 'idle') {
        finish();
        ctx.ui.notify(line === 'replaced' ? 'Microphone moved to another chat.' : 'Hey Storm off · 30 seconds of silence', 'info');
        return;
      }
      if (!local(ctx) || ctx.sessionManager.getSessionId() !== job.session) {
        return finish('Dictation stopped because the active chat changed.');
      }
      if (line === 'listening') {
        job.open = false;
        return setPhase(mode === 'draft' ? 'Listening' : 'Ready');
      }
      if (/^level [0-8]$/.test(line)) {
        const level = Number(line.at(-1));
        job.wave = level ? (job.wave || flat).slice(1) + ' ▁▂▃▄▅▆▇█'[level] : '';
        return show(ctx);
      }
      if (line === 'transcribing') return setPhase('Transcribing');
      if (mode === 'chat' && job.phase === 'Starting') return finish('Unexpected local voice response.');
      if (mode === 'draft') {
        if (line === 'cancelled') return finish();
        if (!line.startsWith('draft ')) return finish('Unexpected local voice response for Dictate.');
        const words = display(line.slice(6));
        if (!words) return finish('No speech was transcribed.');
        try {
          if (typeof ctx.ui.pasteToEditor !== 'function') {
            return finish('The current OMP editor does not support inserting dictation.');
          }
          ctx.ui.pasteToEditor(words);
          finish();
        } catch {
          finish('Could not insert local dictation into the editor.');
        }
        return;
      }
      if (line.startsWith('draft ')) return finish('Unexpected local voice response for Hey Storm.');
      if (line === 'pending') {
        job.open = true;
        return setPhase('Listening');
      }
      if (line === 'missed') return result('End · no wake phrase detected');
      if (line === 'cancelled') return result('End · message discarded');
      if (line === 'reset') return job.open ? result('End · message expired') : ready();
      if (line.startsWith('question ')) return void submit(display(line.slice(9)));
      finish('Unexpected local voice response.');
    };
    try {
      const cancel = start(receive, finish, workerEnv(mode));
      if (active === job) job.cancel = cancel;
      else cancel?.();
    } catch {
      finish('Could not launch local dictation.');
    }
    if (active !== job) return;
    job.unsubscribe = ctx.ui.onTerminalInput?.(data => {
      if (data === '\x03' || data === '\x1a' || /^\x1b\[(99|122)(?::[\d:]*)?;5(?::[12])?u$/.test(data)) finish();
    });
    show(ctx);
  };
  const confirmStart = async (ctx, signal) => {
    if (active) {
      if (active.mode === 'draft') ctx.ui.notify('Dictate is active · cancel it with F8 before using Hey Storm.', 'warning');
      return;
    }
    if (pending) {
      ctx.ui.notify('Hey Storm confirmation is already open.', 'warning');
      return;
    }
    const confirmation = { generation, session: ctx.sessionManager.getSessionId() };
    pending = confirmation;
    try {
      const ok = await ctx.ui.confirm('Start Hey Storm?',
        `Background mic moves to this chat · local Whisper → current chat model · ${pattern} · F9 stops · off after 30 seconds of silence`);
      if (pending !== confirmation) return;
      pending = undefined;
      if (ok && !signal?.aborted && confirmation.generation === generation && local(ctx)
        && ctx.sessionManager.getSessionId() === confirmation.session && !active) activate(ctx, 'chat');
    } finally {
      if (pending === confirmation) pending = undefined;
    }
  };
  for (const event of ['session_start', 'session_switch', 'session_clear', 'session_branch', 'session_tree',
    'session_before_switch', 'session_before_branch', 'session_before_tree']) pi.on(event, off);
  pi.on('session_shutdown', stop);
  pi.on('input', (event, ctx) => {
    if (!local(ctx) || event.source !== 'interactive' || event.images?.length) return;
    const match = /^\/(heystorm|dictate)(?:\s+(.*))?$/i.exec(event.text.trim());
    if (!match) return;
    const [, command, value] = match.map(part => part?.toLowerCase());
    // Old draft commands must never opt someone into sending text to a model.
    if (value === 'off') stopChat(ctx);
    if (command === 'dictate') ctx.ui.notify(migration, 'info');
    else if (value === 'on') activate(ctx, 'chat');
    else if (!value || value === 'off') ctx.ui.notify(`Hey Storm ${status('chat')} · ${pattern} · ${usage}`, 'info');
    else ctx.ui.notify(usage, 'error');
    return { handled: true };
  });
  // Only the interactive input hook can start directly, never extension or RPC dispatch.
  pi.registerCommand('heystorm', { description: `Background mic · ${pattern} → current chat · on | off`,
    handler: async (_args, ctx) => { if (local(ctx)) ctx.ui.notify(usage, 'info'); } });
  pi.registerShortcut?.('f9', { description: 'Toggle Hey Storm', handler: async ctx => {
    if (!local(ctx)) return;
    if (active?.mode === 'chat') off(null, ctx);
    else if (active?.mode === 'draft') ctx.ui.notify('Dictate is active · cancel it with F8 before using Hey Storm.', 'warning');
    else if (pi.getShortcutConflict?.('f9')) ctx.ui.notify('F9 is assigned · /heystorm on', 'warning');
    else await confirmStart(ctx);
  } });
  if (env.STORM_VOICE_F8 === 'storm') pi.registerShortcut?.('f8', { description: 'Dictate one utterance into the editor', handler: async ctx => {
    if (!local(ctx)) return;
    if (active?.mode === 'draft') return off(null, ctx);
    if (active?.mode === 'chat') {
      ctx.ui.notify('Hey Storm is active · stop it with F9 before using F8.', 'warning');
      return;
    }
    if (pending) {
      ctx.ui.notify('Hey Storm confirmation is open · finish or cancel it first.', 'warning');
      return;
    }
    if (pi.getShortcutConflict?.('f8')) {
      ctx.ui.notify('F8 is assigned · Dictate was not started.', 'warning');
      return;
    }
    activate(ctx, 'draft');
  } });
  pi.registerTool({
    name: 'heystorm', label: 'Hey Storm', loadMode: 'essential',
    description: 'Check Hey Storm or turn it on or off only at the user’s request. Confirmation moves the microphone to this chat. Local Whisper sends text between voice.wake and voice.close to the current model. Auto and 30 seconds of silence stop listening. F8 Dictate is a separate draft.',
    parameters: pi.typebox.Type.Unsafe({ type: 'object', additionalProperties: false,
      properties: { mode: { type: 'string', enum: ['on', 'off'] } } }),
    async execute(_id, input, signal, _update, ctx) {
      const answer = text => ({ content: [{ type: 'text', text }] });
      if (!local(ctx)) return answer('Hey Storm requires the main terminal chat.');
      if (input.mode === 'on') await confirmStart(ctx, signal);
      if (input.mode === 'off') stopChat(ctx);
      return answer(`Hey Storm ${status('chat')}`);
    },
  });
  return { status, duringAuto };
}
