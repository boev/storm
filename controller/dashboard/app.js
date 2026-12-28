'use strict';
const base = document.querySelector('meta[name="dashboard-base"]').content;
const csrf = document.querySelector('meta[name="csrf-token"]').content;
const content = document.querySelector('#content');
const error = document.querySelector('#error');
const nav = document.querySelector('#primary-nav');
const search = document.querySelector('#page-search');
const clearSearch = document.querySelector('#clear-search');
const navEmpty = document.querySelector('#nav-empty');
const nativeDashboard = document.body.hasAttribute('data-native-dashboard');
if (nativeDashboard) {
  try {
    localStorage.setItem('storm-dashboard-path', `${base}/`);
    history.replaceState(null, '', `/${location.hash}`);
  } catch {
    // Without browser storage, retain the scoped path so reload still works.
  }
}
const menuToggle = document.querySelector('#menu-toggle');
const menuBackdrop = document.querySelector('#menu-backdrop');
const themeToggle = document.querySelector('#theme-toggle');
const backgroundKey = 'storm-dashboard-background';

function setBackground(background) {
  document.body.dataset.background = background;
  themeToggle.title = background === 'dark' ? 'Switch to light mode' : 'Switch to dark mode';
  themeToggle.setAttribute('aria-label', themeToggle.title);
}
let savedBackground;
try { savedBackground = localStorage.getItem(backgroundKey); } catch {}
setBackground(savedBackground === 'light' ? 'light' : 'dark');
themeToggle.addEventListener('click', () => {
  setBackground(document.body.dataset.background === 'dark' ? 'light' : 'dark');
  try { localStorage.setItem(backgroundKey, document.body.dataset.background); }
  catch { error.textContent = 'Browser storage unavailable. Appearance not saved.'; }
});

function closeMenu(returnFocus = false) {
  document.body.removeAttribute('data-menu-open');
  document.querySelector('#shell').inert = false;
  menuToggle.setAttribute('aria-expanded', 'false');
  menuToggle.setAttribute('aria-label', 'Open dashboard menu');
  if (returnFocus) menuToggle.focus();
}
menuToggle.addEventListener('click', () => {
  const open = document.body.dataset.menuOpen !== 'true';
  if (open) {
    document.body.dataset.menuOpen = 'true';
    menuToggle.setAttribute('aria-expanded', 'true');
    menuToggle.setAttribute('aria-label', 'Close dashboard menu');
    document.querySelector('#shell').inert = true;
    (nav.querySelector('[aria-current]:not([hidden])') || document.querySelector('.brand')).focus();
  } else closeMenu();
});
menuBackdrop.addEventListener('click', () => closeMenu(true));
matchMedia('(max-width: 700px)').addEventListener('change', () => closeMenu());
document.querySelector('#sidebar').addEventListener('click', event => {
  if (event.target.closest('a')) closeMenu(true);
});

