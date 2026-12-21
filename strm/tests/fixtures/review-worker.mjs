// The synthetic OMP host supplies discovery and a model catalog. Tool execution,
// child launch, model/role arguments, and the delegation receipt are production code.
import assert from 'node:assert/strict';
import { register } from 'node:module';
import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';

// Standalone extension test's child. The full flow uses the RPC worker's child mode instead.
if (process.argv[2] === '--model') {
  assert.equal(process.argv[3], 'openai-codex/fixture');
  assert.equal(process.env.STRM_BOARD_EXPECTED_MODEL, 'openai-codex/fixture');
  writeFileSync(process.env.STRM_BOARD_CHILD_READY, '');
  console.log(JSON.stringify({type: 'message_end', message: {role: 'assistant', stopReason: 'stop',
    content: [{type: 'text', text: 'Review: AGREE'}]}}));
  process.exit(0);
}

const modules = {
  bun: 'export const JSONC = JSON;',
  'pi-coding-agent/task/discovery': `export async function discoverAgents(root, _, scope) {
    const {readdir, readFile} = await import('node:fs/promises');
    const directory = scope.explicit[0] + '/agents';
    const agents = await Promise.all((await readdir(directory)).filter(name => name.endsWith('.md'))
      .map(async name => ({name: name.slice(0, -3), systemPrompt: await readFile(directory + '/' + name, 'utf8')})));
    return {agents};
  }`,
  'pi-coding-agent/config/model-resolver': `export function resolveAgentModelSelection({settingsOverride}) {
    return {patterns: settingsOverride?.split(',') ?? []};
  }`,
  'pi-coding-agent/discovery': 'export async function loadCapability() { return {items: []}; }',
  'pi-utils': 'export function getMCPConfigPath(_, root) { return root + "/missing-mcp.json"; }',
  'pi-coding-agent/mcp/client': '',
  'pi-coding-agent/mcp/host/local': 'export const localMcpHost = () => {};',
};
const loader = `export async function resolve(name, context, next) {
  const modules = ${JSON.stringify(modules)};
  const key = name === 'bun' ? name : name.replace(/^@oh-my-pi\\//, '');
  if ((name === 'bun' || name.startsWith('@oh-my-pi/')) && Object.hasOwn(modules, key)) {
    return {url: 'data:text/javascript,' + encodeURIComponent(modules[key]), shortCircuit: true};
  }
  return next(name, context);
}`;
register('data:text/javascript,' + encodeURIComponent(loader));

const [extension, phase] = process.argv.slice(2);
if (phase === 'review') process.env.STRM_BOARD_TOOL_READY += '.review';
const {default: activate} = await import(pathToFileURL(extension).href);
const options = JSON.parse(process.env.STRM_BOARD_OPTIONS);
const tools = new Map();
const events = new Map();
let active;
const Type = new Proxy({}, {get: () => value => value});
globalThis.__chainingStormUI = {};
activate({
  typebox: {Type}, registerTool: tool => tools.set(tool.name, tool),
  on: (name, handler) => events.set(name, handler),
  getAllTools: () => [...tools.values()], setActiveTools: names => { active = names; },
  getActiveTools: () => active,
});
const model = {provider: 'openai-codex', id: 'card-pinned'};
const reviewerModel = {provider: 'openai-codex', id: 'fixture'};
await events.get('session_start')({}, {
  model, models: {resolve: selector => ({
    'openai-codex/card-pinned:high': model,
    'openai-codex/card-pinned': model,
    'openai-codex/fixture': reviewerModel,
  })[selector]},
  skills: options.expectedSkills.map(name => ({name, filePath: join(options.skillRoot, name, 'SKILL.md')})),
});
if (phase === 'review') {
  const delegate = tools.get('board_delegate');
  const assignment = (role, model) => ({assignments: [{role, model, task: 'Review the updated fixture note'}]});
  assert.equal((await delegate.execute('signed-out', assignment('reviewer'))).isError, true);
  assert.equal((await delegate.execute('unapproved', assignment('reviewer-b', 'openai-codex/fixture:xhigh'))).isError, true);
  const result = await delegate.execute('signed-in', assignment('reviewer-b', 'openai-codex/fixture'));
  assert.equal(result.isError, false);
  const [{role, answer}] = JSON.parse(result.content[0].text);
  assert.equal(role, 'reviewer-b');
  assert.equal(answer, 'Review: AGREE');
  process.stdout.write(JSON.stringify([answer, `${role} reviewed with openai-codex/fixture`]));
} else if (phase === 'ready') {
  const ready = JSON.parse(readFileSync(process.env.STRM_BOARD_TOOL_READY, 'utf8'));
  assert.deepEqual(ready.selectableAgents, ['coder', 'reviewer-b']);
} else if (['finish', 'inline', 'empty-roster'].includes(phase)) {
  assert.equal(active.includes('board_delegate'), phase === 'finish');
  if (phase === 'inline') assert.equal(tools.has('board_delegate'), false);
  const result = await tools.get('board_finish').execute('finish', {
    state: 'success', summary: 'Worked inline', checks: [], decisions: ['Review: AGREE'],
  });
  assert.equal(result.isError, false, result.content[0].text);
  assert.equal(JSON.parse(readFileSync(process.env.STRM_BOARD_FINISH, 'utf8')).state, 'success');
} else {
  throw new Error('Unrecognized fixture phase');
}
