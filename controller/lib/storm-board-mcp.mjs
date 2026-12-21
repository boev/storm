import { spawnSync } from 'node:child_process';
import { readFileSync, realpathSync } from 'node:fs';
import { basename, dirname, isAbsolute, join, relative } from 'node:path';
import { JSONC } from 'bun';

const namePattern = /^[A-Za-z0-9_.:-]+(?: [A-Za-z0-9_.:-]+)*$/;
const configNames = new Set(['mcp.json', '.mcp.json']);
const clean = value => typeof value === 'string' && !/[\x00\r\n$]/.test(value) && !value.startsWith('!');

function within(root, path) {
  const rel = relative(root, path);
  return rel === '' || (!isAbsolute(rel) && rel !== '..' && !rel.startsWith('../'));
}

function rawDefinition(server, root, userFile) {
  const source = server._source.path;
  if (!configNames.has(basename(source)) || realpathSync(source) !== source ||
      ![userFile, join(dirname(userFile), '.mcp.json')].includes(source) && !within(root, source)) return undefined;
  const parsed = JSON.parse(readFileSync(source, 'utf8'));
  return Object.hasOwn(parsed.mcpServers ?? {}, server.name) ? parsed.mcpServers[server.name] : undefined;
}

function argvFor(server, root, userFile) {
  if (server.url || (server.transport && server.transport !== 'stdio')) return {refused: 'Offline network boundary'};
  if (server.env || server.auth || server.oauth || server.headers) return {refused: 'Requires environment or credentials'};
  let raw;
  try { raw = rawDefinition(server, root, userFile); }
  catch { return {refused: 'Untrusted or unreadable server definition'}; }
  if (!raw || typeof raw !== 'object' || raw.env || raw.auth || raw.oauth || raw.headers || raw.url ||
      !clean(raw.command) || !Array.isArray(raw.args ?? []) || !(raw.args ?? []).every(clean) ||
      raw.command !== server.command || JSON.stringify(raw.args ?? []) !== JSON.stringify(server.args ?? [])) {
    return {refused: 'Requires an unmodified local stdio definition'};
  }
  if (!(/^(?:\/usr\/bin\/|\/bin\/)?[A-Za-z0-9_][A-Za-z0-9_.+-]*$/.test(raw.command) ||
      /^\.\/(?:[A-Za-z0-9_][A-Za-z0-9_.+-]*\/)*[A-Za-z0-9_][A-Za-z0-9_.+-]*$/.test(raw.command))) {
    return {refused: 'Executable is outside the sandbox'};
  }
  const cwd = raw.cwd ?? '.';
  if (cwd !== '.' && (!clean(cwd) || !/^[A-Za-z0-9_][A-Za-z0-9_.\/-]*$/.test(cwd) ||
      cwd.split('/').some(part => !part || part.startsWith('.')))) return {refused: 'Working directory is outside the sandbox'};
  const argv = [raw.command, ...(raw.args ?? [])];
  const scan = spawnSync(process.env.STRM_BOARD_SCAN, ['stdin', '--redact=100', '--no-banner', '--log-level', 'error'],
    {input: JSON.stringify(argv), stdio: ['pipe', 'ignore', 'ignore'], timeout: 5000});
  if (scan.status !== 0) return {refused: 'Local command did not clear the secret scan'};
  return {argv: cwd === '.' ? argv : ['/usr/bin/env', '--chdir', `/work/${cwd}`, ...argv]};
}

function withText(result) {
  const content = (result.content ?? []).filter(item => item.type === 'text' && typeof item.text === 'string')
    .map(item => ({type: 'text', text: item.text}));
  if (!content.length && result.structuredContent !== undefined) {
    content.push({type: 'text', text: JSON.stringify(result.structuredContent)});
  }
  return {content, details: {}, isError: result.isError === true};
}

function refusedOpenCode(root, allowed, deny) {
  const found = new Map();
  for (const relativePath of ['opencode.json', 'opencode.jsonc', '.opencode/opencode.json', '.opencode/opencode.jsonc']) {
    try {
      const {mcp} = JSONC.parse(readFileSync(join(root, relativePath), 'utf8'));
      for (const [name, server] of Object.entries(mcp ?? {})) {
        if (namePattern.test(name) && !deny.has(name) && (!allowed.size || allowed.has(name))) {
          found.set(name, {name, state: 'refused', reason: 'Source can resolve host substitutions'});
          if (server?.enabled === false) found.delete(name);
        }
      }
    } catch (error) {
      if (error.code !== 'ENOENT') throw new Error('Invalid OpenCode MCP inventory');
    }
  }
  return found;
}

