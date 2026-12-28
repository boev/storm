'use strict';
const base = document.querySelector('meta[name="dashboard-base"]').content;
const csrf = document.querySelector('meta[name="csrf-token"]').content;
const content = document.querySelector('#content');
const error = document.querySelector('#error');
const nav = document.querySelector('#primary-nav');
const search = document.querySelector('#page-search');
const clearSearch = document.querySelector('#clear-search');
const navEmpty = document.querySelector('#nav-empty');
try {
  localStorage.setItem('storm-dashboard-path', `${base}/`);
  history.replaceState(null, '', `/${location.hash}`);
} catch {
  // Without browser storage, the scoped path remains available for reloads.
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
function section(title, description) {
  const page = el('section', undefined, 'page');
  const head = el('div', undefined, 'page-head');
  head.append(el('h1', title));
  if (description) head.append(el('p', description));
  page.append(head);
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

let currentState = null;
let currentPage = 'overview';
function settingGroup(key) {
  const normalized = String(key || '').toLowerCase();
  if (normalized === 'providers') return 'Providers';
  if (normalized === 'codex_weekly_fallback' || normalized === 'models' || normalized.startsWith('models.')) return 'Models';
  if (normalized.startsWith('dictation.') || normalized.startsWith('omp.stt.')) return 'Voice';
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
function quotaLabels(percent) {
  if (!Number.isFinite(percent) || percent < 0) return null;
  const used = Math.round(percent);
  return {used: `${used}% used`, left: `${Math.max(0, 100 - used)}% left`};
}
function svgElement(tag, attributes = {}) {
  const node = document.createElementNS('http://www.w3.org/2000/svg', tag);
  for (const [name, value] of Object.entries(attributes)) node.setAttribute(name, String(value));
  return node;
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
  const current = el('div', undefined, 'main-model-current');
  const editor = el('form', undefined, 'main-model-editor');
  editor.hidden = true;
  card.append(el('h2', 'Main model'), current, editor);

  const setting = modelSettingForState(state);
  const roles = SubscriptionAi.mapping(setting?.value);
  const userRoles = SubscriptionAi.mapping(setting?.user_models ?? setting?.editor);
  const workspaceRoles = SubscriptionAi.mapping(setting?.workspace_models ?? setting?.workspace_editor);
  const userDefault = userRoles.default || roles.default;
  const effectiveDefault = roles.default || userDefault;
  const userBoard = userRoles.orchestrator || roles.orchestrator;
  const effectiveBoard = roles.orchestrator || userBoard;
  const boardSetting = state.configuration?.settings?.find(row => row.key === 'board.repo');
  const boardConnected = typeof boardSetting?.value === 'string' && boardSetting.value.trim() !== '';
  const editable = !setting?.locked && setting?.editor !== undefined;
  let catalogData;
  let chatModels = [];
  let boardModels = [];
  let editingRole = 'default';
  let editingCurrent = SubscriptionAi.splitEffort(userDefault || '');
  let modelSelect;
  let effortSelect;
  let effortLabel;
  let providersNote;
  let saveError;

  function changeButton(role) {
    const buttonNode = button('Change', () => edit(role));
    buttonNode.setAttribute('aria-label', role === 'default' ? 'Change Chats model' : 'Change Board model');
    buttonNode.disabled = true;
    return buttonNode;
  }
  const chatChange = changeButton('default');
  const boardChange = changeButton('orchestrator');
  function renderCurrent(catalog, proposedChat = userDefault, proposedBoard = userBoard) {
    current.replaceChildren();
    const line = (label, selector, workspace, change) => {
      if (!change) {
        current.append(modelLine(label, selector, catalog, workspace));
        return;
      }
      const row = el('div', undefined, 'main-model-choice');
      row.append(modelLine(label, selector, catalog, workspace), change);
      current.append(row);
    };
    line(boardConnected ? 'Chats' : '', proposedChat, false, chatChange);
    if (boardConnected) line('Board', proposedBoard, false, boardChange);
    if (workspaceRoles.default) line('Workspace', effectiveDefault, true, null);
    if (boardConnected && workspaceRoles.orchestrator) {
      line('Workspace · Board', effectiveBoard, true, null);
    }
  }
  renderCurrent(null);

  function modelsForRole(role) {
    return role === 'orchestrator' ? boardModels : chatModels;
  }
  function updateProviderNote() {
    providersNote.replaceChildren();
    const choice = state.configuration?.settings?.find(row => row.key === 'providers')?.value || 'both';
    if (editingRole === 'default' && modelSelect.value.startsWith('llama.cpp/')
      && ['both', 'claude', 'openai'].includes(choice)) {
      providersNote.append(el('span', `Providers: ${choice} → custom`, 'main-model-provider-change'));
    }
  }
  function preview() {
    const effort = effortSelect && !effortSelect.hidden && effortSelect.value;
    const selector = modelSelect.value + (effort ? `:${effort}` : '');
    renderCurrent(
      catalogData,
      editingRole === 'default' ? selector : userDefault,
      editingRole === 'orchestrator' ? selector : userBoard
    );
  }
  function syncEfforts() {
    const model = modelsForRole(editingRole).find(row => row.selector === modelSelect.value);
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
      const initial = modelSelect.value === editingCurrent.selector && model?.efforts.includes(editingCurrent.effort)
        ? editingCurrent.effort : '';
      effortSelect.value = initial || '';
    }
    updateProviderNote();
    preview();
  }
  function loadOptions(role) {
    editingRole = role;
    const models = modelsForRole(role);
    const selector = role === 'orchestrator' ? userBoard : userDefault;
    editingCurrent = SubscriptionAi.splitEffort(selector || '');
    modelSelect.replaceChildren();
    for (const group of ['Subscription', 'Local']) {
      const rows = models.filter(model => model.group === group);
      if (!rows.length) continue;
      const optgroup = el('optgroup');
      optgroup.label = group;
      for (const model of rows) {
        const option = el('option', `${model.name} · ${model.id || model.selector}`);
        option.value = model.selector;
        optgroup.append(option);
      }
      modelSelect.append(optgroup);
    }
    if (modelSelect.options.length) {
      modelSelect.value = models.some(model => model.selector === editingCurrent.selector)
        ? editingCurrent.selector : modelSelect.options[0].value;
    }
    syncEfforts();
  }
  function edit(role) {
    if (!catalogData || !modelsForRole(role).length) return;
    saveError.textContent = '';
    loadOptions(role);
    editor.hidden = false;
    modelSelect.focus();
  }

  const cancel = button('Cancel', () => {
    editor.hidden = true;
    renderCurrent(catalogData);
    (editingRole === 'orchestrator' ? boardChange : chatChange).focus();
  });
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
      await request('/api/main-model', {role: editingRole, selector});
      await refresh();
    } catch (failure) {
      saveError.textContent = failure.message;
      save.textContent = 'Save';
      controls.forEach((control, index) => { control.disabled = disabled[index]; });
    }
  });
  modelSelect = el('select');
  modelSelect.setAttribute('aria-label', 'Model');
  effortLabel = el('label', 'Effort');
  effortSelect = el('select');
  effortSelect.setAttribute('aria-label', 'Effort');
  providersNote = el('div', undefined, 'main-model-provider-note');
  saveError = el('p', '', 'native-inline-error');
  saveError.setAttribute('role', 'alert');
  const controls = el('div', undefined, 'main-model-controls');
  effortLabel.append(effortSelect);
  controls.append(modelSelect, effortLabel, providersNote);
  editor.append(controls, saveError, cancel, save);
  editor.addEventListener('submit', event => { event.preventDefault(); save.click(); });
  modelSelect.addEventListener('change', syncEfforts);
  effortSelect.addEventListener('change', preview);

  catalogPromise.then(data => {
    if (!card.isConnected) return;
    catalogData = data;
    if (data.error) {
      current.append(el('p', data.error, 'native-inline-error'));
      return;
    }
    const available = SubscriptionAi.options(data);
    chatModels = available.subscription.concat(available.local);
    boardModels = SubscriptionAi.options({
      models: data.board_models || [],
      local_models: []
    }).subscription;
    chatChange.disabled = !editable || !chatModels.length;
    boardChange.disabled = !editable || !boardConnected || !boardModels.length;
    renderCurrent(data);
    if (data.catalog_error) current.append(el('p', data.catalog_error, 'native-inline-error'));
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
function overviewPage(state) {
  const page = section('Overview');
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

function safeHref(raw) {
  if (/^#[\w-]+$/.test(raw)) return raw;
  try {
    const url = new URL(raw, location.href);
    return ['http:', 'https:', 'mailto:'].includes(url.protocol) ? url.href : null;
  } catch { return null; }
}
function externalLink(label, raw) {
  const href = safeHref(raw || '');
  if (!href || !/^https?:$/.test(new URL(href).protocol)) return null;
  const link = el('a', label);
  link.href = href; link.target = '_blank'; link.rel = 'noopener noreferrer';
  return link;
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

const pageEntries = [
  ['overview', 'Overview', null, overviewPage],
  ['subscription-ai', 'Subscription AI', 'Config', subscriptionAiPage],
  ['local-ai', 'Local AI', 'Config', localAiPage],
  ['config', 'All settings', 'Config', nativeConfig],
  ['agents', 'Agents', null, nativeAgents],
  ['skills', 'Skills', null, nativeSkills],
  ['automation', 'Automation', null, nativeAutomation],
  ['sessions', 'Sessions', null, nativeSessions],
  ['updates', 'Updates', null, updatesPage],
  ['wiki', 'Wiki', null, () => nativeWiki(location.hash.slice(1).toLowerCase().replace(/^wiki-/, ''))]
];
const pageMap = Object.fromEntries(pageEntries.map(entry => [entry[0], entry]));
const aliases = {usage: 'subscription-ai'};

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
  nav.append(link); navLinks.push({id, label, link, group});
}

function filterNavigation() {
  const query = search.value.trim().toLowerCase();
  let visible = 0;
  const groupCounts = new Map();
  for (const item of navLinks) {
    const settingsMatch = item.id === 'config' && (currentState?.configuration?.settings || []).some(row =>
      `${settingSearch(row.key)} ${configLabels[row.key] || ''} ${row.description || ''}`.toLowerCase().includes(query));

    const show = !query || item.label.toLowerCase().includes(query) || item.id.includes(query)
      || item.group?.toLowerCase().includes(query) || settingsMatch;
    item.link.hidden = !show;
    if (show) {
      visible++;
      if (item.group) groupCounts.set(item.group, (groupCounts.get(item.group) || 0) + 1);
    }
  }
  for (const [label, heading] of navGroupNodes) heading.hidden = !(groupCounts.get(label) || 0);
  navEmpty.hidden = visible !== 0;
  clearSearch.hidden = !search.value;
  filterNativeSettings();
}

function routeFromHash() {
  let raw = '';
  try { raw = decodeURIComponent(location.hash.slice(1)).toLowerCase(); } catch {}
  if (raw.startsWith('wiki-') && nativeTopics.some(topic => `wiki-${topic[0]}` === raw)) {
    currentPage = 'wiki';
    renderPage();
    return;
  }
  const normalized = aliases[raw] || raw;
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
globalThis.addEventListener('hashchange', () => {
  if (location.hash.startsWith('#code=')) location.reload();
  else routeFromHash();
});
if (!location.hash) history.replaceState(null, '', `#${pageEntries[0][0]}`);
routeFromHash();
refresh();
