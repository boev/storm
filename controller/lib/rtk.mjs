/**
 * OMP 19.1.0 Bash middleware using the installed RTK's rewrite policy.
 * Revisions reach OMP's normal approval gate; this never grants permission.
 * No shell is used to ask RTK for a rewrite and no command is logged here.
 * Sources: OMP's extension API and RTK's literal-command rewrite protocol.
 */
import { spawn } from 'node:child_process';
import { isAbsolute, resolve } from 'node:path';
import { homedir } from 'node:os';

const SHELL_WORDS = new Set(('alias bg bind break builtin caller case cd command compgen complete ' +
  'compopt continue coproc declare dirs disown do done echo elif else enable esac eval exec exit ' +
  'export false fc fg fi for function getopts hash help history if in jobs kill let local logout ' +
  'mapfile popd printf pushd pwd read readarray readonly return select set shift shopt source ' +
  'test then time times trap true type typeset ulimit umask unalias unset until wait while . : [ !').split(' '));

// Return the literal command word, including any quotes. OMP's Bash lexer
// separates words on space/tab only; quoted paths are never bare tool names.
function literalCommandWord(command) {
  if (!command || /[\n\r\0]/.test(command)) return '';
  const first = /^[ \t]*([A-Za-z0-9_./-]+|"((?:[^"\\$`]|\\.)*)")(?=[ \t]|$)/.exec(command);
  if (!first) return '';
  const program = first[2] === undefined ? first[1] : first[2].replace(/\\(["\\$`])/g, '$1');
  if (!program || SHELL_WORDS.has(program)) return '';
  let quote = null;
  for (let i = 0; i < command.length; i++) {
    const c = command[i];
    if (quote === "'") { if (c === "'") quote = null; continue; }
    if (c === '\\') { if (++i >= command.length) return ''; continue; }
    if (quote === '"') {
      if (c === '"') quote = null;
      else if (c === '$' || c === '`') return '';
      continue;
    }
    if (c === "'" || c === '"') { quote = c; continue; }
    if (';&|<>(){}$`*?[]#~'.includes(c)) return '';
  }
  return quote === null ? first[1] : '';
}

const BLOCK_REASON = 'Use one literal external command per Bash call. Prefix it with RTK; ' +
  'use the tool cwd option instead of cd. For intentional shell syntax, explicitly use ' +
  'rtk proxy bash -c with a quoted script, accepting its subshell scope.';

function blockReason(command) {
  let quote, hasAnd = false;
  for (let i = 0; i < command.length; i++) {
    const c = command[i];
    if (quote === "'") { if (c === quote) quote = undefined; continue; }
    if (c === '\\') { i++; continue; }
    if (quote) { if (c === quote) quote = undefined; continue; }
    if (c === "'" || c === '"') { quote = c; continue; }
    if (c === '&' && command[i + 1] === '&') hasAnd = true;
  }
  if (hasAnd && /^[ \t]*cd[ \t]/.test(command)) return `${BLOCK_REASON} Use cwd: <dir> and command: <command>.`;
  if (hasAnd) return `${BLOCK_REASON} Run two calls, proceeding only if the first succeeds.`;
  return `${BLOCK_REASON} Use: rtk proxy bash -c '<script>'.`;
}

export function rewriteCommand(command, cwd) {
  const executable = process.env.STORM_RTK;
  if (!executable || !isAbsolute(executable)) return Promise.resolve({ failed: true });
  return new Promise((resolve) => {
    const child = spawn(executable, ['rewrite', command], {
      cwd,
      shell: false,
      stdio: ['ignore', 'pipe', 'ignore'],
    });
    let output = '';
    let exceeded = false;
    const timer = setTimeout(() => {
      exceeded = true;
      child.kill();
    }, 2000);
    child.stdout.on('data', chunk => {
      output += chunk.toString();
      if (output.length > 1024 * 1024) {
        exceeded = true;
        child.kill();
      }
    });
    child.on('error', () => {
      clearTimeout(timer);
      resolve({ failed: true });
    });
    child.on('close', code => {
      clearTimeout(timer);
      if (exceeded) return resolve({ failed: true });
      if (code === 2) return resolve({ denied: true });
      if (code === 1 && output === '') return resolve({ command });
      if ((code === 0 || code === 3) && output) {
        return resolve({ command: output.replace(/\r?\n$/, '') });
      }
      resolve({ failed: true });
    });
  });
}

export function registerRTK(api, rewrite = rewriteCommand) {
  let toolCommandNames;
  api.on('session_start', async () => {
    ({ toolCommandNames } = await import('@oh-my-pi/pi-coding-agent/exec/tool-command-host'));
  });
  api.on('tool_call', async (event, context) => {
    if (event.toolName !== 'bash' || typeof event.input?.command !== 'string') return;
    // OMP supplies the definition name, not the task's user-chosen title or ID.
    const { agent } = context;
    if (agent?.kind === 'sub' && (agent.name === 'reviewer' || agent.name === 'reviewer-b')) return;
    const original = event.input.command;
    const word = literalCommandWord(original);
    if (!word) return { block: true, reason: blockReason(original) };
    const requestedCwd = event.input.cwd;
    if (typeof requestedCwd === 'string' && /:\/\/|^local:/.test(requestedCwd)) {
      return { block: true, reason: 'Use an ordinary filesystem cwd for RTK Bash routing.' };
    }
    // getAllTools includes inactive and direct-only tools. Ask the same live
    // ToolSession that the pinned native BashTool uses to install its commands.
    if (toolCommandNames) {
      const session = api.pi.AgentRegistry.global().get(context.agent.id)?.session;
      if (session?.sessionManager === context.sessionManager) {
        const shell = session.getToolByName?.('bash')?.session;
        if (shell && toolCommandNames(shell).includes(word)) return;
      }
    }
    const cwd = typeof requestedCwd === 'string'
      ? resolve(context.cwd, requestedCwd === '~' ? homedir()
        : requestedCwd.startsWith('~/') ? resolve(homedir(), requestedCwd.slice(2)) : requestedCwd)
      : context.cwd;
    const locked = process.env.STORM_RTK;
    if (!locked || !isAbsolute(locked)) {
      return { block: true, reason: 'Locked RTK path is unavailable; run strm doctor.' };
    }
    const result = await rewrite(original, cwd);
    if (result.denied) return { block: true, reason: 'RTK policy denied this command.' };
    if (result.failed) return { block: true, reason: 'RTK rewrite failed; command was not executed.' };
    const suggestion = result.command;
    const suggestedWord = literalCommandWord(suggestion);
    if (!suggestedWord) {
      return { block: true, reason: 'RTK returned an unsupported command shape; nothing was executed.' };
    }
    const executable = /^[A-Za-z0-9_./-]+$/.test(locked) ? locked : `"${locked.replace(/["\\$`]/g, '\\$&')}"`;
    const rewritten = suggestedWord === 'rtk' ? suggestion.replace(/^[ \t]*rtk/, () => executable)
      : suggestedWord === locked || suggestedWord === executable ? suggestion
      : `${executable} proxy ${suggestion}`;
    if (rewritten === original) return;
    return { input: { ...event.input, command: rewritten } };
  });
}

export default registerRTK;