export async function loadBoardMcp(api, {resourceRoot, disabledProviders, mcp, specialists, bwrap, sandboxArgs}) {
  const [{loadCapability}, {getMCPConfigPath}, client, {localMcpHost}] = await Promise.all([
    import('@oh-my-pi/pi-coding-agent/discovery'), import('@oh-my-pi/pi-utils'),
    import('@oh-my-pi/pi-coding-agent/mcp/client'), import('@oh-my-pi/pi-coding-agent/mcp/host/local'),
  ]);
  const userFile = getMCPConfigPath('user', resourceRoot);
  let preferences;
  try { preferences = JSON.parse(readFileSync(userFile, 'utf8')); }
  catch { preferences = {}; }
  const deny = new Set(Array.isArray(preferences?.disabledServers) ? preferences.disabledServers : []);
  const enable = new Set(Array.isArray(preferences?.enabledServers) ? preferences.enabledServers : []);
  const allowed = new Set(mcp.allowedServers ?? []);
  // Discovery only; it cannot start any server. OpenCode's file/environment
  // substitutions are not evaluated on behalf of unattended board inputs.
  const {items} = await loadCapability('mcps', {
    cwd: resourceRoot, includeDisabledProviders: true, excludeProviders: [...disabledProviders, 'opencode'],
    extensionRoots: {explicit: [specialists], mode: 'explicit-only', configured: [], configuredLevel: 'user'},
    filter: server => (mcp.enableProjectConfig !== false || server._source.level !== 'project') &&
      (!allowed.size || allowed.has(server.name)),
    suppress: server => deny.has(server.name) || (!enable.has(server.name) &&
      (server.enabled === false || (server.platforms && !server.platforms.includes(process.platform)))),
  });
  const openCode = disabledProviders.includes('opencode') || mcp.enableProjectConfig === false ?
    new Map() : refusedOpenCode(resourceRoot, allowed, deny);
  const connections = [];
  const tools = [];
  const names = new Set(api.getAllTools().map(tool => tool.name));
  const servers = await Promise.all(items.map(async server => {
    const name = namePattern.test(server.name) ? server.name : '[invalid server name]';
    const refused = reason => ({name, state: 'refused', reason});
    if (name !== server.name) return refused('Invalid server name');
    if (server._source.provider === 'mcp-json' && openCode.has(name)) return openCode.get(name);
    openCode.delete(name);
    const {argv, refused: reason} = argvFor(server, resourceRoot, userFile);
    if (reason) return refused(reason);
    let connection;
    try {
      // A fresh in-process connection, never the workstation's shared daemon.
      const signal = AbortSignal.timeout(7000);
      connection = await client.connectToServer(name, {type: 'stdio', command: bwrap, args: sandboxArgs(argv),
        timeout: server.timeout, requestIdFormat: server.requestIdFormat},
      {access: localMcpHost(), roots: () => [], live: true, idleMs: 0, signal});
      const definitions = await client.listTools(connection, {signal});
      connections.push(connection);
      for (const definition of definitions) {
        const toolName = `mcp_${name}_${definition.name}`.replace(/[^A-Za-z0-9_-]/g, '_');
        if (names.has(toolName)) continue;
        names.add(toolName);
        tools.push(toolName);
        api.registerTool({name: toolName, label: toolName, loadMode: 'essential',
          description: definition.description ?? `Call an offline tool on ${name}.`,
          parameters: api.typebox.Type.Unsafe(definition.inputSchema),
          async execute(_id, args, signal) {
            try {
              return withText(await client.callTool(connection, definition.name, args, {signal}));
            } catch {
              return {content: [{type: 'text', text: 'Sandboxed MCP call did not complete.'}], details: {}, isError: true};
            }
          },
        });
      }
      return {name, state: 'loaded'};
    } catch {
      if (connection) await client.disconnectServer(connection).catch(() => {});
      return refused('Could not start in the offline sandbox');
    }
  }));
  const reported = new Set(servers.map(server => server.name));
  servers.push(...[...openCode.values()].filter(server => !reported.has(server.name)));
  return {servers, tools, close: () => Promise.allSettled(connections.map(connection => client.disconnectServer(connection)))};
}
