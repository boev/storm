import { spawn, spawnSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { existsSync, linkSync, readFileSync, realpathSync, renameSync, statSync, unlinkSync, writeFileSync } from 'node:fs';
import { dirname, join, relative } from 'node:path';
import { createInterface } from 'node:readline';
import { loadBoardMcp } from './storm-board-mcp.mjs';

const text = (value, failed = false) => ({
  content: [{type: 'text', text: value}], details: {}, isError: failed,
});
const publishedName = /^[A-Za-z0-9][A-Za-z0-9_.\/-]*$/;

function stopOnAbort(child, signal) {
  const stop = () => child.kill('SIGKILL');
  if (signal?.aborted) stop();
  else signal?.addEventListener('abort', stop, {once: true});
  child.once('close', () => signal?.removeEventListener('abort', stop));
}

function writableRoots(root, paths) {
  const result = [...new Set(paths)];
  for (const path of result) {
    if (!/^[a-zA-Z0-9_][a-zA-Z0-9_./ -]*$/.test(path) || path.split('/').some(part => !part || part.startsWith('.'))) {
      throw new Error('Unsafe coding directory');
    }
    const target = join(root, path);
    if (relative(root, realpathSync(target)) !== path || !statSync(target).isDirectory()) {
      throw new Error('Coding directories must exist in the projected checkout');
    }
  }
  return result.filter(path => !result.some(other => other !== path && path.startsWith(other + '/')));
}

function writeRecord(path, value, replace = false) {
  const temporary = `${path}.${randomUUID()}`;
  writeFileSync(temporary, JSON.stringify(value), {flag: 'wx', mode: 0o600});
  try {
    if (replace) renameSync(temporary, path);
    else linkSync(temporary, path);
  } finally {
    if (existsSync(temporary)) unlinkSync(temporary);
  }
}

async function delegate(settings, agent, {model, identity}, assignment, roots, cardPath, budget, signal) {
  const prompt = join(dirname(cardPath), `delegate-${randomUUID()}.json`);
  const ready = `${prompt}.ready`;
  const policy = roots.length ? 'You may edit only the assigned writable roots.' : 'Read only; do not edit.';
  const boundary = '\n\nYou are a delegated board specialist. The offline board tools enforce your scope. ' +
    policy + ' Return results and evidence to the parent. Do not publish or request input from the operator.';
  const instructions = agent.systemPrompt + boundary;
  const scan = spawnSync(process.env.STRM_BOARD_SCAN, ['stdin', '--redact=100', '--no-banner', '--log-level', 'error'],
    {input: instructions, stdio: ['pipe', 'ignore', 'ignore'], timeout: 60000});
  if (scan.status !== 0) return {role: agent.name, error: 'Agent instructions did not clear the secret scan'};
  const remainingTime = Math.floor((settings.deadline - Date.now()) / 1000);
  if (remainingTime < 1) return {role: agent.name, error: 'Shared board deadline reached'};
  writeRecord(prompt, {card: JSON.parse(readFileSync(cardPath, 'utf8')), assignment, writable: roots});
  const env = {...process.env, STRM_BOARD_CHILD: agent.name, STRM_BOARD_DELEGATES: '',
    STRM_BOARD_EXPECTED_MODEL: identity, STRM_BOARD_CHILD_READY: ready,
    STRM_BOARD_WRITE_ROOTS: JSON.stringify(roots)};
  const [command, ...args] = settings.argv;
  return new Promise(resolve => {
    const child = spawn(command, [...args, '--model', model, '--agent-name', agent.name,
      '--max-time', `${remainingTime}s`, ...(budget === null ? [] : ['--max-cost', String(budget)]),
      '--mode', 'json', '--system-prompt', instructions, '-p', '@' + prompt], {env, stdio: ['ignore', 'pipe', 'ignore']});
    stopOnAbort(child, signal);
    let answer;
    createInterface({input: child.stdout, crlfDelay: Infinity}).on('line', line => {
      try {
        const event = JSON.parse(line);
        const message = event.type === 'message_end' && event.message;
        if (message?.role === 'assistant') {
          answer = message.stopReason === 'stop' ? message.content.filter(part => part.type === 'text')
            .map(part => part.text).join('\n').trim().slice(0, 12000) : undefined;
        }
      } catch { /* Non-protocol diagnostic output is not an answer. */ }
    });
    child.on('error', () => {}); // Node emits close after exit or spawn failure.
    child.once('close', code => {
      try { unlinkSync(prompt); } catch { /* Cleanup failure must not mask the child result. */ }
      let observed = false;
      try {
        observed = existsSync(ready);
        if (observed) unlinkSync(ready);
      } catch { /* Cleanup failure must not mask the child result. */ }
      resolve(observed && code === 0 && !signal?.aborted && answer ? {role: agent.name, answer} :
        {role: agent.name, error: 'No completed answer'});
    });
  });
}

// Model requests stay in the trusted OMP host. Every tool that executes card
// commands is either the offline workspace tool or an offline MCP wrapper.
export default function boardTool(api) {
  const root = realpathSync(process.env.STRM_BOARD_CHECKOUT);
  const bwrap = realpathSync(process.env.STRM_BOARD_BWRAP);
  const cargoHome = process.env.STRM_BOARD_CARGO_HOME;
  const childRole = process.env.STRM_BOARD_CHILD;
  const writes = childRole ? JSON.parse(process.env.STRM_BOARD_WRITE_ROOTS || '[]') : [];
  const cardPath = process.env.STRM_BOARD_TASK;
  const directory = dirname(cardPath);
  const options = JSON.parse(process.env.STRM_BOARD_OPTIONS);
  const settings = !childRole && process.env.STRM_BOARD_DELEGATES ? JSON.parse(process.env.STRM_BOARD_DELEGATES) : null;
  const evidenceOnly = process.env.STRM_BOARD_EVIDENCE_ONLY === '1';
  const tools = new Set(['board_shell']);
  const roster = new Map();
  const delegation = {calls: 0, successfulCalls: 0, completed: 0, roles: []};
  let delegating = false;
  let shells = 0;
  let finished = false;
  let budgetLeft = settings?.budget ?? null;
  const checkpointPath = (!childRole || writes.length) && process.env.STRM_BOARD_CHECKPOINT;
  const writePending = checkpointPath && `${process.env.STRM_BOARD_CHECKPOINT}.writing`;
  const writeFailed = () => writePending && existsSync(writePending);
  async function checkpoint() {
    if (!checkpointPath) return;
    const id = randomUUID();
    writeRecord(checkpointPath, id, true);
    const deadline = Date.now() + 120000;
    while (Date.now() < deadline) {
      try {
        if (JSON.parse(readFileSync(`${checkpointPath}.ack`, 'utf8')) === id) return;
      } catch (error) {
        if (error.code !== 'ENOENT') throw error;
      }
      await new Promise(resolve => setTimeout(resolve, 50));
    }
    throw new Error('Could not retain the checkout before the deadline.');
  }
  const sandboxArgs = (argv, readOnly = false) => [
    '--unshare-all', '--die-with-parent', '--new-session', '--clearenv', '--cap-drop', 'ALL',
    // The host may checkpoint only after the writable PID namespace has exited.
    ...(!readOnly && checkpointPath ? ['--as-pid-1'] : []),
    '--ro-bind', '/usr', '/usr', '--symlink', 'usr/bin', '/bin', '--symlink', 'usr/lib', '/lib',
    '--symlink', 'usr/lib64', '/lib64', '--proc', '/proc', '--dev', '/dev', '--tmpfs', '/tmp',
    '--setenv', 'PATH', '/usr/bin:/bin', '--setenv', 'HOME', '/tmp', '--setenv', 'LANG', 'C.UTF-8',
    '--setenv', 'PYTHONPYCACHEPREFIX', '/tmp/pycache', '--setenv', 'PYTEST_ADDOPTS', '-p no:cacheprovider',
    '--setenv', 'CARGO_HOME', '/tmp/cargo', '--setenv', 'CARGO_NET_OFFLINE', 'true',
    '--setenv', 'CARGO_REGISTRIES_CRATES_IO_PROTOCOL', 'sparse', '--setenv', 'CARGO_TARGET_DIR', '/tmp/cargo-target',
    '--setenv', 'STRM_BOARD_SANDBOX', '1',
    ...(cargoHome ? ['--ro-bind', cargoHome, '/tmp/cargo'] : []),
    '--ro-bind', options.skillRoot, '/skills', childRole || readOnly || evidenceOnly ? '--ro-bind' : '--bind', root, '/work',
    ...(readOnly || evidenceOnly ? [] : writes.flatMap(path => ['--bind', join(root, path), `/work/${path}`])),
    '--tmpfs', '/work/.git', '--chdir', '/work', '--', ...argv,
  ];
  if (settings) {
    tools.add('board_delegate');
    const { Type } = api.typebox;
    api.registerTool({
      name: 'board_delegate', label: 'Delegate board assignments', loadMode: 'essential',
      description: 'Delegate separately scoped assignments to named Storm agents. Choose an approved model from the role’s roster, ' +
        'or omit it to use the role’s first available model. A child without writable paths is read-only. You own integration and checks.',
      parameters: Type.Object({assignments: Type.Array(Type.Object({
        role: Type.String({minLength: 1}), task: Type.String({minLength: 1}),
        model: Type.Optional(Type.String({minLength: 1})),
        writable: Type.Optional(Type.Array(Type.String())),
      }), {minItems: 1})}),
      async execute(_id, {assignments}, signal) {
        if (writeFailed()) return text('Checkout retention failed; no further writes.', true);
        if (finished) return text('The board session is finished.', true);
        if (shells || delegating) return text('Wait for the active checkout operation to finish.', true);
        let pending;
        try {
          pending = assignments.map(({role, task, model, writable = []}) => {
            const agent = roster.get(role);
            const choice = model === undefined ? agent?.models[0] : agent?.models.find(option => option.model === model);
            if (!choice) throw new Error('Choose an enabled agent with an approved model from the board roster.');
            if (writable.length && (evidenceOnly || !agent.writable)) throw new Error('This assignment is read-only.');
            return {agent: agent.definition, choice, task, roots: writableRoots(root, writable)};
          });
          if (pending.filter(item => item.roots.length).length > 1) {
            throw new Error('Only one coding owner may write in a wave; make the other roles read-only.');
          }
        } catch (error) {
          return text(error.message, true);
        }
        const concurrency = options.task.maxConcurrency;
        if (Number.isInteger(concurrency) && concurrency > 0 && pending.length > concurrency) {
          return text('Split work into waves within the configured task concurrency.', true);
        }
        // Reserve before launching: no credit back for a failed or unclear model call.
        const share = budgetLeft === null ? null : Math.floor(budgetLeft * 500000 / pending.length) / 1000000;
        if (share === 0) return text('No approved delegation budget remains for this wave.', true);
        delegating = true;
        try {
          delegation.calls++;
          if (share !== null) budgetLeft -= share * pending.length;
          const replies = await Promise.allSettled(pending.map(({agent, choice, task, roots}) =>
            delegate(settings, agent, choice, task, roots, cardPath, share, signal)));
          const answers = replies.map((reply, index) => reply.status === 'fulfilled' ? reply.value :
            {role: pending[index].agent.name, error: 'Could not start'});
          if (writeFailed()) return text('Writable delegate did not finish safely.', true);
          for (const [index, answer] of answers.entries()) {
            const others = roster.get(answer.role).models.filter(({model}) => model !== pending[index].choice.model);
            if (answer.error && others.length) answer.otherModels = others.map(({model}) => model);
          }
          for (const answer of answers) if (!answer.error) {
            delegation.completed++;
            if (!delegation.roles.includes(answer.role)) delegation.roles.push(answer.role);
          }
          const failed = answers.every(answer => answer.error);
          if (!failed) delegation.successfulCalls++;
          writeRecord(join(directory, 'delegation.json'), delegation, true);
          return text(JSON.stringify(answers), failed);
        } finally {
          delegating = false;
        }
      },
    });
  }
  if (!childRole) {
    const finishStates = evidenceOnly ? ['evidence', 'question', 'blocked'] : ['success', 'partial', 'question', 'blocked'];
    const recipients = ['reviewer', 'owner'];
    tools.add('board_finish');
    api.registerTool({
      name: 'board_finish', label: 'Finish board card', loadMode: 'essential',
      description: 'Submit the final outcome, acceptance evidence, and material decisions.',
      parameters: api.typebox.Type.Unsafe({type: 'object', additionalProperties: false,
        required: ['state', 'summary', 'checks'], properties: {
          state: {type: 'string', enum: finishStates},
          summary: {type: 'string', maxLength: 4000},
          checks: {type: 'array', maxItems: 40, items: {type: 'string', maxLength: 2000}},
          verify: {type: 'array', minItems: 1, maxItems: 32, items: {type: 'string', maxLength: 4096}},
          decisions: {type: 'array', items: {type: 'string', minLength: 1, maxLength: 1000}},
          remaining: {type: 'string', maxLength: 4000}, recipient: {type: 'string', enum: recipients},
          question: {type: 'string', maxLength: 4000},
        }}),
      async execute(_id, report) {
        if (finished) return text('The board session is finished.', true);
        if (writeFailed()) return text('Checkout retention failed; no finish accepted.', true);
        if (delegating || shells) return text('Wait for the active checkout operation to finish.', true);
        if (!finishStates.includes(report.state)) return text('Choose an outcome allowed for this card.', true);
        if (report.recipient !== undefined && !recipients.includes(report.recipient)) {
          return text('Choose reviewer or owner as the question recipient.', true);
        }
        if ((report.state === 'partial' && !report.remaining?.trim()) ||
            (report.state === 'question' && (!report.question?.trim() || !report.recipient))) {
          return text('Partial reports need remaining work; questions need a recipient and question.', true);
        }
        const safe = Object.fromEntries(Object.entries(report).filter(([key]) =>
          ['state', 'summary', 'checks', 'verify', 'remaining', 'question', 'recipient', 'decisions'].includes(key)));
        try {
          writeRecord(process.env.STRM_BOARD_FINISH, safe);
          finished = true;
          return text('Board finish report recorded.');
        } catch {
          return text('Could not record the board finish report.', true);
        }
      },
    });
  }
  api.registerTool({
    name: 'board_shell', label: 'Offline checkout', loadMode: 'essential',
    description: 'Work in the offline, disposable checkout. Load skills via /skills/<name>/SKILL.md. ' +
      'No host files, network, or Git credentials. Commands stop after 600 seconds; set `seconds` for longer ones.',
    parameters: api.typebox.Type.Object({
      command: api.typebox.Type.String({ maxLength: 16000 }),
      seconds: api.typebox.Type.Optional(api.typebox.Type.Integer({ minimum: 1, maximum: 3600 })),
    }),
    async execute(_id, {command, seconds = 600}, signal) {
      if (finished) return text('The board session is finished.', true);
      if (writeFailed()) return text('Checkout retention failed; no further writes.', true);
      if (delegating || shells) return text('Finish the active checkout operation first.', true);
      // Stopping inside the sandbox lets it exit cleanly, so the work so far is kept.
      // `timeout` cannot be process 1 itself; when this bash exits, everything left behind ends too.
      const args = sandboxArgs(['/usr/bin/bash', '-c', '/usr/bin/timeout -k 5 "$1" /usr/bin/bash -c "$2"; exit $?',
        'board', String(seconds), command]);
      const started = Date.now();
      if (writePending) writeFileSync(writePending, '', {flag: 'wx', mode: 0o600});
      return new Promise(resolve => {
        const child = spawn(bwrap, args, {stdio: ['ignore', 'pipe', 'pipe'], env: {}});
        stopOnAbort(child, signal);
        shells++;
        const parts = [];
        let remaining = 24000;
        let startError = false;
        const timer = setTimeout(() => child.kill('SIGKILL'), (seconds + 30) * 1000);
        function collect(chunk) {
          if (!remaining) return;
          const part = chunk.subarray(0, remaining);
          remaining -= part.length;
          parts.push(part);
        }
        child.stdout.on('data', collect);
        child.stderr.on('data', collect);
        child.on('error', () => { startError = true; });
        child.once('close', async (code, killed) => {
          clearTimeout(timer);
          const output = startError ? 'Offline tool failed to start.' :
            `${(code === 124 || code === 137) && Date.now() - started >= seconds * 1000 ? `Stopped after ${seconds} seconds` : `Exit ${code ?? killed}`}\n${Buffer.concat(parts).toString('utf8')}${remaining ? '' : '\n[output truncated]'}`;
          try {
            // A killed wrapper does not attest that its PID namespace stopped.
            if (startError || killed || signal?.aborted) {
              resolve(text(output, true));
              return;
            }
            await checkpoint();
            if (writePending) unlinkSync(writePending);
            resolve(text(output, code !== 0 || signal?.aborted));
          } catch {
            // Leave the shared write marker set so neither role can resume.
            resolve(text('Could not retain the checkout; stop work and report blocked.', true));
          } finally {
            shells--;
          }
        });
      });
    },
  });
  let mcp;
  let activated = false;
  if (!childRole) api.on('input', () => finished ? {handled: true} : undefined);
  api.on('tool_call', event => activated && tools.has(event.toolName) ? undefined :
    {block: true, reason: 'Only this board role’s validated sandbox tools are authorized.'});
  api.on('session_start', async (_event, ctx) => {
    if (!globalThis.__chainingStormUI) throw new Error('The shared Storm orchestrator did not load');
    const activeModelPattern = ctx.model && `${ctx.model.provider}/${ctx.model.id}`;
    if (!childRole && process.env.STRM_BOARD_PARENT_MODEL) {
      const expected = ctx.models.resolve(process.env.STRM_BOARD_PARENT_MODEL);
      if (!expected || activeModelPattern !== `${expected.provider}/${expected.id}`) throw new Error('Unapproved board model');
    }
    if (settings) {
      const [{discoverAgents}, {resolveAgentModelSelection}] = await Promise.all([
        import('@oh-my-pi/pi-coding-agent/task/discovery'),
        import('@oh-my-pi/pi-coding-agent/config/model-resolver'),
      ]);
      const providers = new Set(options.disabledProviders);
      const sources = (providers.has('omp-plugins') ? 0 : 1) | (providers.has('claude-plugins') ? 0 : 2);
      const {agents} = await discoverAgents(options.resourceRoot, undefined,
        {explicit: [options.specialists], mode: 'explicit-only', configured: [], configuredLevel: 'user'}, sources);
      const disabled = new Set(options.task.disabledAgents ?? []);
      for (const agent of agents) {
        if (disabled.has(agent.name) || !publishedName.test(agent.name)) continue;
        const {patterns} = resolveAgentModelSelection({
          settings: {getModelRole: name => Object.hasOwn(options.roles, name) ? options.roles[name] : undefined},
          activeModelPattern, agentModel: agent.model,
          settingsOverride: options.task.agentModelOverrides?.[agent.name],
        });
        const models = [];
        for (const model of patterns) {
          const found = ctx.models.resolve(model);
          if (found && (budgetLeft !== null || found.provider === 'openai-codex')) {
            models.push({model, identity: `${found.provider}/${found.id}`});
          }
        }
        if (models.length) roster.set(agent.name, {definition: agent, models,
          writable: agent.tools == null || ['write', 'edit'].some(tool => agent.tools.includes(tool))});
      }
      if (!roster.size) tools.delete('board_delegate');
    }
    mcp = await loadBoardMcp(api, {...options, bwrap, sandboxArgs: argv => sandboxArgs(argv, true)});
    for (const tool of mcp.tools) tools.add(tool);
    await api.setActiveTools([...tools]);
    const active = api.getActiveTools();
    if ([...tools].some(name => !active.includes(name)) || active.some(name => !tools.has(name))) {
      const missing = [...tools].filter(name => !active.includes(name));
      throw new Error(`Board sandbox tool activation failed: ${missing.length ? `missing ${missing.join(', ')}` :
        `${active.filter(name => !tools.has(name)).length} unauthorized tools`}`);
    }
    const skills = ctx.skills.map(skill => skill.name).sort();
    if (JSON.stringify(skills) !== JSON.stringify(options.expectedSkills) ||
        ctx.skills.some(skill => relative(options.skillRoot, skill.filePath) !== `${skill.name}/SKILL.md`)) {
      throw new Error('The board skill snapshot does not match the resolved skill inventory');
    }
    if (childRole) {
      if (activeModelPattern !== process.env.STRM_BOARD_EXPECTED_MODEL) throw new Error('Unapproved child model');
      writeFileSync(process.env.STRM_BOARD_CHILD_READY, '', {flag: 'wx', mode: 0o600});
    }
    if (!childRole) {
      const selectableAgents = [...roster.keys()].sort();
      writeRecord(process.env.STRM_BOARD_TOOL_READY, {
        agents: selectableAgents, selectableAgents, context: options.context, tools: active.sort(),
        skills, boardOnlySkills: options.boardOnlySkills, mcp: mcp.servers, delegation,
      });
    }
    activated = true;
  });
  api.on('before_agent_start', (event) => ({systemPrompt: [...event.systemPrompt,
    `Board sandbox: work only through the enabled sandbox tools. ${roster.size ?
      `Decide whether to work inline or delegate via board_delegate. Approved models by role: ${[...roster]
        .map(([name, agent]) => `${name}: ${agent.models.map(choice => choice.model).join(' or ')}`).join('; ')}.` : ''}`,
  ]}));
  api.on('session_shutdown', () => mcp?.close?.());
}
