import { spawn } from 'node:child_process';
import { createInterface } from 'node:readline';

const usage = '/heystorm on | off';
const flat = '──────────';
const migration = `F8 · Dictate draft · ${usage} · background mic → current chat`;
const display = text => text.replace(/[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/gu, ' ').trim();
const local = ctx => ctx.hasUI && ctx.mode === 'tui' && ctx.agent?.kind !== 'sub';

function capture(receive, finish, wake, close) {
  const child = spawn(process.env.STRM_EXTENSION_CLI, ['__dictate', '--voice-chat'], {
    cwd: '/', env: { HOME: process.env.HOME, STORM_VOICE_WAKE: wake, STORM_VOICE_CLOSE: close },
    stdio: ['pipe', 'pipe', 'ignore'],
  });
  const lines = createInterface({ input: child.stdout, crlfDelay: Infinity });
  lines.on('line', receive);
  child.once('error', () => finish('Could not launch local dictation.'));
  child.once('close', code => finish(code === 0 ? '' : 'Local dictation failed. Check Bubblewrap, PipeWire and Whisper.'));
  // The worker watches this pipe even while loading and decoding. EOF also covers a crashed TUI.
  return () => child.stdin.destroy();
}

export function registerDictation(pi, start = capture, wrap = text => [text], env = process.env) {
  const { STORM_VOICE_WAKE: wake, STORM_VOICE_CLOSE: close } = env;
  const pattern = wake && close ? `${wake} … ${close}` : 'Voice phrases unavailable';
  let active, generation = 0;
  const phase = job => job.wave ? 'Speaking' : job.phase;
  const status = () => active ? `on · ${phase(active)} · messages ${active.count}` : 'off';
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
          const name = compact ? 'Mic' : 'Hey Storm';
          const hint = job.open ? ` · waiting for ${close}` : '';
          const model = display(ctx.model?.name || 'current chat');
          const info = compact ? '' : ` · messages ${job.count} · ${model}`;
          return wrap(`● ${name}  ${meter}  ${phase(job)}${hint} · F9 stop${info}`, width);
        },
        invalidate() {},
        dispose() { job.ui = undefined; },
      };
    }, { placement: 'aboveEditor' });
  };
  const stop = () => {
    generation++;
    const job = active;
    active = undefined;
    clearTimeout(job?.timer);
    job?.cancel();
    job?.unsubscribe?.();
  };
  const off = (_event, ctx) => {
    stop();
    if (local(ctx)) show(ctx);
  };
  const activate = ctx => {
    if (active) return show(ctx);
    if (!wake || !close) return ctx.ui.notify('Relaunch with an updated Storm launcher for voice phrases.', 'error');
    if (start === capture && !process.env.STRM_EXTENSION_CLI) {
      return ctx.ui.notify('Start Storm with strm ai to use Hey Storm.', 'error');
    }
    if (!ctx.model || typeof pi.sendUserMessage !== 'function') {
      return ctx.ui.notify('Hey Storm requires an active chat model.', 'error');
    }
    generation++;
    const job = { phase: 'Starting', session: ctx.sessionManager.getSessionId(), sending: 0, count: 0 };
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
    job.cancel = start(line => {
      if (active !== job) return;
      if (line.startsWith('error ')) return finish(line.slice(6));
      if (line === 'listening') {
        job.open = false;
        return ready();
      }
      if (job.phase === 'Starting') return finish('Unexpected local voice response.');
      if (/^level [0-8]$/.test(line)) {
        const level = Number(line.at(-1));
        job.wave = level ? (job.wave || flat).slice(1) + ' ▁▂▃▄▅▆▇█'[level] : '';
        return show(ctx);
      }
      if (line === 'transcribing') return setPhase('Transcribing');
      const wasOpen = job.open;
      job.open = line === 'pending';
      if (job.open) return setPhase('Listening');
      if (line === 'missed') return result('End · no wake phrase detected');
      if (line === 'cancelled') return result('End · message discarded');
      if (line === 'reset') return wasOpen ? result('End · message expired') : ready();
      if (line.startsWith('question ')) return void submit(display(line.slice(9)));
      finish('Unexpected local voice response.');
    }, finish, wake, close);
    job.unsubscribe = ctx.ui.onTerminalInput?.(data => {
      if (data === '\x03' || data === '\x1a' || /^\x1b\[(99|122)(?::[\d:]*)?;5(?::[12])?u$/.test(data)) finish();
    });
    show(ctx);
  };
  const confirmStart = async (ctx, signal) => {
    if (active) return;
    const version = generation;
    const ok = await ctx.ui.confirm('Start Hey Storm?',
      `Background mic · local Whisper → current chat · ${pattern} · F9 stops`);
    if (ok && !signal?.aborted && version === generation) activate(ctx);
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
    if (value === 'off') off(null, ctx);
    if (command === 'dictate') ctx.ui.notify(migration, 'info');
    else if (value === 'on') activate(ctx);
    else if (!value || value === 'off') ctx.ui.notify(`Hey Storm ${status()} · ${pattern} · ${usage}`, 'info');
    else ctx.ui.notify(usage, 'error');
    return { handled: true };
  });
  // Only the interactive input hook can start directly, never extension or RPC dispatch.
  pi.registerCommand('heystorm', { description: `Background mic · ${pattern} → current chat · on | off`,
    handler: async (_args, ctx) => { if (local(ctx)) ctx.ui.notify(usage, 'info'); } });
  pi.registerShortcut?.('f9', { description: 'Toggle Hey Storm', handler: async ctx => {
    if (!local(ctx)) return;
    if (active) off(null, ctx);
    else if (pi.getShortcutConflict?.('f9')) ctx.ui.notify('F9 is assigned · /heystorm on', 'warning');
    else await confirmStart(ctx);
  } });
  pi.registerTool({
    name: 'heystorm', label: 'Hey Storm', loadMode: 'essential',
    description: 'Check Hey Storm or turn it on or off only at the user’s request. Background microphone with confirmation. Local Whisper sends text between the configured voice.wake and voice.close phrases to the current chat model. F8 Dictate is separate.',
    parameters: pi.typebox.Type.Unsafe({ type: 'object', additionalProperties: false,
      properties: { mode: { type: 'string', enum: ['on', 'off'] } } }),
    async execute(_id, input, signal, _update, ctx) {
      const answer = text => ({ content: [{ type: 'text', text }] });
      if (!local(ctx)) return answer('Hey Storm requires the main terminal chat.');
      if (input.mode === 'on') await confirmStart(ctx, signal);
      if (input.mode === 'off') off(null, ctx);
      return answer(`Hey Storm ${status()}`);
    },
  });
  return status;
}