const el = (tag, value, cls) => {
  const node = document.createElement(tag);
  if (value !== undefined) node.textContent = value;
  if (cls) node.className = cls;
  return node;
};
const rawValue = value => typeof value === 'string' ? value : JSON.stringify(value ?? null);
const yamlScalar = value => {
  if (typeof value === 'string') return JSON.stringify(value);
  if (value === null) return 'null';
  if (typeof value === 'boolean' || typeof value === 'number') return String(value);
  return JSON.stringify(value);
};
function yamlValue(value, indent = 0) {
  const pad = ' '.repeat(indent);
  if (Array.isArray(value)) {
    if (!value.length) return '[]';
    return value.map(item => {
      const nested = item !== null && typeof item === 'object' && Object.keys(item).length > 0;
      return nested ? `${pad}-\n${yamlValue(item, indent + 2)}` : `${pad}- ${yamlValue(item, indent + 2)}`;
    }).join('\n');
  }
  if (value && typeof value === 'object') {
    const entries = Object.entries(value);
    if (!entries.length) return '{}';
    return entries.map(([key, item]) => {
      const nested = item !== null && typeof item === 'object' && Object.keys(item).length > 0;
      return `${pad}${yamlScalar(key)}:${nested ? `\n${yamlValue(item, indent + 2)}` : ` ${yamlValue(item, indent + 2)}`}`;
    }).join('\n');
  }
  return yamlScalar(value);
}
const displayValue = value => {
  if (value === undefined) return 'Unavailable';
  if (value === null) return 'Not recorded';
  if (typeof value === 'boolean') return value ? 'Enabled' : 'Disabled';
  if (typeof value === 'string') return value;
  if (typeof value === 'number') return String(value);
  return '';
};
const parsedStructured = value => {
  if (typeof value !== 'string' || !/^\s*[\[{]/.test(value)) return value;
  try {
    const parsed = JSON.parse(value);
    return parsed && typeof parsed === 'object' ? parsed : value;
  } catch { return value; }
};
async function request(path, fields) {
  const options = {cache: 'no-store', credentials: 'same-origin'};
  if (fields) {
    options.method = 'POST';
    options.headers = {'Content-Type': 'application/x-www-form-urlencoded'};
    options.body = new URLSearchParams({...fields, csrf});
  }
  const response = await fetch(`${base}${path}`, options);
  const data = await response.json();
  if (!response.ok) throw new Error(data.error || `HTTP ${response.status}`);
  return data;
}
function chips(values) {
  const list = el('div', undefined, 'chip-list');
  if (!values.length) return el('span', 'None', 'muted');
  for (const value of values) list.append(el('span', displayValue(value), 'chip'));
  return list;
}
function valueNode(input, depth = 0) {
  const value = parsedStructured(input);
  if (Array.isArray(value)) {
    if (value.length && value.every(pair => Array.isArray(pair) && pair.length === 2)) {
      const pairs = el('div', undefined, 'structured');
      for (const [key, nested] of value) {
        const row = el('div');
        row.append(el('strong', `${displayValue(key)}: `), valueNode(nested, depth + 1));
        pairs.append(row);
      }
      return pairs;
    }
    if (value.every(item => item === null || typeof item !== 'object')) return chips(value.map(displayValue));
    const list = el('ul');
    for (const item of value) { const row = el('li'); row.append(valueNode(item, depth + 1)); list.append(row); }
    return list;
  }
  if (value && typeof value === 'object') {
    if (depth > 4) return el('span', 'Nested values');
    const details = el('details');
    details.append(el('summary', 'View values'));
    const list = el('div', undefined, 'structured');
    for (const [key, nested] of Object.entries(value)) {
      const row = el('div');
      row.append(el('strong', key + ': '), valueNode(nested, depth + 1));
      list.append(row);
    }
    details.append(list);
    return details;
  }
  return el('span', displayValue(value));
}
function copyButton(value, ariaLabel = 'Copy value') {
  const copy = el('button', undefined, 'copy-icon');
  copy.type = 'button';
  copy.setAttribute('aria-label', ariaLabel);
  copy.title = ariaLabel;
  const icon = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  icon.setAttribute('viewBox', '0 0 20 20');
  icon.setAttribute('aria-hidden', 'true');
  const path = document.createElementNS('http://www.w3.org/2000/svg', 'path');
  path.setAttribute('d', 'M7 6V3.5h9.5V14H14M3.5 6H14v10.5H3.5z');
  icon.append(path);
  copy.append(icon);
  copy.addEventListener('click', async () => {
    try { await navigator.clipboard.writeText(rawValue(value)); }
    catch (failure) { error.textContent = `Copy failed: ${failure.message}`; }
  });
  return copy;
}
function copyable(value, ariaLabel = 'Copy value') {
  const box = el('div', undefined, 'copyable');
  box.append(valueNode(value), copyButton(value, ariaLabel));
  return box;
}
function payloadValue(value) {
  if (value === undefined) return el('span', 'Unavailable');
  if (value === null) return el('code', 'null');
  if (typeof value === 'boolean') return el('code', String(value));
  if (typeof value === 'number') return el('code', String(value));
  if (typeof value === 'string') {
    const block = el('div', undefined, 'payload-field');
    block.append(el('span', 'String', 'payload-type'), el('pre', value, 'payload-text'));
    return block;
  }
  if (Array.isArray(value)) {
    const wrapper = el('div', undefined, 'payload-field');
    const pairs = value.length > 0 && value.every(pair => Array.isArray(pair) && pair.length === 2 && typeof pair[0] === 'string');
    wrapper.append(el('span', `${pairs ? 'Pairs' : 'Array'} (${value.length})`, 'payload-type'));
    if (pairs) {
      const list = el('dl');
      for (const [key, nested] of value) {
        list.append(el('dt', displayValue(key)));
        const detail = el('dd'); detail.append(payloadValue(nested)); list.append(detail);
      }
      wrapper.append(list);
    } else {
      const list = el('ol');
      for (const nested of value) { const item = el('li'); item.append(payloadValue(nested)); list.append(item); }
      wrapper.append(list);
    }
    return wrapper;
  }
  const wrapper = el('div', undefined, 'payload-field');
  const entries = Object.entries(value);
  wrapper.append(el('span', `Object (${entries.length} fields)`, 'payload-type'));
  const list = el('dl');
  for (const [key, nested] of entries) {
    list.append(el('dt', key));
    const detail = el('dd'); detail.append(payloadValue(nested)); list.append(detail);
  }
  wrapper.append(list);
  return wrapper;
}
function table(headers, rows, cls = '') {
  const wrap = el('div', undefined, `table-wrap ${cls}`.trim());
  const grid = el('table');
  const head = el('tr');
  headers.forEach(label => head.append(el('th', label)));
  const thead = el('thead'); thead.append(head); grid.append(thead);
  const body = el('tbody');
  rows.forEach(row => {
    const tr = el('tr');
    row.forEach(cell => {
      const td = el('td');
      td.append(cell instanceof Node ? cell : valueNode(cell));
      tr.append(td);
    });
    body.append(tr);
  });
  grid.append(body); wrap.append(grid); return wrap;
}
function button(label, action, cls) {
  const result = el('button', label, cls);
  result.type = 'button';
  result.addEventListener('click', async () => {
    result.disabled = true; error.textContent = '';
    try { await action(); }
    catch (failure) { error.textContent = failure.message; }
    finally { result.disabled = false; }
  });
  return result;
}
function picker(label, values, current) {
  const control = el('select');
  control.setAttribute('aria-label', label);
  for (const item of values) {
    const option = el('option', Array.isArray(item) ? item[1] : item);
    option.value = Array.isArray(item) ? item[0] : item;
    control.append(option);
  }
  control.value = current;
  return control;
}
function dateText(value) {
  if (value === undefined || value === null || value === '') return '—';
  const date = new Date(typeof value === 'number' ? value * 1000 : value);
  return Number.isNaN(date.getTime()) ? '—' : date.toLocaleString();
}
const money = value => typeof value === 'number' && Number.isFinite(value)
  ? new Intl.NumberFormat('en-US', {style: 'currency', currency: 'USD', maximumFractionDigits: 2}).format(value)
  : 'No recorded data';
function section(title, description) {
  const page = el('section', undefined, 'page');
  const head = el('div', undefined, 'page-head');
  head.append(el('h1', title));
  if (description) head.append(el('p', description));
  page.append(head);
  return page;
}
function sourceBadge(row) {
  const raw = row.locked ? 'policy' : String(row.source || 'default');
  const source = /omp/i.test(raw) ? 'OMP' : raw.toLowerCase();
  const badge = el('span', source, 'source-chip');
  badge.title = row.file || 'Default';
  badge.setAttribute('aria-label', `${source} source; file path shown on hover`);
  return badge;
}
function statusBadge(label, value, style = 'status-neutral') {
  return el('span', `${label}: ${value}`, `status-badge ${style}`);
}
function metric(label, value) {
  const card = el('div', undefined, 'metric-card');
  card.append(el('strong', value), el('span', label));
  return card;
}
function sessionRows(state) {
  return (state.sessions || []).flatMap(group => (group.sessions || []).map(row => ({...row, workspace: group.workspace})))
    .sort((left, right) => Number(right.modified || 0) - Number(left.modified || 0));
}
function homePage(state) {
  const page = section('Home', 'Health, spend and the latest workspace activity.');
  const health = state.overview.health || {};
  const healthStatus = health.status || 'not run';
  const healthStyle = healthStatus === 'pass' ? 'status-pass' : healthStatus === 'fail' ? 'status-fail' : 'status-neutral';
  const statuses = el('div', undefined, 'status-row');
  statuses.append(statusBadge('Doctor', healthStatus, healthStyle),
    statusBadge('Mode', displayValue(state.overview.mode)),
    statusBadge('Workspace', displayValue(state.overview.workspace)));
  if (health.sign_in_required) statuses.append(statusBadge('Sign-in', 'required', 'status-fail'));
  if (health.at) statuses.append(el('span', `Doctor check ${dateText(health.at)}`, 'muted'));
  page.append(statuses);
  const signIn = state.models?.sign_in || {};
  const signInWarnings = (signIn.providers || []).filter(entry => entry.status === 'not signed in');
  for (const entry of signInWarnings) {
    const roles = (entry.roles || []).map(role => role.replace(/[_-]/g, ' ')).join(', ');
    page.append(el('p', `⚠ ${entry.label || entry.provider} not signed in${roles ? ` (${roles})` : ''} · Sign in from strm ai → Advanced → Setup`, 'status-fail'));
  }
  const totals = state.usage.totals || {};
  const pending = (state.approvals || []).filter(row => row.status === 'pending').length;
  const metrics = el('div', undefined, 'metric-grid');
  metrics.append(metric('Last 7 days', money(totals.week)), metric('Last 30 days', money(totals.month)), metric('Needs you · pending approvals', String(pending)));
  page.append(metrics);
  const facts = el('div', undefined, 'fact-card');
  facts.append(el('span', 'Launch facts'));
  for (const [label, value] of [
    ['Version', state.overview.version], ['Contract hash', state.overview.contract_hash],
    ['Agents', state.overview.agent_count], ['Skills', state.overview.skill_count],
    ['Providers', state.overview.providers]
  ]) {
    const item = el('span', undefined, 'fact-list');
    item.append(el('span', label), el('strong', displayValue(value)));
    facts.append(item);
  }
  page.append(facts, el('h2', 'Model roles'));
  const roleGrid = el('div', undefined, 'role-grid');
  const roleValues = state.models.roles || {};
  for (const [key, label] of [['default', 'Main'], ['coder', 'Coder'], ['reviewer', 'Reviewer'], ['researcher', 'Researcher']]) {
    const model = key === 'default' ? (roleValues.default ?? roleValues.main) : roleValues[key];
    const card = el('div', undefined, 'role-card');
    card.append(el('span', label), el('strong', displayValue(model)));
    roleGrid.append(card);
  }
  page.append(roleGrid, el('h2', 'Recent sessions'));
  const recent = sessionRows(state).slice(0, 5);
  page.append(table(['Session', 'Workspace', 'Last activity'], recent.map(row => {
    const title = el('div');
    title.append(el('strong', row.title || '(untitled)'), copyable(row.id, 'Copy session ID'));
    return [title, row.workspace, dateText(row.modified)];
  }), 'compact'));
  if (!recent.length) page.append(el('p', 'No recent sessions.'));
  return page;
}
function architectureNode(title, detail) {
  const node = el('div', undefined, 'arch-node');
  node.append(el('strong', title), el('span', detail));
  return node;
}
function architectureCluster(title, nodes) {
  const cluster = el('section', undefined, 'arch-cluster');
  cluster.append(el('h3', title));
  const list = el('ul', undefined, 'arch-node-list');
  for (const [label, detail] of nodes) {
    const item = el('li');
    item.append(el('strong', label), el('span', detail));
    list.append(item);
  }
  cluster.append(list);
  return cluster;
}
function architectureLink(label, direction = '→') {
  const link = el('div', undefined, 'arch-connector');
  link.append(el('span', label), el('span', direction, 'arch-arrow'));
  return link;
}
function architectureFigure(title, description, diagram) {
  const figure = el('figure', undefined, 'architecture-figure');
  const caption = el('figcaption');
  caption.append(el('h2', title), el('p', description, 'muted'));
  figure.append(caption, diagram);
  return figure;
}
function architecturePage() {
  const page = section('Architecture', 'How Storm, its configuration, updates and board work fit together.');
  const system = el('div', undefined, 'arch-system');
  const systemFlow = el('div', undefined, 'arch-system-flow');
  systemFlow.append(
    architectureCluster('Project roles', [
      ['Owner', 'Priorities · decisions'], ['Builder', 'Changes · checks'], ['Reviewer', 'Acceptance · feedback']
    ]),
    architectureLink('Cards · assignments · reviews'),
    architectureCluster('GitHub', [
      ['Team board', 'Issues · labels · reports'], ['Repositories', 'Source · branches · workflows']
    ]),
    architectureLink('Assignments · changes · reports', '↔'),
    architectureCluster('Local workspace', [
      ['Storm', 'CLI · dashboard · board worker'], ['OMP', 'Agent sessions · tools']
    ])
  );
  const providerFlow = el('div', undefined, 'arch-provider-flow');
  providerFlow.append(architectureLink('Model requests'), architectureCluster('Model providers', [
    ['Configured providers', 'Models · access · usage']
  ]));
  system.append(systemFlow, providerFlow);
  page.append(architectureFigure('System overview', 'Board workflow · local execution · model access', system));

  const layers = el('div', undefined, 'arch-layer-grid');
  for (const [name, contains, lives, audience] of [
    ['Core', 'CLI · setup · updates · dashboard · themes', 'Storm installation', 'All users'],
    ['Skills and packs', 'Built-in skills · optional extensions', 'Catalog · local installation', 'Users of each skill or pack'],
    ['Settings', 'Models · roles · board configuration', '~/.config/storm · project repository', 'User or project team']
  ]) {
    const card = el('section', undefined, 'arch-layer');
    card.append(el('h3', name), el('p', contains), el('p', `Lives in · ${lives}`), el('p', `Who gets it · ${audience}`));
    layers.append(card);
  }
  page.append(architectureFigure('Layers', 'Components · locations · scope', layers));

  const reconcile = el('div', undefined, 'arch-reconcile-flow');
  reconcile.append(
    architectureCluster('Sources of truth', [
      ['storm.yml', '~/.config/storm/storm.yml · settings, roles, providers, update and board'],
      ['Theme files', 'controller/themes/*.json · palette, gradient and symbols'],
      ['Team config', 'Board repo .strm/team.yml']
    ]),
    architectureLink('Read and compare'),
    architectureCluster('Reconcile', [
      ['At every start and after update', 'Compute each owned target; regenerate only when it differs']
    ]),
    architectureLink('Regenerate changed targets'),
    architectureCluster('Storm-owned derived targets', [
      ['OMP launch overlay', 'Launch-time configuration'], ['Storm theme', 'Terminal palette and symbols'],
      ['Dashboard CSS', 'Generated theme tokens'], ['Shell and desktop', 'PATH entry · desktop launcher']
    ])
  );
  const userOwned = el('aside', undefined, 'arch-compare');
  userOwned.append(el('strong', 'Compared only · never written'), el('span', '~/.omp/agent/config.yml is user-owned; differences are reported by strm doctor.'));
  const reconcileDiagram = el('div', undefined, 'arch-diagram-stack');
  reconcileDiagram.append(reconcile, userOwned,
    el('p', 'A reconciliation reports only what changed, for example: “Synced: Storm theme, overlay”.', 'arch-note'));
  page.append(architectureFigure('Source of truth and reconciliation', 'Storm computes derived consumers from owned sources and never copies generated values back.', reconcileDiagram));

  const updateDiagram = el('div', undefined, 'arch-update-diagram');
  updateDiagram.append(
    architectureCluster('Update source', [
      ['update.source', 'GitHub releases · GitHub branch · local checkout']
    ]),
    architectureLink('Check version'),
    architectureNode('Newer version?', 'No → start chat'),
    architectureLink('Yes'),
    (() => {
      const decision = el('div', undefined, 'arch-update-branches');
      const update = el('section', undefined, 'arch-update-branch');
      update.append(el('h3', 'Ask to update'), el('p', 'Show source and old → new version.'));
      const steps = el('ol');
      for (const step of ['Fetch', 'Verify', 'Install and activate', 'Reconcile', 'Start chat']) {
        steps.append(el('li', step));
      }
      update.append(steps);
      const decline = el('section', undefined, 'arch-update-branch');
      decline.append(el('h3', 'Choose No'), el('p', 'Skip the update and start chat.'));
      decision.append(update, decline);
      return decision;
    })()
  );
  updateDiagram.append(el('p', 'Update on start · auto / ask / off. Automatic card runs check before claiming a card; idle checks do not update.', 'arch-note'));
  page.append(architectureFigure('Update', 'Storm verifies a candidate and shows its notes before asking whether to activate it.', updateDiagram));

  const boardFlow = el('ol', undefined, 'arch-sequence arch-board-sequence');
  for (const [title, detail] of [
    ['Create a card', 'Goal and done-when; assign it and label agent:ready.'],
    ['Storm picks it up', 'Assigned to the local GitHub user; ready label set by a team member in .strm/team.yml.'],
    ['Mark running', 'Storm adds agent:running before starting work.'],
    ['Work and verify', 'Storm implements the card and runs relevant checks; larger work gets review.'],
    ['Report completion', 'Storm posts the standard report and sets agent:review for human review.'],
    ['Human review', 'Review or merge; reply and set agent:ready again if more work is needed.']
  ]) {
    const item = el('li', undefined, 'arch-sequence-item');
    item.append(architectureNode(title, detail));
    boardFlow.append(item);
  }
  const boardDiagram = el('div', undefined, 'arch-diagram-stack');
  boardDiagram.append(boardFlow, el('p', 'Pickup requires all three conditions: agent:ready, assignment to the local user, and a ready label set by a team member.', 'arch-note'));
  page.append(architectureFigure('Board flow', 'Storm checks for eligible cards every five minutes when enabled.', boardDiagram));
  return page;
}

const nativeTopics = [
  ['parts', 'Parts', 'Storm keeps its product, configuration and OMP separate.', [
    ['strm', 'Native Storm CLI', 'Configuration, setup and dashboard behavior'],
    ['storm.yml', 'Owner settings', 'User preferences and workspace overrides'],
    ['OMP', 'Model runtime', 'Uses the launch overlay and its own credentials']
  ]],
  ['board', 'Board card', 'One card runs at a time; the oldest trusted Ready event wins.', [
    ['Ready', 'Assigned + trusted label', 'Skip manual, chat and owner-waiting cards'],
    ['Running', 'Claim + read back', 'Run offline; retain acknowledged changes'],
    ['Check', 'Owner-pinned checks', 'Test an immutable copy of the retained changes'],
    ['Finish', 'Land or hold', 'Post one report; never retry an unknown push']
  ]],
  ['start-update', 'Start and update', 'Startup checks the configured update policy before continuing.', [
    ['Source', 'Releases, branch or local checkout', 'Selected in update.source'],
    ['Check', 'Compare versions', 'update.check controls when to check'],
    ['Decision', 'Auto, ask or off', 'update.on_start controls activation'],
    ['Continue', 'Install only when allowed', 'Otherwise start without updating']
  ]],
  ['sign-in-models', 'Sign-in and models', 'Storm preferences select model roles; account credentials stay with OMP.', [
    ['Sign in', 'Provider account', 'Authentication is managed by OMP'],
    ['Select', 'providers + models', 'Storm chooses allowed providers and role models'],
    ['Launch', 'Storm config + OMP', 'Storm supplies its settings to the OMP runtime']
  ]],
  ['setting-locations', 'Setting locations', 'One Storm profile holds user settings and optional workspace overrides.', [
    ['User', 'storm.yml', 'XDG config directory · storm/storm.yml'],
    ['Workspace', 'Same storm.yml', 'Overrides are scoped to this workspace'],
    ['Derived', 'OMP launch configuration', 'Generated for Storm; not an independent preference'],
    ['Credentials', 'OMP', 'Not stored as Storm preferences']
  ]]
];
let nativeShowAll = false;
let nativeSettingNodes = [];
let savedCommand = '';
function configCommand(key, value, scope) {
  const literal = /^[a-zA-Z0-9_./:+-]+$/.test(value) ? value : "'" + value.replaceAll("'", "'\\''") + "'";
  return `strm config set ${scope === 'workspace' ? '--workspace ' : ''}${key} -- ${literal}`;
}
function nativeValue(value) {
  if (value === undefined) return 'Not reported';
  if (value === null) return 'null';
  if (typeof value === 'boolean') return value ? 'true' : 'false';
  if (typeof value === 'string') return value;
  if (typeof value === 'number') return String(value);
  return yamlValue(value);
}
const pickupKey = 'board.paused';
const pickupLabel = 'Automatic Board Pickup';
const configLabels = {
  [pickupKey]: pickupLabel, 'setup.ask_folder': 'Ask for folder on New session',
  'setup.mode': 'New session mode', 'setup.desktop_icon': 'Desktop icon',
  view: 'Chat activity', 'web.search': 'Web search', 'web.sites': 'Allowed websites',
  'omp.stt.enabled': 'Dictation', 'dictation.start': 'Spoken start phrase', 'dictation.end': 'Spoken send phrase',
  'omp.skills.includeSkills': 'Allowed skills',
  'update.on_start': 'Startup updates', 'update.check': 'Check for updates',
  'board.repo': 'Repository', 'board.project': 'Project', 'board.max_cost': 'Run limit (USD)',
  'board.safety_ceiling_hours': 'Time limit (hours)', 'omp.task.maxConcurrency': 'Concurrent agents'
};
const settingOptions = {
  providers: ['all', 'both', 'claude', 'openai', 'custom'], view: ['compact', 'detailed'],
  'setup.mode': ['normal', 'humanless'], 'update.on_start': ['auto', 'ask', 'off'],
  'update.check': [['every_start', 'Every start'], ['daily', 'Daily']],
  'omp.providers.cacheWarming': ['off', 'streaming', 'idle']
};
function switchButton(label, on, change) {
  const toggle = button(on ? 'On' : 'Off', () => change(!on), 'setting-switch');
  toggle.setAttribute('role', 'switch');
  toggle.setAttribute('aria-label', label);
  toggle.setAttribute('aria-checked', String(on));
  return toggle;
}

function settingRow(row) {
  const {key} = row;
  const name = configLabels[key] || key;
  const editable = row.editor !== undefined && !row.locked;
  const boolean = typeof row.value === 'boolean';
  const display = value => key === pickupKey ? !value : value;
  const card = el('article', undefined, 'native-setting');
  if (row.changed) card.classList.add('is-changed');
  const info = button(name, () => {
    metadata.hidden = !metadata.hidden;
    info.setAttribute('aria-expanded', String(!metadata.hidden));
  }, 'setting-name');
  info.setAttribute('aria-expanded', 'false');
  info.title = row.description;
  const metadata = el('div', undefined, 'native-setting-meta muted');
  metadata.hidden = true;
  metadata.append(el('span', row.description), el('span', `Source: ${row.source || 'Default'}`));
  if (name !== key && key !== pickupKey) metadata.append(el('code', key));
  if (row.default != null) metadata.append(el('span', `Default: ${boolean ? display(row.default) ? 'On' : 'Off' : nativeValue(row.default)}`));
  if (row.reason) metadata.append(el('span', row.reason));

  const value = el('div', undefined, 'native-setting-value');
  const actions = el('div', undefined, 'setting-controls');
  const scope = editable && row.workspace ? picker(`Save scope for ${name}`, [['user', 'User'], ['workspace', 'Workspace']], row.source === 'workspace' ? 'workspace' : 'user') : null;
  const editor = () => scope?.value === 'workspace' ? row.workspace_editor ?? row.editor : row.editor;
  const feedback = el('div', '', 'native-edit-feedback');
  feedback.setAttribute('role', 'alert');
  const save = async text => {
    const change = {key, value: text, scope: scope?.value || 'user'};
    feedback.textContent = '';
    try {
      await request('/api/config', change);
      savedCommand = configCommand(key, change.value, change.scope);
      await refresh();
      const saved = nativeSettingNodes.find(item => item.key === key)?.node;
      const focus = saved && !saved.hidden ? saved.querySelector('.setting-controls button') : content.querySelector('.native-config-tools button');
      focus?.focus({preventScroll: true});
    } catch (failure) { feedback.textContent = failure.message; }
  };
  if (scope) actions.append(scope);
  if (!editable) {
    value.append(valueNode(row.value));
    actions.append(el('span', row.locked ? 'Locked' : row.reason || 'Read only', 'muted'));
  } else if (key === 'setup.desktop_icon' && row.value == null) {
    value.append(el('span', 'Not set', 'muted'));
    actions.append(button('On', () => save('true')), button('Off', () => save('false')));
  } else if (boolean) {
    const renderSwitch = () => {
      const on = display(editor() === 'true');
      const toggle = switchButton(name, on, checked => save(String(display(checked))));
      actions.querySelector('[role=switch]')?.remove();
      actions.append(toggle);
      const preview = configCommand(key, String(display(!on)), scope?.value);
      toggle.title = preview;
      value.textContent = row.description;
      value.classList.add('muted');
    };
    scope?.addEventListener('change', renderSwitch);
    renderSwitch();
  } else {
    value.append(row.value == null ? el('span', 'Not set', 'muted') : valueNode(row.value));
    const edit = button('Edit', () => {
      value.hidden = true;
      edit.hidden = true;
      const options = settingOptions[key];
      const structured = typeof row.value === 'object' && row.value !== null ||
        ['board.source_paths', 'board.private_roots', 'board.chat_cards', 'board.agent_room', 'review.larger_work.pool', 'omp.task.agentModelOverrides', 'omp.retry.fallbackChains', 'omp.disabledProviders', 'omp.skills.customDirectories'].includes(key);
      const numeric = typeof row.value === 'number' || ['board.safety_ceiling_hours', 'board.auto_sessions', 'board.session_idle_hours'].includes(key);
      const control = options ? picker(`New value for ${name}`, options, '') : el(structured ? 'textarea' : 'input');
      control.setAttribute('aria-label', `New value for ${name}`);
      if (numeric) control.type = 'number';
      if (structured) control.rows = Math.min(12, Math.max(3, Math.ceil(editor().length / 60)));
      const preview = el('code', '', 'setting-command');
      const list = () => ['web.search', 'web.sites', 'dictation.start', 'dictation.end'].includes(key) && control.value.trim().startsWith('[');
      const entered = () => structured || numeric || list() ? control.value :
        key === 'codex_weekly_fallback' && !control.value ? 'null' : JSON.stringify(control.value);
      const update = () => { preview.textContent = configCommand(key, entered(), scope?.value); };
      const reset = () => {
        const raw = editor();
        if (options && raw === 'null' && !control.querySelector('[value=""]')) {
          const placeholder = el('option', 'Choose…');
          placeholder.value = '';
          placeholder.disabled = true;
          control.prepend(placeholder);
        }
        control.value = structured ? raw : raw === 'null' ? '' : raw.startsWith('"') ? JSON.parse(raw) : raw;
        update();
      };
      reset();
      scope?.addEventListener('change', reset);
      control.addEventListener('input', update);
      const submit = button('Save', () => {
        if (options && !control.value) { control.focus(); return; }
        return save(entered());
      });
      const cancel = button('Cancel', () => {
        scope?.removeEventListener('change', reset);
        for (const node of [control, preview, submit, cancel]) node.remove();
        feedback.textContent = '';
        value.hidden = edit.hidden = false;
        edit.focus();
      });
      control.addEventListener('keydown', event => {
        if (event.key === 'Escape') cancel.click();
        if (event.key === 'Enter' && (!structured || event.ctrlKey || event.metaKey)) {
          event.preventDefault();
          submit.click();
        }
      });
      value.after(control);
      actions.append(submit, cancel);
      card.append(preview);
      control.focus();
    });
    edit.setAttribute('aria-label', `Edit ${name}`);
    actions.append(edit);
  }
  card.append(info, value, actions, metadata, feedback);
  return card;
}


function nativeConfig(state) {
  const page = section('All settings');
  const rows = Array.isArray(state.configuration?.settings) ? state.configuration.settings : [];
  const toolbar = el('div', undefined, 'actions native-config-tools');
  const toggle = button(nativeShowAll ? 'Show changed only' : 'Show all', () => {
    nativeShowAll = !nativeShowAll;
    toggle.textContent = nativeShowAll ? 'Show changed only' : 'Show all';
    toggle.setAttribute('aria-pressed', String(nativeShowAll));
    filterNativeSettings();
  });
  toggle.setAttribute('aria-pressed', String(nativeShowAll));
  toolbar.append(toggle, el('span', `${rows.filter(row => row.changed).length} changed`, 'muted'));
  page.append(toolbar);
  if (savedCommand) {
    const receipt = el('div', undefined, 'actions config-receipt');
    receipt.setAttribute('role', 'status');
    receipt.append(el('strong', 'What this did'), el('span', 'Saved'), el('code', savedCommand), copyButton(savedCommand, 'Copy saved command'));
    page.append(receipt);
  }
  nativeSettingNodes = [];
  const groups = new Map();
  for (const row of rows) {
    const key = String(row.key || '');
    const groupName = settingGroup(key);
    let group = groups.get(groupName);
    if (!group) {
      group = el('section', undefined, 'setting-group native-setting-group');
      group.append(el('h2', groupName));
      groups.set(groupName, group);
      page.append(group);
    }
    const card = settingRow(row);
    group.append(card);
    nativeSettingNodes.push({key, node: card, haystack: `${key} ${configLabels[key] || ''} ${row.description || ''} ${nativeValue(row.value)} ${nativeValue(row.default)} ${row.source || ''} ${row.file || ''}`.toLowerCase(), changed: row.changed === true});

  }
  const empty = el('p', '', 'native-config-empty muted');
  page.append(empty);
  if (state.configuration?.error) page.prepend(el('p', state.configuration.error, 'native-inline-error'));
  filterNativeSettings();
  return page;
}

function filterNativeSettings() {
  const query = search.value.trim().toLowerCase();
  let visible = 0;
  for (const item of nativeSettingNodes) {
    const match = !query || item.haystack.includes(query);
    item.node.hidden = !match || (!nativeShowAll && !item.changed && !query);

    if (!item.node.hidden) visible++;
  }
  for (const group of content.querySelectorAll('.native-setting-group')) {
    group.hidden = !group.querySelector('.native-setting:not([hidden])');
  }
  const empty = content.querySelector('.native-config-empty');
  if (empty) {
    empty.hidden = visible > 0;
    empty.textContent = query ? 'No matching settings' : nativeShowAll ? 'No settings' : 'No changes';
  }
}
function nativeDiagram(topic) {
  const width = 365, height = topic[3].length * 76 + 8;
  const svg = svgElement('svg', {viewBox: `0 0 ${width} ${height}`, role: 'img', 'aria-label': `${topic[1]} flow diagram`, class: 'native-diagram'});
  const title = svgElement('title'); title.textContent = topic[1]; svg.append(title);
  topic[3].forEach(([name, label, detail], index) => {
    const y = 12 + index * 76;
    svg.append(svgElement('rect', {x: 2, y, width: 361, height: 58, rx: 8, class: 'native-diagram-box'}));
    const main = svgElement('text', {x: 13, y: y + 24, class: 'native-diagram-title'}); main.textContent = `${name} · ${label}`; svg.append(main);
    const desc = svgElement('text', {x: 13, y: y + 44, class: 'native-diagram-detail'}); desc.textContent = detail; svg.append(desc);
    if (index < topic[3].length - 1) svg.append(svgElement('path', {d: `M182 ${y + 60}v14m-4-4 4 4 4-4`, class: 'native-diagram-arrow'}));
  });
  return svg;
}
function nativeWiki(topicId) {
  const selected = nativeTopics.find(topic => topic[0] === topicId) || nativeTopics[0];
  const page = section('Wiki');
  const links = el('nav', undefined, 'native-wiki-nav');
  links.setAttribute('aria-label', 'Wiki topics');
  for (const [id, label] of nativeTopics) {
    const link = el('a', label); link.href = `#wiki-${id}`;
    if (id === selected[0]) link.setAttribute('aria-current', 'page');
    links.append(link);
  }
  const panel = el('section', undefined, 'native-wiki-topic');
  panel.id = `wiki-${selected[0]}`;
  panel.append(el('h2', selected[1]), el('p', selected[2]), nativeDiagram(selected));
  if (selected[0] === 'setting-locations') panel.append(el('p', 'Edit only the values shown as editable in Config. The server validates each submitted YAML value; credentials and generated runtime files are not owner settings.', 'muted'));
  page.append(links, panel);
  return page;
}

const claudeSkillsKey = 'claude_code_skills';
const settingLabel = key => ({
  [claudeSkillsKey]: 'Load Claude Code skills from ~/.claude/skills',
  'update.on_start': 'Update on start'
})[key] || key;
const settingSearch = key => `${key} ${settingLabel(key)}`.toLowerCase();

function settingsEditor(row) {
  const details = el('details');
  details.append(el('summary', 'Edit value'));
  const controls = el('div', undefined, 'edit');
  const structured = row.value !== null && typeof row.value === 'object';
  const claudeSkills = row.key === claudeSkillsKey;
  const control = claudeSkills
    ? picker(settingLabel(row.key), [['false', 'Off'], ['true', 'On']], String(row.value))
    : el(structured ? 'textarea' : 'input');
  if (!claudeSkills) control.setAttribute('aria-label', `New value for ${row.key}`);
  if (structured) control.placeholder = 'Enter a replacement list or map in YAML';
  control.value = yamlValue(row.value);
  const scope = claudeSkills ? null : picker(`Save scope for ${row.key}`, [['user', 'User'], ['workspace', 'Workspace']], 'user');
  controls.append(control);
  if (scope) controls.append(scope);
  controls.append(button('Save', async () => {
    const entered = control.value.trim();
    if (structured && !entered) throw new Error('Enter a list or map in YAML.');
    const value = structured && !entered.startsWith('{') && !entered.startsWith('[')
      ? '\n' + control.value.split('\n').map(line => '  ' + line).join('\n')
      : control.value;
    await request('/api/config', {key: row.key, value, scope: scope?.value ?? 'user'});
    await refresh();
  }));
  details.append(controls);
  return details;
}
let showAllSettings = true;
let currentState = null;
let boardValue = null;
let boardPromise = null;
let currentPage = 'home';
let pendingSectionAnchor = null;
const settingNodes = [];
const settingGroups = [];
let settingsEmptyNote = null;
function settingGroup(key) {
  const normalized = String(key || '').toLowerCase();
  if (normalized === 'providers') return 'Providers';
  if (normalized === 'codex_weekly_fallback' || normalized === 'models' || normalized.startsWith('models.')) return 'Models';
  if (normalized.startsWith('web.')) return 'Web';
  if (normalized.startsWith('update.')) return 'Update';
  if (normalized === 'board' || normalized.startsWith('board.')) return 'Board';
  if (normalized.startsWith('setup.')) return 'Setup';
  if (normalized.startsWith('review.')) return 'Review';
  if (normalized === 'packs') return 'Packs';
  if (normalized === 'theme' || normalized.startsWith('theme.')) return 'Theme';
  if (normalized === 'omp' || normalized.startsWith('omp.')) return 'OMP';
  if (normalized === 'claude_code_skills') return 'Skills';
  if (normalized === 'rtk') return 'Developer tools';
  if (normalized === 'workspace_commands') return 'Workspace commands';
  if (normalized === 'view' || normalized === 'setup' || normalized === 'workspaces') return 'Workspace';
  if (normalized === 'version') return 'System';
  return 'Other settings';
}
function syncState(value) {
  if (value === true) return {label: '✓ In sync', style: 'status-pass'};
  if (value === false) return {label: '↻ Out of sync', style: 'status-fail'};
  return {label: 'Not reported', style: 'status-neutral'};
}
function checkedAge(checkedAt) {
  if (typeof checkedAt !== 'number' || !Number.isFinite(checkedAt)) return 'age unknown';
  return `checked ${Math.floor(Math.max(0, Date.now() / 1000 - checkedAt) / 60)} min ago`;
}
function quotaLabels(percent) {
  if (!Number.isFinite(percent) || percent < 0) return null;
  const used = Math.round(percent);
  return {used: `${used}% used`, left: `${Math.max(0, 100 - used)}% left`};
}
function limitRows(state) {
  const usage = state.subscription_limits || {};
  const providers = Array.isArray(usage.providers) ? usage.providers : [];
  const age = checkedAge(usage.checked_at);
  const rows = [];
  for (const provider of providers) {
    const limits = Array.isArray(provider.limits) ? provider.limits : [];
    if (!limits.length) {
      rows.push([provider.provider || 'Unknown provider', 'Unknown', 'Unknown', 'Unknown', `${provider.reason || usage.error || 'Limits unknown'} · ${age}`]);
      continue;
    }
    for (const limit of limits) {
      const fraction = limit.used_fraction;
      const quota = Number.isFinite(fraction) && quotaLabels(fraction * 100);
      const used = quota ? `${quota.used} · ${quota.left}` : 'Unknown';
      const reasons = [];
      if (!quota) reasons.push('Usage fraction not reported');
      const reset = limit.reset_at == null || limit.reset_at === '' ? 'Unknown' : dateText(limit.reset_at);
      if (reset === 'Unknown' || reset === '—') reasons.push(reset === '—' ? 'Reset time unavailable from OMP' : 'Reset time not reported');
      const windowLabel = ({'5h': '5-hour', '7d': 'Weekly (7 days)'})[limit.window] || limit.window || 'Unknown window';
      rows.push([provider.provider || 'Unknown provider', windowLabel, used, reset === '—' ? 'Unknown' : reset,
        `${reasons.length ? reasons.join('; ') + ' · ' : ''}${age}`]);
    }
  }
  if (!rows.length) rows.push(['Unknown', 'Unknown', 'Unknown', 'Unknown', `${usage.error || 'OMP did not report subscription limits'} · ${age}`]);
  return rows;
}
function renderConfig(state, page) {
  const configuration = state.configuration || {};
  const sync = syncState(configuration.sync);
  const overview = state.overview || {};
  const board = overview.board || {};
  const facts = el('div', undefined, 'status-row');
  facts.append(statusBadge('Version', displayValue(overview.version)),
    statusBadge('Update channel', displayValue(overview.update_channel)),
    statusBadge('Workspace', displayValue(overview.workspace)),
    statusBadge('Reconciliation', overview.reconciliation || sync.label, 'status-neutral'));
  page.append(el('h2', 'At a glance'), facts,
    el('p', 'Reconciliation is reported as unavailable during this read-only snapshot; refresh does not run reconciliation or an agent.', 'muted'));
  const updateStatus = configuration.update_status || {};
  page.append(el('h3', 'Installed build vs main'), el('div', undefined, 'status-row'));
  const updateFacts = page.lastChild;
  updateFacts.append(statusBadge('Installed', displayValue(updateStatus.installed)),
    statusBadge('origin/main', displayValue(updateStatus.main)),
    statusBadge('Status', displayValue(updateStatus.status), 'status-neutral'));
  const boardFacts = el('div', undefined, 'fact-card');
  for (const [label, value] of [
    ['Board', board.repo ? `${board.repo}${board.project ? ` · project ${board.project}` : ''}` : 'Not configured'],
    ['Pickup', board.repo ? (board.pickup ? 'On' : 'Off') : 'Not configured'],
    ['Automatic sessions', String(board.auto_sessions ?? 'Unknown')],
    ['Paused', board.paused ? 'Yes' : 'No']
  ]) {
    const item = el('span', undefined, 'fact-list');
    item.append(el('span', label), el('strong', value)); boardFacts.append(item);
  }
  page.append(boardFacts, el('h3', 'Scheduled runs'));
  const jobRows = Array.isArray(state.jobs) ? state.jobs : [];
  page.append(table(['Job', 'Schedule', 'Last run · result', 'Next run'], jobRows.map(job => {
    const last = job.last;
    const result = last ? `${last.status}${last.exit_code == null ? '' : ` · exit ${last.exit_code}`}${last.ended ? ` · ${dateText(last.ended)}` : ''}`
      : job.service?.ActiveState === 'active' ? 'Running' : 'Never run';
    return [job.name, job.schedule, result, job.timer?.NextElapseUSecRealtime || '—'];
  })));
  if (!jobRows.length) page.append(el('p', 'No scheduled Storm jobs are configured.', 'muted'));
  page.append(el('h3', 'Live board sessions'));
  const sessions = Array.isArray(state.board_sessions) ? state.board_sessions : [];
  page.append(table(['Tag', 'Mode', 'Status', 'Activity'], sessions.map(session => {
    const status = session.state === 'working'
      ? `Working on #${session.card || '—'}` : session.state === 'rotate' ? `Rotating #${session.card || '—'}` : 'Idle';
    const activity = session.state === 'idle' && typeof session.idle_seconds === 'number'
      ? `Idle since ${dateText(Date.now() / 1000 - session.idle_seconds)}`
      : session.state === 'working' ? `Started ${dateText(Date.now() / 1000 - session.age_seconds)}` : '—';
    return [session.tag, session.kind, status, activity];
  })));
  if (!sessions.length) page.append(el('p', 'No live board sessions.', 'muted'));

  const models = state.models || {};
  const signInByProvider = new Map((models.sign_in?.providers || []).map(entry => [entry.provider, entry]));
  const providerName = provider => ({anthropic: 'Claude', 'openai-codex': 'ChatGPT', openai: 'OpenAI', google: 'Gemini', openrouter: 'OpenRouter'})[provider] || provider;
  const roleRows = Object.entries(models.roles || {}).map(([role, model]) => {
    const providers = models.providers?.[role] || [];
    const signInStatus = providers.map(provider => {
      const entry = signInByProvider.get(provider);
      const status = entry?.status || 'unknown';
      return `${status === 'not signed in' ? '⚠ ' : ''}${providerName(provider)} ${status}`;
    }).join(', ') || '—';
    return [role, model, providers.join(', ') || 'Unknown provider', signInStatus];
  });
  if (models.quota_fallback) {
    const fallbackStatus = models.fallback_active === null
      ? `Unknown · ${models.fallback_reason || 'Codex weekly usage unavailable'}`
      : models.fallback_active ? 'Active' : 'Not active';
    roleRows.push(['Quota fallback', models.quota_fallback,
      `${(models.fallback_providers || []).join(', ') || 'Unknown provider'} · ${fallbackStatus}`, '—']);
  }
  const modelSection = el('section'); modelSection.id = 'config-models';
  modelSection.append(el('h2', 'Models'));
  for (const note of models.notes || []) page.append(el('p', note));
  if (models.sign_in?.error) modelSection.append(el('p', 'Provider sign-in status unavailable from Storm OMP.', 'muted'));
  modelSection.append(table(['Role', 'Model', 'Provider', 'Sign-in'], roleRows));
  page.append(modelSection);

  const limits = el('section'); limits.id = 'config-usage';
  limits.append(el('h2', 'Limits and usage'), el('p', 'Subscription limits reported by OMP. Refreshes are cached for five minutes.', 'muted'));
  limits.append(table(['Provider', 'Window', 'Used', 'Resets', 'Status'], limitRows(state)));
  page.append(limits);

  const allSettings = el('section'); allSettings.id = 'config-settings';
  allSettings.append(el('h2', 'All settings'));
  const rows = Array.isArray(configuration.settings) ? configuration.settings : [];
  const toolbar = el('div', undefined, 'actions');
  const showAll = button(showAllSettings ? 'Show changed only' : 'Show all settings', () => {
    showAllSettings = !showAllSettings;
    renderPage();
  });
  showAll.setAttribute('aria-pressed', String(showAllSettings));
  toolbar.append(showAll); allSettings.append(toolbar);
  settingNodes.length = 0;
  settingGroups.length = 0;
  const groupMap = new Map();
  for (const row of rows) {
    const groupName = settingGroup(row.key);
    let group = groupMap.get(groupName);
    if (!group) {
      const groupNode = el('section', undefined, 'setting-group');
      groupNode.append(el('h3', groupName));
      const wrap = table(['Setting', 'Value', 'Default', 'Source file', 'Changed', 'Derived into', 'In sync'], []);
      wrap.children[0].className = 'setting-table';
      group = {node: groupNode, body: wrap.children[0].children[1], items: []};
      groupMap.set(groupName, group);
      settingGroups.push(group);
      allSettings.append(groupNode);
      groupNode.append(wrap);
    }
    const value = copyable(row.value);
    const defaultValue = copyable(row.default);
    const rowNode = el('tr');
    rowNode.className = 'setting-row';
    const key = String(row.key || '');
    rowNode.setAttribute('data-setting-key', key);
    const keyCell = el('td'); keyCell.append(el('span', settingLabel(key)));
    const valueCell = el('td'); valueCell.append(value);
    const defaultCell = el('td'); defaultCell.append(defaultValue);
    const sourceCell = el('td');
    const source = el('div', undefined, 'setting-source-file');
    source.append(sourceBadge(row));
    source.append(el('small', row.file || (row.source === 'default' ? 'Built-in defaults' : row.source || 'Not reported')));
    sourceCell.append(source);
    const changedCell = el('td', row.changed ? 'Yes' : 'No');
    const derivedCell = el('td', typeof row.derived === 'string' && row.derived ? row.derived : '—');
    const syncCell = el('td');
    const rowSync = syncState(row.in_sync);
    syncCell.append(el('span', rowSync.label, `status-badge ${rowSync.style}`));
    rowNode.append(keyCell, valueCell, defaultCell, sourceCell, changedCell, derivedCell, syncCell);
    group.body.append(rowNode);
    const item = {node: rowNode, key: settingSearch(key), group: groupName, changed: row.changed === true};
    settingNodes.push(item); group.items.push(item);
  }
  settingsEmptyNote = el('p'); allSettings.append(settingsEmptyNote);
  if (Object.keys(configuration.errors || {}).length) {
    allSettings.append(el('h3', 'Configuration notices'), valueNode(configuration.errors));
  }
  page.append(allSettings);
  filterSettings();
}
function commandGroup(command) {
  const name = command.replace(/^strm\s+/, '');
  const root = name.split(/\s+/)[0];
  if (['ai', 'setup', 'doctor', 'update', 'uninstall', 'dash'].includes(root)) return 'Daily';
  return ({config: 'Config', brain: 'Brain', access: 'Access', jobs: 'Jobs', skills: 'Skills', mcp: 'MCP'})[root] || 'Other';
}
function commandsPage(state) {
  const page = section('Commands', 'Public commands grouped like `strm --help`.');
  const groups = new Map();
  for (const row of state.capabilities.commands || []) {
    const group = commandGroup(row.name);
    if (!groups.has(group)) groups.set(group, []);
    groups.get(group).push(row);
  }
  for (const label of ['Daily', 'Config', 'Brain', 'Access', 'Jobs', 'Skills', 'MCP', 'Other']) {
    if (!groups.has(label)) continue;
    const details = el('details', undefined, 'command-group');
    details.append(el('summary', `${label} (${groups.get(label).length})`));
    details.append(table(['Command', 'Description'], groups.get(label).map(row => [
      copyable(row.name, 'Copy command'), row.description
    ])));
    page.append(details);
  }
  return page;
}
function modelsPage(state) {
  const page = section('Models', 'Effective model roles and the configured quota fallback.');
  for (const note of state.models.notes || []) page.append(el('p', note));
  page.append(table(['Role', 'Model'], Object.entries(state.models.roles || {}).map(([role, model]) => [role, copyable(model)])));
  if (state.models.quota_fallback) page.append(el('p', 'Quota fallback'), copyable(state.models.quota_fallback));
  return page;
}
function skillPanel(state) {
  const page = section('Skills and MCP', 'Browse installed skills and registered MCP server definitions.');
  page.append(el('h2', 'Skills'));
  page.append(el('p', 'Storm and saved skills are listed here. Credentials are not displayed.'));
  const filter = el('input'); filter.type = 'search'; filter.placeholder = 'Filter skills'; filter.setAttribute('aria-label', 'Filter skills');
  const results = el('div');
  const listSkills = () => {
    const query = filter.value.toLowerCase();
    const rows = (state.skills.catalog || []).filter(row =>
      `${row.name} ${row.description} ${row.category}`.toLowerCase().includes(query)).map(row => {
      const detail = el('div');
      detail.append(button(row.name, async () => {
        const skill = await request(`/api/skills/${encodeURIComponent(row.name)}`);
        const article = el('div', undefined, 'markdown');
        renderMarkdown(article, skill.skill);
        detail.replaceChildren(el('strong', row.name), article);
      }));
      return [detail, row.source === 'yours' ? 'Yours' : 'Storm', row.description,
        row.category, row.license, copyable(row.path)];
    });
    results.replaceChildren(table(['Skill', 'Source', 'Description', 'Category', 'License', 'File'], rows));
  };
  filter.addEventListener('input', listSkills);
  listSkills(); page.append(filter, results);
  page.append(el('h2', 'MCP servers'));
  page.append(table(['Server', 'Transport', 'Source', 'Definition'], (state.mcp || []).map(row => {
    const definition = {};
    for (const [key, value] of Object.entries(row)) {
      if (!['name', 'transport', 'source'].includes(key)) definition[key] = value;
    }
    return [row.name, row.transport, copyable(row.source), valueNode(definition)];
  })));
  return page;
}
function agentsPage(state) {
  const page = section('Agents', 'Specialist agents and their local tools.');
  page.append(table(['Agent', 'Description', 'Model', 'Tools'], (state.agents || []).map(row => [
    row.name, row.description, row.model, chips(row.tools || [])
  ])));
  page.append(el('h2', 'Agent tools'));
  page.append(table(['Tool', 'Description'], (state.capabilities.tools || []).map(row => [row.name, row.description])));
  return page;
}
function safeHref(raw) {
  if (/^#[\w-]+$/.test(raw)) return raw;
  try {
    const url = new URL(raw, location.href);
    return ['http:', 'https:', 'mailto:'].includes(url.protocol) ? url.href : null;
  } catch { return null; }
}
function inlineMarkdown(parent, value) {
  const pattern = /(`[^`]+`|\[([^\]]+)\]\(([^)]+)\))/g;
  let start = 0;
  for (const match of value.matchAll(pattern)) {
    if (match.index > start) parent.append(document.createTextNode(value.slice(start, match.index)));
    if (match[0][0] === '`') parent.append(el('code', match[0].slice(1, -1)));
    else {
      const href = safeHref(match[3].trim());
      if (href) {
        const link = el('a', match[2]); link.href = href;
        if (/^https?:/.test(href)) { link.target = '_blank'; link.rel = 'noopener noreferrer'; }
        parent.append(link);
      } else parent.append(document.createTextNode(match[2]));
    }
    start = match.index + match[0].length;
  }
  if (start < value.length) parent.append(document.createTextNode(value.slice(start)));
}
function renderMarkdown(target, markdown) {
  target.replaceChildren();
  const lines = String(markdown || '').split(/\r?\n/);
  let paragraph = [];
  let list = null;
  let listTag = null;
  const flushParagraph = () => {
    if (!paragraph.length) return;
    const node = el('p'); inlineMarkdown(node, paragraph.join('\n')); target.append(node); paragraph = [];
  };
  const flushList = () => { if (list) target.append(list); list = null; listTag = null; };
  for (let index = 0; index < lines.length; index++) {
    const line = lines[index];
    if (/^\s*```/.test(line)) {
      flushParagraph(); flushList();
      const codeLines = [];
      while (++index < lines.length && !/^\s*```/.test(lines[index])) codeLines.push(lines[index]);
      const pre = el('pre'), code = el('code', codeLines.join('\n')); pre.append(code); target.append(pre);
      continue;
    }
    if (!line.trim()) { flushParagraph(); flushList(); continue; }
    const heading = /^(#{1,6})\s+(.+)$/.exec(line);
    if (heading) {
      flushParagraph(); flushList();
      const node = el(`h${Math.min(Number(heading[1].length), 4)}`);
      inlineMarkdown(node, heading[2]); target.append(node); continue;
    }
    const item = /^\s*(?:[-*+]\s+|\d+[.)]\s+)(.+)$/.exec(line);
    if (item) {
      flushParagraph();
      const ordered = /^\s*\d/.test(line);
      const tag = ordered ? 'ol' : 'ul';
      if (!list || listTag !== tag) { flushList(); list = el(tag); listTag = tag; }
      const li = el('li'); inlineMarkdown(li, item[1]); list.append(li); continue;
    }
    flushList(); paragraph.push(line);
  }
  flushParagraph(); flushList();
}
function rulesPage(state) {
  const page = section('Rules', 'Workspace instructions and injected policies, rendered as Markdown.');
  const instructions = state.instructions || {};
  for (const [group, files] of Object.entries(instructions)) {
    page.append(el('h2', group === 'workspace' ? 'Workspace files' : 'Injected policies'));
    for (const [name, body] of Object.entries(files || {})) {
      const details = el('details');
      details.append(el('summary', name));
      const markdown = el('div', undefined, 'markdown');
      renderMarkdown(markdown, body);
      details.append(markdown); page.append(details);
    }
  }
  return page;
}
function filesPage() {
  const page = section('Files and paths', 'Storm, OMP and workspace locations. Sizes show allocated disk space.');
  const status = el('p', 'Measuring disk usage…');
  status.setAttribute('role', 'status');
  page.append(status);
  request('/api/files').then(rows => {
    status.replaceWith(table(['Path', 'Purpose', 'Owned by', 'Exists', 'Size'], rows.map(row => [
      copyable(row.path), row.purpose, row.owner, row.exists ? '✓ Yes' : 'No',
      row.size_kib == null ? (row.exists ? 'Unavailable' : '—') : `${row.size_kib.toLocaleString()} KiB`,
    ])));
  }).catch(failure => { status.textContent = `Could not load paths: ${failure.message}`; });
  return page;
}
async function openBrain(panel) {
  const state = await request('/api/brain');
  panel.replaceChildren();
  const checkbox = (labelText, checked) => {
    const label = el('label', labelText + ' '), control = el('input');
    control.type = 'checkbox'; control.checked = checked; label.append(control);
    return {label, control};
  };
  const context = checkbox('Use Brain context in chats', state.trust.context);
  const mirror = checkbox('Mirror future decisions to Git', state.trust.mirror_git);
  const controls = el('div', undefined, 'actions');
  controls.append(context.label, mirror.label, button('Save Brain settings', async () => {
    if (mirror.control.checked && !state.trust.mirror_git &&
        !globalThis.confirm('Append future shareable decisions to the workspace’s Git files? Disabling this later does not erase Git history.')) return;
    await request('/api/brain/trust', {identity: state.identity.join(':'),
      context: String(context.control.checked), mirror_git: String(mirror.control.checked)});
    await openBrain(panel);
  }));
  panel.append(el('p', state.initialized ? `${state.count} workspace records. Claims are not approvals.`
    : 'No Brain notes in this workspace.'), controls);
  if (!state.initialized) return;
  if (state.issues.length) {
    const list = el('ul'); for (const issue of state.issues) list.append(el('li', issue));
    panel.append(el('h3', 'Brain check'), list);
  }
  const markdown = el('div');
  panel.append(button('View public Markdown', async () => {
    const report = await request('/api/brain/markdown');
    renderMarkdown(markdown, report.markdown);
  }), markdown);
  panel.append(table(['Record', 'Scope', 'Claim', 'Status', 'Storage', 'Manage'],
    state.records.map(row => {
      const actions = el('div', undefined, 'actions');
      if (['active', 'open', 'parked'].includes(row.status)) {
        const reason = el('input'); reason.placeholder = 'Reason to close'; reason.setAttribute('aria-label', `Reason to close ${row.id}`);
        const status = picker(`Close status for ${row.id}`, [['closed', 'Closed'], ['done', 'Done']], 'closed');
        const send = async (action, fields) => {
          await request(`/api/brain/${action}`, {identity: state.identity.join(':'), id: row.id, ...fields});
          await openBrain(panel);
        };
        actions.append(reason, status, button('Close record', async () => send('close', {reason: reason.value, status: status.value})));
        const replacement = el('details'); replacement.append(el('summary', 'Replace claim'));
        const fields = {type: picker('Claim type', ['rule', 'decision', 'fact', 'task', 'entity', 'lesson', 'evidence'], row.type)};
        for (const key of ['scope', 'subject', 'text', 'source']) {
          const label = el('label', `${key} `), input = el(key === 'text' ? 'textarea' : 'input');
          input.value = row[key] || ''; label.append(input); replacement.append(label); fields[key] = input;
        }
        replacement.append(fields.type, button('Supersede record', async () =>
          send('supersede', Object.fromEntries(Object.entries(fields).map(([key, control]) => [key, control.value])))));
        actions.append(replacement);
      }
      return [row.id, row.scope, row.text, row.status, row.private ? 'Local' : 'Project', actions];
    })));
}
function brainPage() {
  const page = section('Brain', 'Workspace claims and trust settings. Brain records are not authority.');
  const panel = el('div');
  panel.append(button('Open Brain', async () => openBrain(panel)));
  page.append(panel); return page;
}
function jobsPage(state) {
  const page = section('Jobs', 'Configured scheduled jobs. Run-now queues a single service run.');
  page.append(table(['Job', 'Schedule', 'Mode', 'Workspace', 'State', 'Action'], (state.jobs || []).map(row => {
    const path = `/api/jobs/${encodeURIComponent(row.name)}`;
    const actions = el('div', undefined, 'actions');
    const enabled = ['enabled', 'enabled-runtime'].includes(row.timer?.UnitFileState);
    actions.append(button('Run now', async () => { await request(`${path}/run`, {}); await refresh(); }),
      button(enabled ? 'Pause timer' : 'Enable timer', async () => {
        if (!enabled && !globalThis.confirm(`Enable scheduled execution of ${row.name} (${row.schedule})?`)) return;
        await request(`${path}/schedule`, {paused: String(enabled)}); await refresh();
      }));
    return [copyable(row.name), row.schedule, row.mode, copyable(row.workspace),
      row.last?.status || row.service?.ActiveState || 'Not run', actions];
  })));
  return page;
}
function loadBoard() {
  if (boardPromise) return;
  boardPromise = request('/api/board').then(value => {
    boardValue = value;
  }).catch(failure => {
    boardValue = {error: failure.message};
  }).finally(() => {
    boardPromise = null;
    if (currentPage === 'board') renderPage();
  });
}
function externalLink(label, raw) {
  const href = safeHref(raw || '');
  if (!href || !/^https?:$/.test(new URL(href).protocol)) return null;
  const link = el('a', label);
  link.href = href; link.target = '_blank'; link.rel = 'noopener noreferrer';
  return link;
}
function boardPage() {
  const page = section('Board', 'Private GitHub project work, grouped by its current status.');
  if (!boardValue) {
    page.append(el('p', 'Loading the project board…', 'muted'));
    loadBoard();
    return page;
  }
  if (boardValue.error) {
    page.append(el('p', `Could not load the board: ${boardValue.error}`, 'status-fail'),
      button('Retry', () => { boardValue = null; loadBoard(); }));
    return page;
  }
  if (!boardValue.configured) {
    page.append(el('p', 'No private GitHub project board is configured.', 'muted'));
    return page;
  }
  const projectLink = externalLink(`Open ${boardValue.title || boardValue.repo} project`, boardValue.url);
  if (projectLink) page.append(projectLink);
  const groups = new Map((boardValue.statuses || []).map(status => [status, []]));
  for (const item of boardValue.items || []) {
    const status = groups.has(item.status) ? item.status : 'Other';
    if (!groups.has(status)) groups.set(status, []);
    groups.get(status).push(item);
  }
  for (const [status, items] of groups) {
    const group = el('section', undefined, 'board-status');
    group.append(el('h2', status));
    if (!items.length) group.append(el('p', 'No items.', 'muted'));
    const cards = el('div', undefined, 'role-grid');
    for (const item of items) {
      const card = el('article', undefined, 'role-card');
      const label = item.number ? `${item.kind} #${item.number}: ${item.title}` : `${item.kind}: ${item.title}`;
      const titleLink = externalLink(label, item.url);
      if (titleLink) { const heading = el('h3'); heading.append(titleLink); card.append(heading); }
      else card.append(el('h3', label));
      card.append(el('p', item.assignees?.length ? `Assignees: ${item.assignees.join(', ')}` : 'Unassigned', 'muted'));
      const links = el('div', undefined, 'actions');
      const prLink = externalLink('Pull request', item.pr_url);
      const reportLink = externalLink('Report', item.report_url);
      if (prLink) links.append(prLink);
      if (reportLink) links.append(reportLink);
      if (prLink || reportLink) card.append(links);
      cards.append(card);
    }
    if (items.length) group.append(cards);
    page.append(group);
  }
  return page;
}
function grantForm(google) {
  const details = el('details', undefined, 'grant-form');
  details.append(el('summary', google ? 'Connect Gmail to create drafts' : 'Add an HTTPS credential'));
  const fields = {};
  const field = (key, label, values, initial = '') => {
    const control = Array.isArray(values) ? picker(label, values, initial) : el('input');
    if (!Array.isArray(values)) { control.type = values || 'text'; control.value = initial; }
    if (control.type === 'password') control.autocomplete = 'off';
    const wrapper = el('label', label + ' '); wrapper.append(control); details.append(wrapper);
    fields[key] = control;
  };
  if (google) field('client_file', 'Google Desktop app client file path');
  else {
    field('name', 'Credential name'); field('host', 'HTTPS host[:port]');
    field('method', 'Method', ['GET', 'HEAD', 'POST', 'PUT', 'PATCH', 'DELETE', 'OPTIONS'], 'GET');
    field('path', 'Exact path'); field('path_prefix', 'Path prefix instead of exact path');
    field('header', 'Custom header (blank for Bearer Authorization)');
    field('secret', 'Secret (stored locally in plaintext)', 'password');
    field('check_path', 'Optional documented free GET check path (runs once)');
  }
  field('mode', 'Mode', [['ask', 'Ask'], ['never', 'Never'], ['auto', 'Automatic']], 'ask');
  field('jobs', 'Allowed job names (comma-separated; blank for interactive)');
  field('expires', 'Expiry (optional ISO date)');
  field('cost', 'Cost', [['unknown', 'Unknown'], ['free', 'Free'], ['paid', 'Paid']], 'unknown');
  field('cost_note', 'Cost note'); field('budget', 'Budget note');
  const status = el('div');
  const gmailStatus = async result => {
    if (result.status === 'complete') { await refresh(); return; }
    const children = [el('p', result.error || 'Waiting for Gmail consent.')];
    if (result.url) {
      const link = el('a', 'Open Google consent'); link.href = result.url;
      link.target = '_blank'; link.rel = 'noopener noreferrer'; children.push(link);
    }
    status.replaceChildren(...children);
  };
  const save = button(google ? 'Start Gmail consent' : 'Save credential', async () => {
    const values = Object.fromEntries(Object.entries(fields).map(([key, control]) => [key, control.value]));
    if (!globalThis.confirm(`Save ${values.mode} access for ${google ? 'Gmail drafts only' : `${values.method} ${values.host}${values.path || values.path_prefix}`}?${values.check_path ? ` Run GET ${values.check_path} once?` : ''}`)) return;
    if (fields.secret) fields.secret.value = '';
    if (google) await gmailStatus(await request('/api/access/gmail-setup', values));
    else { await request('/api/access/grants', values); await refresh(); }
  });
  details.append(save, status);
  if (google) details.append(button('Check Gmail setup', async () => gmailStatus(await request('/api/access/gmail-setup'))));
  return details;
}
function approvalsPage(state) {
  const page = section('Approvals', 'Credential rules, pending requests and recent receipts. Approval applies to exactly one request.');
  page.append(grantForm(false), grantForm(true), button('Turn off all grants', async () => {
    if (!globalThis.confirm('Set all existing credentials to Never?')) return;
    await request('/api/access/off', {}); await refresh();
  }));
  page.append(el('h2', 'Access grants'));
  page.append(table(['Credential', 'Host', 'Methods', 'Paths', 'Cost', 'Expiry', 'Last use', 'Callers', 'Controls'],
    (state.access.grants || []).map(row => {
      const path = `/api/access/${encodeURIComponent(row.name)}`;
      const actions = el('div', undefined, 'actions'), mode = picker(`Mode for ${row.name}`,
        [['ask', 'Ask'], ['never', 'Never'], ['auto', 'Automatic']], row.mode);
      actions.append(mode, button('Save mode', async () => {
        if (mode.value === 'auto' && !globalThis.confirm(`Allow ${row.name} to run without one-shot approval?`)) return;
        await request(`${path}/mode`, {mode: mode.value}); await refresh();
      }));
      if ((state.jobs || []).length) {
        const job = picker(`Job for ${row.name}`, state.jobs.map(item => [item.name, item.name]), state.jobs[0].name);
        actions.append(job, button('Allow job', async () => {
          if (!globalThis.confirm(`Allow ${job.value} to use ${row.name}?`)) return;
          await request(`${path}/allow`, {job: job.value}); await refresh();
        }));
      }
      return [row.name, row.host, chips(row.methods || []), chips([...(row.paths || []), ...(row.exact_paths || [])]),
        [row.cost, row.cost_note, row.budget].filter(Boolean).join(' · '), dateText(row.expires_at),
        dateText(row.last_use), chips((row.allowed_jobs || []).map(caller => caller.split('@')[0])), actions];
    })));
  page.append(el('h2', 'Pending and recent approvals'));
  page.append(table(['Requester', 'Credential', 'URL', 'Method', 'Expires', 'Status', 'Action'],
    (state.approvals || []).map(row => {
      const action = el('div', undefined, 'actions'), path = `/api/approvals/${encodeURIComponent(row.id)}`;
      if (row.status === 'pending') {
        action.append(button('Review request', async () => {
          const details = await request(path);
          const grant = state.access.grants.find(item => item.name === details.handle);
          const inspect = el('details');
          inspect.open = true;
          inspect.append(el('summary', 'Inspect one-shot request payload'));
          inspect.append(payloadValue(details.body));
          if (details.body !== undefined) {
            const label = typeof details.body === 'string' ? 'Copy original payload text' : 'Copy structured payload value (serialized)';
            const copy = el('div', undefined, 'copyable');
            copy.append(el('span', label), copyButton(details.body, label));
            inspect.append(copy);
          }
          inspect.append(el('p', 'Structured previews are for readability. A copied object value is reserialized here and may not match the request bytes covered by the payload hash.', 'muted'));
          if (details.body_hash) inspect.append(el('p', 'Payload hash'), copyable(details.body_hash, 'Copy payload hash'));
          action.replaceChildren(el('p', `${details.requester} · ${details.handle} · Cost: ${grant?.cost || 'unknown'}`),
            inspect, button('Approve once', async () => { await request(`${path}/approve`, {}); await refresh(); }),
            button('Deny', async () => { await request(`${path}/deny`, {}); await refresh(); }));
        }), button('Deny', async () => { await request(`${path}/deny`, {}); await refresh(); }));
      }
      return [row.requester, row.handle, row.url, row.method, dateText(row.expires_at), row.status, action];
    })));
  page.append(el('h2', 'Recent receipts'));
  page.append(table(['Time', 'Credential', 'Caller', 'Method', 'Path', 'Status'],
    (state.access.receipts || []).map(row => [dateText(row.at), row.handle, row.caller, row.method, row.path, row.status])));
  return page;
}
function sessionsPage(state) {
  const page = section('Sessions', 'Session metadata only; conversation bodies are never read.');
  const rows = sessionRows(state);
  page.append(table(['Title', 'Session ID', 'Workspace', 'Last activity'], rows.map(row => [
    row.title || '(untitled)', copyable(row.id, 'Copy session ID'), row.workspace, dateText(row.modified)
  ])));
  if (!rows.length) page.append(el('p', 'No recent sessions.'));
  return page;
}
function svgElement(tag, attributes = {}) {
  const node = document.createElementNS('http://www.w3.org/2000/svg', tag);
  for (const [name, value] of Object.entries(attributes)) node.setAttribute(name, String(value));
  return node;
}
function lineChart(rows) {
  const values = rows.map(row => Number(row.cost)).filter(Number.isFinite);
  if (!values.length) return el('p', 'No daily spend recorded.');
  const width = 760, height = 220, left = 52, right = 18, top = 18, bottom = 40;
  const max = Math.max(1, ...values), count = rows.length;
  const points = rows.map((row, index) => {
    const x = count === 1 ? (width + left - right) / 2 : left + index * (width - left - right) / (count - 1);
    const y = top + (height - top - bottom) * (1 - Number(row.cost || 0) / max);
    return {x, y, row};
  });
  const svg = svgElement('svg', {viewBox: `0 0 ${width} ${height}`, role: 'img', 'aria-label': 'Daily spend line chart', class: 'chart'});
  const title = svgElement('title'); title.textContent = 'Spend per day'; svg.append(title);
  svg.append(svgElement('line', {x1: left, y1: height - bottom, x2: width - right, y2: height - bottom, class: 'grid-line'}));
  svg.append(svgElement('polyline', {points: points.map(point => `${point.x},${point.y}`).join(' '), class: 'series'}));
  for (const {x, y, row} of points) {
    const dot = svgElement('circle', {cx: x, cy: y, r: 4, class: 'point'});
    const tooltip = svgElement('title'); tooltip.textContent = `${row.day}: ${money(row.cost)}`; dot.append(tooltip); svg.append(dot);
  }
  const labelIndexes = new Set([0, Math.floor((count - 1) / 2), count - 1]);
  for (const index of labelIndexes) {
    const point = points[index]; if (!point) continue;
    const anchor = count === 1 ? 'middle' : index === 0 ? 'start' : index === count - 1 ? 'end' : 'middle';
    const label = svgElement('text', {x: point.x, y: height - 12, 'text-anchor': anchor});
    label.textContent = String(point.row.day || '').slice(0, 10); svg.append(label);
  }
  return svg;
}
function barChart(titleText, rows, labelFor, valueFor) {
  const chartRows = rows.filter(row => {
    const value = valueFor(row);
    return (typeof value === 'number' && Number.isFinite(value)) || value === null;
  });
  const panel = el('div', undefined, 'chart-panel');
  panel.append(el('h3', titleText));
  if (!chartRows.length) { panel.append(el('p', 'No recorded aggregate for this chart.')); return panel; }
  const numericValues = chartRows.map(valueFor).filter(value => typeof value === 'number' && Number.isFinite(value));
  const width = 850, rowHeight = 34, height = Math.max(48, chartRows.length * rowHeight);
  const max = Math.max(1, ...numericValues);
  const svg = svgElement('svg', {viewBox: `0 0 ${width} ${height}`, role: 'img', 'aria-label': titleText, class: 'chart'});
  chartRows.forEach((row, index) => {
    const y = index * rowHeight + 4, label = String(labelFor(row)), value = valueFor(row);
    const textLabel = svgElement('text', {x: 2, y: y + 18});
    textLabel.textContent = label.length > 38 ? `${label.slice(0, 35)}…` : label;
    const full = svgElement('title'); full.textContent = label; textLabel.append(full); svg.append(textLabel);
    if (typeof value === 'number' && Number.isFinite(value)) {
      const barWidth = Math.max(1, (value / max) * 410);
      svg.append(svgElement('rect', {x: 245, y: y + 4, width: barWidth, height: 17, rx: 2, class: 'bar'}));
    }
    const cost = svgElement('text', {x: 670, y: y + 18});
    cost.textContent = value === null ? 'No recorded data' : money(value);
    svg.append(cost);
  });
  panel.append(svg);
  return panel;
}
function usagePage(state) {
  const usage = state.usage || {};
  const page = section('Usage', 'Totals and model/role costs use rolling windows (7×24h and 30×24h); daily spend is grouped by UTC calendar day. No model attribution is inferred.');
  if (usage.empty || usage.error) page.append(el('p', usage.empty || usage.error));
  const totals = usage.totals || {};
  page.append(table(['Period', 'Spend'], [['Today', money(totals.today)], ['Last 7 days', money(totals.week)], ['Last 30 days', money(totals.month)]]));
  page.append(el('h2', 'Spend by day · UTC'), lineChart(usage.daily || []));
  const modelRows = usage.models || [];
  page.append(barChart('Spend by model', modelRows,
    row => `${row.provider || 'Unknown provider'} · ${row.model || 'Unknown model'}`, row => row.cost));
  const roleStats = usage.roles;
  const roles = Array.isArray(roleStats) ? roleStats : [];
  if (!Array.isArray(roleStats)) page.append(el('p', 'Role spend is unavailable because this stats database has no recorded role-cost column.'));
  if (roles.some(row => row.cost === null)) page.append(el('p', 'Some role costs have no recorded data.'));
  page.append(barChart('Spend by role', roles, row => row.role, row => row.cost));
  return page;
}
function usageGauge(window) {
  const gauge = el('figure', undefined, 'usage-gauge');
  const arc = svgElement('svg', {viewBox: '0 0 120 76', 'aria-hidden': 'true'});
  const track = {d: 'M8 65 A52 52 0 0 1 112 65', pathLength: 100, fill: 'none', 'stroke-width': 8};
  arc.append(svgElement('path', {...track, class: 'usage-track'}));
  const quota = quotaLabels(window.percent);
  const reading = el('div', undefined, 'usage-reading');
  if (quota) {
    arc.append(svgElement('path', {...track, class: 'usage-fill', 'stroke-dasharray': `${Math.min(window.percent, 100)} 100`}));
    reading.append(el('strong', quota.used), el('span', quota.left, 'muted'));
  } else {
    reading.textContent = 'Unknown';
  }
  const label = el('figcaption', window.label);
  label.append(el('small', window.reset ? `Resets ${new Date(window.reset).toLocaleString(undefined, {
    month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit'
  })}` : 'Reset unknown', 'muted'));
  gauge.append(arc, reading, label);
  return gauge;
}

function modelSettingForState(state) {
  return (state.configuration?.settings || []).find(row => row.key === 'models');
}
function modelLabel(selector, catalog) {
  if (typeof selector !== 'string' || !selector) return null;
  const parts = SubscriptionAi.splitEffort(selector);
  const local = (catalog?.local_models || []).find(item => item.selector === parts.selector);
  if (local) return {name: local.name || local.id, providerLabel: 'Local', id: local.id, effort: null};
  const model = (catalog?.models || []).find(item => item.selector === parts.selector);
  const provider = model?.provider || parts.selector.split('/', 1)[0] || 'Unknown';
  const providerLabel = (catalog?.providers || []).find(item => item.provider === provider)?.label || provider;
  const name = model?.name || parts.selector.slice(provider.length + 1) || parts.selector;
  return {name, providerLabel, effort: parts.effort};
}
function modelLine(label, selector, catalog, workspace = false) {
  const row = el('div', undefined, 'main-model-line');
  if (label) row.append(el('span', label, 'main-model-role'));
  const detail = modelLabel(selector, catalog);
  if (!detail) row.append(el('strong', 'Not set'));
  else {
    row.append(el('strong', detail.name));
    row.append(el('span', detail.providerLabel, 'muted'));
    if (detail.id) row.append(el('code', detail.id, 'main-model-id'));
    if (detail.effort) row.append(el('span', `Effort ${detail.effort}`, 'chip'));
  }
  if (workspace) row.append(el('span', 'Workspace', 'status-badge status-neutral'));
  return row;
}
function mainModelCard(state, catalogPromise = request('/api/main-model')) {
  const card = el('section', undefined, 'main-model-card');
  const heading = el('div', undefined, 'main-model-heading');
  heading.append(el('h2', 'Main model'));
  const current = el('div', undefined, 'main-model-current');
  const editor = el('form', undefined, 'main-model-editor');
  editor.hidden = true;
  card.append(heading, current, editor);

  const setting = modelSettingForState(state);
  const roles = SubscriptionAi.mapping(setting?.value);
  const userRoles = SubscriptionAi.mapping(setting?.user_models ?? setting?.editor);
  const workspaceRoles = SubscriptionAi.mapping(setting?.workspace_models ?? setting?.workspace_editor);
  const userDefault = userRoles.default || roles.default;
  const effectiveDefault = roles.default || userDefault;
  const currentBoard = roles.orchestrator || userRoles.orchestrator;
  const renderCurrent = (catalog, proposed = userDefault) => {
    current.replaceChildren();
    if (workspaceRoles.default) {
      current.append(
        modelLine('Chats', proposed || userDefault, catalog),
        modelLine('Workspace', effectiveDefault, catalog, true)
      );
      if (workspaceRoles.orchestrator) {
        current.append(
          modelLine('Board', userRoles.orchestrator || currentBoard, catalog),
          modelLine('Workspace · Board', currentBoard, catalog, true)
        );
      } else if (currentBoard && currentBoard !== proposed) {
        current.append(modelLine('Board', currentBoard, catalog));
      }
      return;
    }
    if (currentBoard && currentBoard !== proposed) {
      current.append(modelLine('Chats', proposed, catalog), modelLine('Board', currentBoard, catalog));
    } else {
      current.append(modelLine('', proposed, catalog));
    }
    if (workspaceRoles.orchestrator) {
      current.append(modelLine('Workspace · Board', currentBoard, catalog, true));
    }
  };
  renderCurrent(null);

  let modelSelect;
  let effortSelect;
  let providersNote;
  let availableModels = [];
  let catalogData = null;
  let saveError;
  const updateProviderNote = () => {
    if (!providersNote) return;
    const choice = state.configuration?.settings?.find(row => row.key === 'providers')?.value || 'both';
    providersNote.replaceChildren();
    if (modelSelect.value.startsWith('llama.cpp/') && ['both', 'claude', 'openai'].includes(choice)) {
      providersNote.append(el('span', `Providers: ${choice} → custom`, 'main-model-provider-change'));
    }
  };
  const change = button('Change', () => {
    editor.hidden = false;
    change.hidden = true;
    modelSelect?.focus();
  });
  change.disabled = true;
  const cancel = button('Cancel', () => {
    editor.hidden = true;
    change.hidden = Boolean(setting?.locked || setting?.editor === undefined);
    change.focus();
  });
  editor.append(cancel);
  const save = button('Save', async () => {
    if (!modelSelect?.value) return;
    const selector = modelSelect.value + (effortSelect && !effortSelect.hidden && effortSelect.value
      ? `:${effortSelect.value}` : '');
    const controls = [...editor.querySelectorAll('button, select')];
    const disabled = controls.map(control => control.disabled);
    controls.forEach(control => { control.disabled = true; });
    save.textContent = 'Saving…';
    saveError.textContent = '';
    try {
      await request('/api/main-model', {selector});
      await refresh();
    } catch (failure) {
      saveError.textContent = failure.message;
      save.textContent = 'Save';
      controls.forEach((control, index) => { control.disabled = disabled[index]; });
    }
  });
  const actions = el('div', undefined, 'actions');
  actions.append(change);
  heading.append(actions);
  editor.addEventListener('submit', event => { event.preventDefault(); save.click(); });

  catalogPromise.then(data => {
    if (!card.isConnected) return;
    catalogData = data;
    if (data.error) {
      current.append(el('p', data.error, 'native-inline-error'));
      return;
    }
    const currentSelectors = [userDefault, effectiveDefault, currentBoard, workspaceRoles.default, workspaceRoles.orchestrator];
    const available = SubscriptionAi.options(data, currentSelectors);
    availableModels = available.subscription.concat(available.local);
    modelSelect = el('select');
    modelSelect.setAttribute('aria-label', 'Model');
    for (const [group, rows] of [['Subscription', available.subscription], ['Local', available.local]]) {
      if (!rows.length) continue;
      const optgroup = el('optgroup');
      optgroup.label = group;
      for (const model of rows) {
        const secondary = model.id || model.selector;
        const option = el('option', `${model.name} · ${secondary}`);
        option.value = model.selector;
        optgroup.append(option);
      }
      modelSelect.append(optgroup);
    }
    if (!modelSelect.options.length) {
      current.append(el('p', data.catalog_error || 'No available models', 'muted'));
      return;
    }
    if (data.catalog_error) current.append(el('p', data.catalog_error, 'native-inline-error'));
    const currentParts = SubscriptionAi.splitEffort(userDefault || '');
    modelSelect.value = availableModels.some(row => row.selector === currentParts.selector)
      ? currentParts.selector : modelSelect.options[0].value;
    const effortLabel = el('label', 'Effort');
    effortSelect = el('select');
    effortSelect.setAttribute('aria-label', 'Effort');
    providersNote = el('div', undefined, 'main-model-provider-note');
    saveError = el('p', '', 'native-inline-error');
    saveError.setAttribute('role', 'alert');
    const preview = () => {
      const effort = effortSelect && !effortSelect.hidden && effortSelect.value;
      const selector = modelSelect.value + (effort ? `:${effort}` : '');
      renderCurrent(catalogData, selector);
    };
    const syncEfforts = () => {
      const model = availableModels.find(row => row.selector === modelSelect.value);
      effortSelect.replaceChildren();
      for (const level of model?.efforts || []) {
        const option = el('option', level);
        option.value = level;
        effortSelect.append(option);
      }
      effortSelect.hidden = !(model?.efforts?.length);
      effortLabel.hidden = effortSelect.hidden;
      if (!effortSelect.hidden) {
        const defaultOption = el('option', 'Default');
        defaultOption.value = '';
        effortSelect.prepend(defaultOption);
        const initial = modelSelect.value === currentParts.selector && model?.efforts.includes(currentParts.effort)
          ? currentParts.effort : '';
        effortSelect.value = initial || '';
      }
      updateProviderNote();
      preview();
    };
    syncEfforts();
    modelSelect.addEventListener('change', syncEfforts);
    effortSelect.addEventListener('change', preview);
    effortLabel.append(effortSelect);
    const controls = el('div', undefined, 'main-model-controls');
    controls.append(modelSelect, effortLabel, providersNote);
    editor.prepend(controls, saveError, save);
    change.disabled = Boolean(setting?.locked || setting?.editor === undefined);
    change.disabled ||= !modelSelect.options.length;
  }).catch(failure => {
    if (card.isConnected) current.append(el('p', failure.message, 'native-inline-error'));
  });
  return card;
}

const localAiSamples = [];
let localAiRequest = false;
const localAiNumber = new Intl.NumberFormat('en-US', {maximumFractionDigits: 1});
const localAiCount = new Intl.NumberFormat('en-US');
function localAiStateLabel(server) {
  return LocalAiMath.stateLabel(server.state, server.writing);
}

function localAiRunsOn(value) {
  return ({gpu: 'Graphics card', cpu: 'Processor', both: 'Both'})[value] || '-';
}

function localAiPage(state) {
  const page = section('Local AI');
  page.append(mainModelCard(state));
  const status = el('p', 'Loading local servers…', 'muted');
  const summary = el('div', undefined, 'local-ai-summary');
  const rows = el('div');
  const chart = el('div');
  let serverWrap = null;
  let rowNodes = new Map();
  let rowNames = [];
  page.append(status, summary, rows, chart);
  const poll = async () => {
    if (!page.isConnected || currentPage !== 'local-ai') return;
    if (document.visibilityState === 'visible' && !localAiRequest) {
      localAiRequest = true;
      try {
        const data = await request('/api/local-ai', {});
        if (!page.isConnected || currentPage !== 'local-ai') return;
        if (data.error) {
          summary.replaceChildren();
          rows.replaceChildren();
          chart.replaceChildren();
          throw new Error(data.error);
        }
        const servers = Array.isArray(data.servers) ? data.servers : [];
        const previousSample = LocalAiMath.recentSample(localAiSamples.at(-1), Date.now());
        const elapsed = previousSample ? (Date.now() - previousSample.at) / 1000 : 1;
        const rates = servers.map(server => {
          const previous = previousSample?.servers.find(old => old.name === server.name);
          const rate = LocalAiMath.writingRate(
            previous?.writing,
            server.writing,
            elapsed,
            previous?.tokens_written,
            server.tokens_written
          );
          const liveTokens = LocalAiMath.totalTokens(server.tokens_written, server.writing);
          const state = localAiStateLabel(server);
          return {
            ...server,
            rate,
            liveTokens,
            stateLabel: state,
            speed: rate !== null ? `${localAiNumber.format(rate)} tokens/s`
              : server.state !== 'running' || server.writing_average == null
                ? '-' : `${localAiNumber.format(server.writing_average)} tokens/s average`
          };
        });
        const now = Date.now();
        const computer = data.computer || {};
        const cpu = computer.cpu || {};
        const oldCpu = previousSample?.computer?.cpu;
        const cpuPercent = oldCpu && cpu.busy >= oldCpu.busy && cpu.total > oldCpu.total
          ? Math.round((cpu.busy - oldCpu.busy) / (cpu.total - oldCpu.total) * 100) : null;
        localAiSamples.push({at: now, servers: rates, computer});
        if (localAiSamples.length > 120) localAiSamples.shift();
        status.className = 'muted';
        status.textContent = '';
        renderLocalAiSummary(summary, computer, cpuPercent);
        renderLocalAiServers(rows, rates, state => {
          serverWrap = state.wrap; rowNodes = state.rows; rowNames = state.names;
        }, {serverWrap, rowNodes, rowNames});
        chart.replaceChildren(localAiChart(localAiSamples));
      } catch (failure) {
        if (page.isConnected) { status.className = 'native-inline-error'; status.textContent = failure.message; }
      } finally { localAiRequest = false; }
    }
    if (page.isConnected && currentPage === 'local-ai') setTimeout(poll, 2000);
  };
  queueMicrotask(poll);
  return page;
}
function renderLocalAiSummary(summary, computer, cpuPercent) {
  const gauges = [];
  const gib = value => `${localAiNumber.format(LocalAiMath.bytesToGb(value))}`;
  const add = (label, value, total, reading) => {
    if (!Number.isFinite(value) || !Number.isFinite(total) || total <= 0) return;
    gauges.push(localAiGauge(label, reading, value, total));
  };
  if (Number.isFinite(computer.graphics_memory_used) && Number.isFinite(computer.graphics_memory_total)) {
    add('Graphics memory', computer.graphics_memory_used, computer.graphics_memory_total,
      `${gib(computer.graphics_memory_used)} / ${gib(computer.graphics_memory_total)} GB`);
  }
  if (Number.isFinite(computer.graphics_busy_percent)) {
    add('Graphics card load', computer.graphics_busy_percent, 100, `${localAiNumber.format(computer.graphics_busy_percent)}%`);
  }
  const mem = computer.memory || {};
  if (Number.isFinite(mem.available) && Number.isFinite(mem.total)) {
    const used = Math.max(0, mem.total - mem.available);
    add('Memory', used, mem.total, `${gib(used)} / ${gib(mem.total)} GB`);
  }
  if (Number.isFinite(mem.swap_used) && Number.isFinite(mem.swap_total) && mem.swap_total > 0) {
    add('Swap', mem.swap_used, mem.swap_total, `${gib(mem.swap_used)} / ${gib(mem.swap_total)} GB`);
  }
  if (Number.isFinite(cpuPercent)) add('Processor load', cpuPercent, 100, `${cpuPercent}%`);
  summary.replaceChildren(...gauges);
}
function localAiServerCells(server) {
  const badgeClass = server.stateLabel === 'Writing' ? 'status-pass'
    : ['Not running', 'Failed'].includes(server.stateLabel) ? 'status-fail' : 'status-neutral';
  const name = el('div', undefined, 'local-ai-server-name');
  name.append(el('strong', server.name), copyable(String(server.url || '').slice(0, 256), 'Copy server address'));
  return [
    {key: `${server.name}|${server.url}`, node: name},
    {key: server.model || '-', text: server.model || '-'},
    {key: server.runs_on, text: localAiRunsOn(server.runs_on)},
    {key: `state:${server.stateLabel}`, node: el('span', server.stateLabel, `status-badge ${badgeClass}`)},
    {key: `writing:${server.speed}`, text: server.speed},
    {key: `reading:${server.reading_speed}`, text: server.reading_speed == null ? '-' : `${localAiNumber.format(server.reading_speed)} tokens/s`},
    {key: `context:${server.context}`, text: server.context == null ? '-' : `${Math.round(server.context / 1024)}K`},
    {key: `tokens:${server.liveTokens}`, text: server.liveTokens == null ? '-' : localAiCount.format(server.liveTokens)}
  ];
}
function renderLocalAiServers(container, rates, update, previous) {
  const headers = ['Name', 'Model', 'Runs on', 'State', 'Writing', 'Reading', 'Context', 'Tokens written'];
  const names = rates.map(server => server.name);
  const unchanged = previous.wrap && names.length === previous.names.length && names.every((name, i) => name === previous.names[i]);
  if (!rates.length) {
    const setting = [
      'local_ai:',
      '  - {name: Local, url: "http://127.0.0.1:8080", runs_on: gpu}',
      '  - {name: Routed, url: "http://127.0.0.1:8080", runs_on: gpu, model: main}'
    ].join('\n');
    const empty = el('section', undefined, 'local-ai-empty');
    empty.append(el('h2', 'No local models'), copyable(setting, 'Copy local AI settings'));
    container.replaceChildren(empty);
    update({wrap: null, rows: new Map(), names: []});
    return;
  }
  if (!unchanged) {
    const wrap = table(headers, [], 'local-ai-table');
    const body = wrap.querySelector('tbody');
    const rows = new Map();
    for (const server of rates) {
      const row = el('tr');
      for (const label of headers) {
        const cell = el('td');
        cell.dataset.label = label;
        row.append(cell);
      }
      body.append(row);
      rows.set(server.name, row);
    }
    container.replaceChildren(wrap);
    previous = {wrap, rows, names};
  }
  const body = previous.wrap.querySelector('tbody');
  for (const server of rates) {
    const row = previous.rows.get(server.name);
    const descriptors = localAiServerCells(server);
    descriptors.forEach((descriptor, index) => {
      const cell = row.cells[index];
      if (cell.dataset.value === descriptor.key) return;
      cell.dataset.value = descriptor.key;
      cell.replaceChildren(descriptor.node || el('span', descriptor.text));
    });
  }
  update({wrap: previous.wrap, rows: previous.rows, names});
}
function localAiGauge(label, reading, value, total) {
  const figure = el('figure', undefined, 'local-ai-gauge');
  const meter = el('meter');
  meter.min = 0; meter.max = total;
  meter.value = Math.min(total, value);
  meter.setAttribute('aria-label', label);
  meter.setAttribute('aria-valuetext', reading);
  figure.append(meter, el('strong', reading), el('figcaption', label));
  return figure;
}
function localAiChart(samples) {
  const panel = el('section', undefined, 'chart-panel');
  panel.append(el('h2', 'Writing speed'), el('p', 'Tokens per second', 'muted'));
  const model = LocalAiMath.chart(samples);
  if (!model.series.length) return panel;
  if (!model.hasValues) { panel.append(el('p', 'No speed samples yet.', 'muted')); return panel; }
  const max = model.maximum;
  const width = 760, height = 250, left = 130, right = 14, top = 16, bottom = 36;
  const svg = svgElement('svg', {viewBox: `0 0 ${width} ${height}`, role: 'img', 'aria-label': 'Local model writing speed over time in tokens per second', class: 'chart'});
  const title = svgElement('title'); title.textContent = 'Local model writing speed'; svg.append(title);
  const plotHeight = height - top - bottom, plotWidth = width - left - right;
  for (const tick of [0, model.midpoint, max]) {
    const y = top + plotHeight * (1 - tick / max);
    svg.append(svgElement('line', {x1: left, y1: y, x2: width - right, y2: y, class: 'grid-line'}));
    const label = svgElement('text', {x: left - 8, y: y + 4, 'text-anchor': 'end', class: 'local-ai-axis'});
    label.textContent = `${localAiNumber.format(tick)} tokens/s`; svg.append(label);
  }
  model.series.forEach(({name, points, current}, seriesIndex) => {
    let segment = [];
    const x = at => left + (model.spanMilliseconds > 0
      ? (at - model.startAt) * plotWidth / model.spanMilliseconds : plotWidth);
    const draw = () => {
      if (!segment.length) return;
      const coordinates = segment.map(({rate, at}) => `${x(at)},${top + plotHeight * (1 - rate / max)}`);
      if (coordinates.length === 1) {
        svg.append(svgElement('circle', {cx: coordinates[0].split(',')[0], cy: coordinates[0].split(',')[1], r: 3.5, class: `local-ai-line local-ai-line-${seriesIndex % 4}`}));
      } else {
        svg.append(svgElement('polyline', {points: coordinates.join(' '), class: `local-ai-line local-ai-line-${seriesIndex % 4}`}));
      }
      segment = [];
    };
    points.forEach(({rate, at}) => {
      if (Number.isFinite(rate)) segment.push({rate, at});
      else draw();
    });
    draw();
    const legend = el('span', `${name.slice(0, 40)} · ${Number.isFinite(current) ? `${localAiNumber.format(current)} tokens/s` : '-'}`, `local-ai-legend local-ai-legend-${seriesIndex % 4}`);
    panel.append(legend);
  });
  const span = model.spanSeconds < 60 ? `${Math.max(1, Math.round(model.spanSeconds))} sec ago`
    : model.spanSeconds < 3600 ? `${Math.round(model.spanSeconds / 60)} min ago` : `${Math.round(model.spanSeconds / 3600)} hr ago`;
  const start = svgElement('text', {x: left, y: height - 8, 'text-anchor': 'start', class: 'local-ai-axis'});
  start.textContent = span;
  const end = svgElement('text', {x: width - right, y: height - 8, 'text-anchor': 'end', class: 'local-ai-axis'});
  end.textContent = 'now';
  svg.append(start, end);
  panel.append(svg);
  return panel;
}

let usageRequest;
function nativeUsage(state, overview = false) {
  const page = section('Overview');
  if (overview) {
    const preferences = Object.fromEntries((state.configuration?.settings || []).map(row => [row.key, row.value]));
    const strip = el('div', undefined, 'overview-strip');
    const board = el('div');
    const repo = preferences['board.repo'];
    board.append(el('h2', 'Board'), el('strong', state.configuration?.error ? 'Unavailable' : repo || 'Disconnected'));
    page.append(automationPanel(false));
    const updates = el('div');
    const status = el('output', 'Not checked', 'badge');
    const action = button('Check for update', async () => {
      status.textContent = 'Checking…';
      try {
        const result = await request('/api/update-check', {});
        status.textContent = result.status || result.error;
      } catch (failure) { status.textContent = failure.message; }
    });
    const controls = el('div', undefined, 'actions');
    controls.append(action, el('code', 'strm update --check'));
    updates.append(el('h2', 'Updates'), status, controls);
    strip.append(board, updates);
    page.append(strip, el('h2', 'Usage'));
  }
  const limits = el('div', 'Loading usage…', 'usage-overview');
  page.append(limits);
  usageRequest ??= request('/api/usage', {});
  usageRequest.then(data => {
    limits.replaceChildren();
    if (!data.providers?.length) limits.textContent = data.error || 'No signed-in providers';
    const grouped = new Map();
    for (const account of data.providers || []) {
      const rows = grouped.get(account.provider) || [];
      rows.push(account);
      grouped.set(account.provider, rows);
    }
    for (const [provider, accounts] of grouped) {
      const row = el('section', undefined, 'usage-overview-provider');
      row.append(el('strong', provider));
      const readings = el('div', undefined, 'usage-overview-windows');
      for (const account of accounts) {
        for (const window of account.windows || []) readings.append(usageGauge(window));
      }
      if (!readings.childNodes.length) readings.append(el('span', 'Limits unavailable', 'muted'));
      row.append(readings);
      limits.append(row);
    }
  }).catch(failure => { limits.textContent = failure.message; });
  return page;
}

function nativeAgents() {
  const page = section('Agents');
  const form = el('form', undefined, 'actions');
  const number = el('input');
  number.type = 'number';
  number.min = '1';
  number.max = '4294967295';
  number.placeholder = 'Card number';
  number.setAttribute('aria-label', number.placeholder);
  const submit = el('button', 'View settings');
  const command = el('code');
  const tree = el('div', undefined, 'agent-tree');
  tree.setAttribute('aria-live', 'polite');
  const preview = () => {
    command.textContent = number.value ? `strm board lint ${number.value}` : 'strm config';
  };
  number.addEventListener('input', preview);
  preview();
  form.append(number, submit, command, el('code', 'strm models'));
  page.append(form, tree);
  async function load() {
    const card = number.value ? String(Number(number.value)) : '';
    submit.disabled = true;
    tree.textContent = 'Loading roles…';
    try {
      const data = await request('/api/agents', card ? {card} : {});
      if (data.error) { tree.textContent = data.error; return; }
      tree.replaceChildren(el('h2', card ? `Card #${card}` : 'Workspace'));
      for (const {role, source, choices} of data.roles) {
        const row = el('section', undefined, 'agent-role');
        row.append(el('h3', role), el('span', source, 'badge'));
        const list = el('div');
        if (!choices.length) list.append(el('span', 'Model unavailable', 'muted'));
        for (const {model, effort, status} of choices) {
          const item = el('div', undefined, 'agent-choice');
          item.append(el('strong', model), el('span', `Effort · ${effort}`, 'muted'), el('span', status, 'agent-status'));
          list.append(item);
        }
        row.append(list);
        tree.append(row);
      }
      if (!data.enabled) tree.append(el('p', 'Agents disabled by card'));
    } catch (failure) { tree.textContent = failure.message; }
    finally { submit.disabled = false; }
  }
  form.addEventListener('submit', event => { event.preventDefault(); load(); });
  load();
  return page;
}

function nativeSkills() {
  const page = section('Skills');
  const list = el('div', 'Loading skills…', 'skill-inventory');
  page.append(el('code', 'strm skills --json'), list);
  request('/api/skills', {}).then(data => {
    list.replaceChildren();
    if (data.incomplete) list.append(el('p', 'Some skill files could not be read.', 'native-inline-error'));
    else if (!data.skills?.length) list.textContent = data.error || 'No installed skills';
    for (const {name, version, source, loaded} of data.skills || []) {
      const row = el('section', undefined, 'skill-entry');
      row.append(el('strong', name), el('span', version || 'Unversioned', 'badge'),
        el('span', source), el('span', `Loaded from · ${loaded}`, 'muted'));
      list.append(row);
    }
  }).catch(failure => { list.textContent = failure.message; });
  return page;
}

function automationPanel(full) {
  const panel = el('section', undefined, 'automation');
  const heading = el('div', undefined, 'automation-heading');
  const title = el('h2', pickupLabel);
  const control = el('div');
  const updated = el('small', 'Checking…');
  const link = el('a', 'Automatic sessions ›');
  link.href = '#automation';
  heading.append(title, control, updated);
  if (!full) heading.append(link);
  const facts = el('div', undefined, 'automation-facts');
  const issue = el('div', undefined, 'automation-issue');
  const result = el('div', undefined, 'automation-result');
  const pick = el('div', undefined, 'automation-result');
  const receipt = el('div', undefined, 'actions');
  receipt.setAttribute('role', 'status');
  const checks = el('details');
  const decisions = el('div');
  checks.append(el('summary', 'Check history'), decisions);
  const topics = el('div', undefined, 'session-timeline');
  panel.append(heading, result, pick, facts, issue, receipt);
  if (full) panel.append(checks, el('h2', 'Auto sessions'), topics);
  let historyKey;
  let saving = false;
  let previous;
  let revision = 0;
  const change = async on => {
    saving = true;
    revision++;
    try {
      const value = String(!on);
      await request('/api/config', {key: pickupKey, value, scope: 'user'});
      savedCommand = configCommand(pickupKey, value, 'user');
      receipt.replaceChildren(el('strong', 'What this did'), el('span', `Pickup ${on ? 'on' : 'off'}`), el('code', savedCommand));
      await load();
      control.querySelector('button')?.focus({preventScroll: true});
      currentState = await request('/api/state');
    } catch (failure) {
      receipt.replaceChildren(el('strong', failure.message, 'native-inline-error'));
    } finally { saving = false; }
  };
  const load = async () => {
    const requested = ++revision;
    const data = await request('/api/automation', {});
    if (!panel.isConnected || revision !== requested) return;
    const {pickup, checking, busy, last, timer, next, outcome, action, problem, session, recent, now} = data;
    updated.textContent = `Updated ${new Date(now).toLocaleTimeString()}`;
    if (previous?.pickup !== pickup) {
      control.replaceChildren(pickup == null ? el('span', 'Unknown') : switchButton(pickupLabel, pickup, change));
    }
    const running = session?.live;
    const activity = running ? `Running · ${session.label}` :
      busy ? 'Pickup busy' : checking ? 'Checking board' : busy == null ? 'Unknown' : 'Idle';
    const due = next && next * 1000 <= now;
    const when = pickup === false ? 'Pickup off' : pickup == null ? 'Unknown' :
      checking ? 'After current run' :
      !next ? ['Unavailable', 'Unverified'].includes(timer) ? 'Unknown' : 'Not scheduled' :
      due ? now - next * 1000 > 60000 ? 'Overdue' : 'Due now' : dateText(next);
    facts.replaceChildren();
    for (const [label, value] of [['Worker', activity], ['Timer', timer], ['Next check', when]]) {
      const fact = el('div');
      fact.append(el('small', label), el('strong', value));
      facts.append(fact);
    }
    if (!previous || previous.problem !== problem || previous.action !== action) {
      issue.replaceChildren();
      if (problem) issue.append(el('strong', problem), el('code', action), copyButton(action, 'Copy diagnostic command'));
    }
    result.replaceChildren();
    result.append(el('span', `Last check · ${last ? dateText(last) : 'Not reported'}`, 'muted'),
      el('strong', outcome || (last ? 'Result unavailable' : '')));
    pick.replaceChildren();
    if (data.lastPick) pick.append(el('span', `Last pick · ${dateText(data.lastPick[0])}`, 'muted'), el('strong', data.lastPick[1]));
    if (full) {
      if (!previous || JSON.stringify(previous.recent) !== JSON.stringify(recent)) {
        decisions.replaceChildren(recent.length ? table(['Time', 'Decision'], recent.map(([t, text]) => [dateText(t), text])) :
          el('span', 'No recorded checks', 'muted'));
      }
      const key = JSON.stringify([last, outcome, session, busy, data.incomplete]);
      if (key !== historyKey) {
        const history = await request('/api/auto-history', {});
        if (!panel.isConnected || revision !== requested) return;
        const open = new Set([...topics.querySelectorAll('details[open]')].map(row => row.dataset.topic));
        const focused = document.activeElement?.closest('details')?.dataset.topic;
        topics.replaceChildren();
        if (history.incomplete) topics.append(el('p', 'Some auto sessions could not be read.', 'native-inline-error'));
        else if (!history.sessions.length) topics.textContent = 'No auto sessions';
        for (const topic of history.sessions) {
          const row = autoTopic(topic);
          row.open = open.has(topic.label);
          topics.append(row);
          if (focused === topic.label) row.querySelector('summary').focus({preventScroll: true});
        }
        historyKey = key;
      }
    }
    previous = data;
  };
  const poll = async () => {
    try {
      if (!saving && (!previous || !document.hidden)) await load();
    } catch (failure) {
      updated.textContent = `Status unavailable · ${failure.message}`;
      previous = null;
      historyKey = undefined;
      for (const node of [control, facts, result, pick, topics, decisions, issue]) node.replaceChildren();
    }
    if (panel.isConnected) setTimeout(() => { if (panel.isConnected) poll(); }, 10000);
  };
  poll();
  return panel;
}
function nativeAutomation() {
  const page = section('Automation');
  page.append(automationPanel(true));
  return page;
}

function autoTopic({label, repo, card, model, live, count, end, result, recent}) {
  const row = el('details', undefined, 'session-entry');
  row.dataset.topic = label;
  const summary = el('summary');
  summary.append(el('strong', label), el('span', live ? 'Running' : result, 'badge'),
    el('span', end ? `Started ${dateText(end / 1000)}` : 'Time unknown'), el('span', `${count} ${count === 1 ? 'run' : 'runs'}`),
    el('span', model || 'Model unknown', 'muted'));
  const runs = el('ul');
  for (const [started, state] of recent) runs.append(el('li', `${started ? dateText(started) : 'Time unknown'} · ${state}`));
  row.append(summary, el('strong', 'Recent runs'), runs);
  if (repo) row.append(externalLink(`Open #${card} on GitHub`, `https://github.com/${repo}/issues/${card}`));
  return row;
}

function nativeSessions() {
  const page = section('Sessions');
  const list = el('div', 'Loading sessions…', 'session-timeline');
  const link = el('a', 'Automation status and history ›');
  link.href = '#automation';
  page.append(link, list);
  request('/api/sessions', {}).then(data => renderTimeline(list, data))
    .catch(failure => { list.textContent = failure.message; });
  return page;
}
function subscriptionAiPage(state) {
  const page = section('Subscription AI');
  const catalogPromise = request('/api/main-model');
  page.append(mainModelCard(state, catalogPromise));
  const accounts = el('div', 'Loading usage…', 'subscription-accounts');
  page.append(accounts);
  const modelSetting = modelSettingForState(state);
  const roles = SubscriptionAi.mapping(modelSetting?.value);
  request('/api/usage', {}).then(async data => {
    accounts.replaceChildren();
    if (data.error) {
      accounts.append(el('p', data.error, 'native-inline-error'));
      return;
    }
    if (!data.providers?.length) {
      const empty = el('section', undefined, 'subscription-account');
      const signIn = el('div', undefined, 'actions');
      signIn.append(el('h3', 'No signed-in providers'));
      const command = 'strm setup';
      signIn.append(el('code', command), copyButton(command, 'Copy sign-in command'));
      empty.append(signIn);
      accounts.append(empty);
      return;
    }
    const catalog = await catalogPromise.catch(() => null);
    const labelFor = provider => (catalog?.providers || []).find(row => row.provider === provider)?.label
      || provider.replace(/[-_]/g, ' ');
    for (const account of data.providers) {
      const panel = el('section', undefined, 'subscription-account');
      const provider = account.provider || 'Unknown provider';
      const expired = account.sign_in === 'expired';
      const header = el('div', undefined, 'subscription-account-heading');
      header.append(el('h3', labelFor(provider)));
      header.append(el('span', expired ? 'Sign-in expired' : 'Signed in',
        `status-badge ${expired ? 'status-fail' : 'status-pass'}`));
      panel.append(header);
      panel.append(el('div', account.plan || 'Plan unavailable', 'subscription-plan'));
      const windowGrid = el('div', undefined, 'usage-windows');
      for (const window of account.windows || []) windowGrid.append(usageGauge(window));
      if (!account.windows?.length) windowGrid.append(el('span', 'Limits unavailable', 'muted'));
      panel.append(windowGrid);
      const rolesUsing = SubscriptionAi.rolesForProvider(roles, provider);
      const roleRow = el('div', undefined, 'subscription-roles');
      roleRow.append(el('span', 'Roles', 'muted'), chips(rolesUsing));
      panel.append(roleRow);
      if (expired) {
        const command = 'strm setup';
        const signIn = el('div', undefined, 'actions');
        signIn.append(el('code', command), copyButton(command, 'Copy sign-in command'));
        panel.append(signIn);
      }
      accounts.append(panel);
    }
  }).catch(failure => { accounts.replaceChildren(el('p', failure.message, 'native-inline-error')); });
  return page;
}

function renderTimeline(list, {sessions, now, incomplete}) {
    list.replaceChildren();
    if (incomplete) list.append(el('p', 'Some auto sessions could not be read.', 'native-inline-error'));
    else if (!sessions.length) list.textContent = 'No sessions';
    const time = stamp => new Date(stamp).toLocaleString(undefined, {
      month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit'
    });
    const bounds = sessions.reduce(([min, max], row) => [
      Math.min(min, row.start ?? row.end ?? now), Math.max(max, row.live ? now : row.end ?? 0)
    ], [now, 0]);
    const [min, max] = bounds;
    if (max > min) {
      const axis = el('div', undefined, 'session-axis muted');
      axis.append(el('span', time(min)), el('span', time(max)));
      list.append(axis);
    }
    for (const session of sessions) {
      if (session.kind === 'Auto') { list.append(autoTopic(session)); continue; }
      const {kind, live, model, start, end, steps, resume} = session;
      const row = el('details', undefined, 'session-entry');
      const summary = el('summary');
      const status = live == null ? 'Unknown' : live ? 'Live' : 'Finished';
      summary.append(el('strong', kind), el('span', status, 'badge'), el('span', model || 'Model unknown'));
      const until = live ? now : end;
      const known = start != null && until != null && until >= start;
      const minutes = Math.round((until - start) / 60000);
      summary.append(el('span', !known ? 'Duration unknown' : minutes < 1 ? '<1 min' :
        minutes >= 60 ? `${Math.floor(minutes / 60)} h ${minutes % 60} min` : `${minutes} min`));
      summary.append(el('span', steps.at(-1) || 'Step unknown', 'muted'));
      if (known && max > min) {
        const x = t => 1000 * (t - min) / (max - min);
        const bar = svgElement('svg', {viewBox: '0 0 1000 6', preserveAspectRatio: 'none', 'aria-hidden': 'true'});
        bar.append(svgElement('rect', {x: x(start), y: 0, width: Math.max(2, x(until) - x(start)), height: 6, class: live ? 'session-live' : 'session-finished'}));
        summary.append(bar);
      }
      const activity = el('ol');
      for (const step of steps) activity.append(el('li', step));
      const actions = el('div', undefined, 'actions');
      const command = resume ? `strm ai --resume ${resume}` : 'strm ai';
      const label = resume ? 'Continue' : 'Session menu';
      actions.append(el('span', label), el('code', command), copyButton(command, 'Copy session command'));
      row.append(summary, el('strong', 'Recent steps · read-only'));
      if (known) row.append(el('p', `${time(start)} – ${time(until)}`));
      row.append(activity);
      row.append(actions);
      list.append(row);
    }
}

function updatesPage(state) {
  const page = section('Updates');
  const rows = (state.configuration?.settings || []).filter(row => String(row.key || '').startsWith('update.'));
  if (rows.length) page.append(table(['Setting', 'Current value'], rows.map(row => [row.key, valueNode(row.value)])));
  else page.append(el('p', state.configuration?.error || 'Update settings are unavailable.', 'muted'));
  const command = el('div', undefined, 'actions');
  command.append(el('code', 'strm update'), button('Copy command', async () => {
    try { await navigator.clipboard.writeText('strm update'); }
    catch (failure) { error.textContent = `Copy failed: ${failure.message}`; }
  }));
  page.append(el('h2', 'Install from terminal'), command);
  return page;
}

const pageEntries = nativeDashboard
  ? [
    ['overview', 'Overview', null, state => nativeUsage(state, true)],
    ['subscription-ai', 'Subscription AI', 'Config', subscriptionAiPage],
    ['local-ai', 'Local AI', 'Config', localAiPage],
    ['config', 'All settings', 'Config', nativeConfig],
    ['agents', 'Agents', null, nativeAgents],
    ['skills', 'Skills', null, nativeSkills],
    ['automation', 'Automation', null, nativeAutomation],
    ['sessions', 'Sessions', null, nativeSessions],
    ['updates', 'Updates', null, updatesPage],
    ['wiki', 'Wiki', null, () => nativeWiki(location.hash.slice(1).toLowerCase().replace(/^wiki-/, ''))]
  ]
  : [
    ['home', 'Overview', null, homePage], ['usage', 'Usage', null, usagePage], ['agents', 'Agents', null, agentsPage],
    ['sessions', 'Sessions', null, sessionsPage], ['skills', 'Skills', null, skillPanel], ['config', 'Config', null, (state) => {
      const page = section('Config', 'Review effective settings, where they come from and whether derived consumers are in sync.');
      renderConfig(state, page);
      return page;
    }], ['updates', 'Updates', null, updatesPage],
    ['wiki', 'Wiki', null, () => nativeWiki(location.hash.slice(1).toLowerCase().replace(/^wiki-/, ''))],
    ['jobs', 'Jobs', 'More', jobsPage], ['approvals', 'Approvals', 'More', approvalsPage], ['brain', 'Brain', 'More', brainPage],
    ['board', 'Board', 'More', boardPage], ['architecture', 'Architecture', 'More', architecturePage],
    ['models', 'Models', 'More', modelsPage], ['commands', 'Commands', 'More', commandsPage],
    ['rules', 'Rules', 'More', rulesPage], ['files', 'Files and paths', 'More', filesPage]
  ];
const pageMap = Object.fromEntries(pageEntries.map(entry => [entry[0], entry]));
const aliases = nativeDashboard ? {usage: 'subscription-ai'} : {
  overview: 'home', access: 'approvals', settings: 'config', configuration: 'config', capabilities: 'commands',
  mcp: 'skills', instructions: 'rules', directories: 'files',
};

const navLinks = [];
const navGroupNodes = new Map();
let lastGroup = null;
for (const [id, label, group] of pageEntries) {
  if (group && group !== lastGroup) {
    const heading = el('div', group, 'nav-group');
    nav.append(heading); navGroupNodes.set(group, heading);
  }
  lastGroup = group;
  const link = el('a', label); link.href = `#${id}`;
  if (group === 'Config') link.className = 'nav-nested';
  const count = id === 'approvals' ? el('span', '0', 'nav-count') : null;
  if (count) { count.hidden = true; link.append(count); }
  nav.append(link); navLinks.push({id, label, link, count, group});
}
function filterSettings() {
  if (nativeDashboard) { filterNativeSettings(); return; }
  const query = search.value.trim().toLowerCase();
  let visible = false;
  for (const item of settingNodes) {
    const groupMatches = item.group.toLowerCase().includes(query);
    const matches = !query || item.key.includes(query) || groupMatches;
    const included = showAllSettings || item.changed || Boolean(query && matches);
    item.node.hidden = !matches || !included;
    if (!item.node.hidden) visible = true;
  }
  for (const group of settingGroups) group.node.hidden = !group.items.some(item => !item.node.hidden);
  if (settingsEmptyNote) {
    settingsEmptyNote.hidden = visible;
    if (!visible) settingsEmptyNote.textContent = query ? 'No settings match this search.'
      : showAllSettings ? 'No settings are reported.' : 'No settings differ from their defaults.';
  }
}

function filterNavigation() {
  const query = search.value.trim().toLowerCase();
  let visible = 0;
  const groupCounts = new Map();
  const pending = (currentState?.approvals || []).filter(row => row.status === 'pending').length;
  for (const item of navLinks) {
    const settingsMatch = item.id === 'config' && (currentState?.configuration?.settings || []).some(row =>
      `${settingSearch(row.key)} ${nativeDashboard ? `${configLabels[row.key] || ''} ${row.description || ''}` : ''}`.toLowerCase().includes(query));

    const show = !query || item.label.toLowerCase().includes(query) || item.id.includes(query)
      || item.group?.toLowerCase().includes(query) || settingsMatch;
    item.link.hidden = !show;
    if (show) {
      visible++;
      if (item.group) groupCounts.set(item.group, (groupCounts.get(item.group) || 0) + 1);
    }
    if (item.count) {
      item.count.textContent = String(pending);
      item.count.hidden = pending === 0;
    }
  }
  for (const [label, heading] of navGroupNodes) heading.hidden = !(groupCounts.get(label) || 0);
  navEmpty.hidden = visible !== 0;
  clearSearch.hidden = !search.value;
  if (nativeDashboard) filterNativeSettings();
  else filterSettings();
}

function routeFromHash() {
  let raw = '';
  try { raw = decodeURIComponent(location.hash.slice(1)).toLowerCase(); } catch {}
  if (raw.startsWith('wiki-') && nativeTopics.some(topic => `wiki-${topic[0]}` === raw)) {
    currentPage = 'wiki';
    pendingSectionAnchor = null;
    renderPage();
    return;
  }
  const aliasTarget = !nativeDashboard && (raw === 'models' ? 'config-models' : raw === 'usage' ? 'config-usage' : null);
  pendingSectionAnchor = aliasTarget;
  const normalized = aliasTarget ? 'config' : aliases[raw] || raw;
  if (!Object.hasOwn(pageMap, normalized)) {
    currentPage = pageEntries[0][0];
    if (location.hash) history.replaceState(null, '', `#${currentPage}`);
  } else currentPage = normalized;
  renderPage();
}

function renderPage() {
  if (!currentState) return;
  content.replaceChildren();
  const page = pageMap[currentPage][3](currentState);
  page.id = currentPage;
  content.append(page);
  if (pendingSectionAnchor) {
    document.getElementById(pendingSectionAnchor)?.scrollIntoView({behavior: 'smooth', block: 'start'});
    pendingSectionAnchor = null;
  }
  for (const item of navLinks) {
    if (item.id === currentPage) item.link.setAttribute('aria-current', 'page');
    else item.link.removeAttribute('aria-current');
  }
  filterNavigation();
}
async function refresh() {
  const refreshButton = document.querySelector('#refresh');
  refreshButton.disabled = true; error.textContent = '';
  try {
    currentState = await request('/api/state');
    usageRequest = null;
    if (currentPage === 'board') boardValue = null;
    renderPage();
  } catch (failure) { error.textContent = failure.message; }
  finally { refreshButton.disabled = false; }
}
document.querySelector('#refresh').addEventListener('click', refresh);
search.addEventListener('input', filterNavigation);
clearSearch.addEventListener('click', () => {
  search.value = ''; filterNavigation(); search.focus();
});
search.addEventListener('keydown', event => {
  if (event.key === 'Escape' && search.value) {
    search.value = ''; filterNavigation(); event.preventDefault();
  }
});
globalThis.addEventListener('keydown', event => {
  if (event.key === 'Escape' && document.body.dataset.menuOpen === 'true') { closeMenu(true); return; }
  if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'k') {
    event.preventDefault(); closeMenu(); search.focus(); search.select();
  }
});
globalThis.addEventListener('hashchange', routeFromHash);
if (!location.hash) history.replaceState(null, '', `#${pageEntries[0][0]}`);
routeFromHash();
refresh();
