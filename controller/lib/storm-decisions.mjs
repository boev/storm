/** Canonical append-only per-session decision and review journal. */
import { constants, openSync, closeSync, fstatSync, readFileSync, writeFileSync, fsyncSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const policyPath = name => join(dirname(fileURLToPath(import.meta.url)), '../policies', `${name}.md`);
export const NORMAL_POLICY = readFileSync(policyPath('normal'), 'utf8').trimEnd();
export const HUMANLESS_POLICY = readFileSync(policyPath('humanless'), 'utf8').trimEnd();

const clean = value => String(value).replace(/[\u0000-\u001f\u007f-\u009f]/g, ' ').replace(/\s+/g, ' ').trim();
const recordFields = { task: 'text', decision: 'text', options_considered: 'list', reason: 'text', reversible: 'text', undo_steps: 'list', files: 'list', commits: 'list', checks: 'list' };
const parkFields = { proposed_action: 'text', why_approval: 'text', affected_items: 'list', recommendation: 'text' };
export const decisionSchema = kind => ({ type: 'object', additionalProperties: false,
  required: Object.keys(kind === 'record' ? recordFields : parkFields),
  properties: Object.fromEntries(Object.entries(kind === 'record' ? recordFields : parkFields).map(([name, type]) => [name,
    name === 'reversible' ? { type: 'string', enum: ['yes', 'no', 'conditional'] } : type === 'list' ? { type: 'array', items: { type: 'string' } } : { type: 'string', minLength: 1 }])) });
function sanitize(kind, input) {
  const fields = kind === 'record' ? recordFields : parkFields;
  const result = {};
  for (const [key, type] of Object.entries(fields)) {
    const value = input[key];
    if (type === 'list') {
      if (!Array.isArray(value) || value.some(item => typeof item !== 'string')) throw new Error(`${key}: string array required`);
      result[key] = value.map(clean).filter(Boolean);
    } else {
      if (typeof value !== 'string' || !clean(value)) throw new Error(`${key}: text required`);
      result[key] = clean(value);
    }
  }
  if (kind === 'record' && !['yes', 'no', 'conditional'].includes(result.reversible)) throw new Error('reversible: yes, no or conditional required');
  if (kind === 'record' && (!result.options_considered.length || !result.undo_steps.length)) throw new Error('Actual options and concrete undo steps required; state why undo is impossible when irreversible');
  if (kind === 'park' && !result.affected_items.length) throw new Error('Affected task and dependants required');
  if (JSON.stringify(result).length > 32_000) throw new Error('Decision exceeds 32000 characters; use concise evidence references');
  return result;
}
function privateFile(fd) {
  const info = fstatSync(fd);
  if (!info.isFile() || info.uid !== process.getuid() || (info.mode & 0o077) || info.nlink !== 1) throw new Error('Decision file must be owner-only, regular and not hard-linked');
}
export function foldDecisions(events) {
  const entries = new Map();
  for (const event of events) {
    if (event.type === 'record' || event.type === 'park') {
      if (entries.has(event.id)) throw new Error('Duplicate decision ID');
      entries.set(event.id, { ...event.data, id: event.id, at: event.at, kind: event.type, review: event.type === 'park' ? 'pending' : 'unreviewed' });
    } else if (event.type === 'review') {
      const entry = entries.get(event.id);
      if (!entry) throw new Error('Review references missing decision');
      const allowed = entry.kind === 'park' ? ['approved', 'rejected'] : ['accepted', 'revert_requested'];
      if (!allowed.includes(event.state) || !['pending', 'unreviewed'].includes(entry.review)) throw new Error('Invalid decision review transition');
      entry.review = event.state;
      entry.reviewedAt = event.at;
    } else throw new Error('Unknown decision event');
  }
  return [...entries.values()];
}
export function decisionSummary(entries = []) {
  return { review: entries.filter(d => d.kind === 'record' && d.review === 'unreviewed').length,
    parked: entries.filter(d => d.kind === 'park' && d.review === 'pending').length, latest: entries.at(-1) };
}
export function decisionText(entry) {
  return [`${entry.id} · ${entry.decision ?? entry.proposed_action}`, `Time: ${entry.at}`, `State: ${entry.review}`,
    ...Object.entries(entry).filter(([key]) => !['id', 'at', 'kind', 'review', 'reviewedAt'].includes(key)).map(([key, value]) => `${key.replaceAll('_', ' ')}: ${Array.isArray(value) ? value.join('; ') || '—' : value}`)].join('\n');
}

function existingJournal(path, withDirectory) {
  let exists = false;
  try {
    withDirectory(path, false, (parent, name) => {
      let fd;
      try {
        fd = openSync(join(parent, name), constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
        privateFile(fd);
        exists = true;
      } catch (error) { if (error.code !== 'ENOENT') throw error; }
      finally { if (fd !== undefined) closeSync(fd); }
    });
  } catch (error) { if (error.code !== 'ENOENT') throw error; }
  return exists;
}
export class DecisionLog {
  constructor(sessionFile, sessionId, withDirectory, stateDirectory) {
    if (!sessionFile || !/^[a-zA-Z0-9_-]+$/.test(sessionId ?? '')) throw new Error('Persistent session required for decisions');
    this.id = sessionId;
    const transcriptPath = join(dirname(sessionFile), `${sessionId}.decisions.jsonl`);
    this.path = transcriptPath;
    if (stateDirectory) {
      const statePath = join(stateDirectory, 'decisions', `${sessionId}.decisions.jsonl`);
      if (existingJournal(statePath, withDirectory) || !existingJournal(transcriptPath, withDirectory)) {
        this.path = statePath;
      }
    }
    this.createDirectory = this.path !== transcriptPath;
    // Reuse Storm's descriptor-anchored, no-follow directory policy (including private groups/WSL).
    this.withDirectory = withDirectory;
    this.events = [];
    this.entries = [];
    this.load();
  }
  load() {
    let data = '';
    try {
      this.withDirectory(this.path, false, (parent, name) => {
        let fd;
        try {
          fd = openSync(join(parent, name), constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
          privateFile(fd);
          data = readFileSync(fd, 'utf8');
        } catch (error) { if (error.code !== 'ENOENT') throw error; }
        finally { if (fd !== undefined) closeSync(fd); }
      });
    } catch (error) { if (error.code !== 'ENOENT' || !this.createDirectory) throw error; }
    if (data && !data.endsWith('\n')) throw new Error('Incomplete decision journal; preserve it for manual recovery');
    this.events = data.split('\n').filter(Boolean).map(line => {
      const event = JSON.parse(line);
      if (event.session !== this.id || !/^D\d{2,}$/.test(event.id) || !Number.isFinite(Date.parse(event.at))) throw new Error('Invalid decision journal');
      if (['record', 'park'].includes(event.type)) event.data = sanitize(event.type, event.data);
      return event;
    });
    this.entries = foldDecisions(this.events);
    return this.entries;
  }
  append(event) {
    const next = { ...event, session: this.id, at: new Date().toISOString() };
    const entries = foldDecisions([...this.events, next]);
    this.withDirectory(this.path, this.createDirectory, (parent, name, parentFd) => {
      const fd = openSync(join(parent, name), constants.O_WRONLY | constants.O_APPEND | constants.O_CREAT | constants.O_NOFOLLOW | constants.O_NONBLOCK, 0o600);
      try { privateFile(fd); writeFileSync(fd, JSON.stringify(next) + '\n'); fsyncSync(fd); }
      finally { closeSync(fd); }
      // The first append also publishes the directory entry, not just its contents.
      if (!this.events.length) fsyncSync(parentFd);
    });
    this.events.push(next);
    this.entries = entries;
    return entries.find(entry => entry.id === next.id);
  }
  record(kind, input, callId) {
    this.load();
    const data = sanitize(kind, input);
    const existing = callId && this.events.find(event => event.callId === callId);
    if (existing) {
      // sanitize() uses schema field order for both loaded and incoming payloads.
      if (existing.type !== kind || JSON.stringify(existing.data) !== JSON.stringify(data)) throw new Error('Decision call ID reused for a different kind or payload');
      return this.entries.find(entry => entry.id === existing.id);
    }
    const number = Math.max(0, ...this.entries.map(entry => Number(entry.id.slice(1)))) + 1;
    return this.append({ type: kind, id: `D${String(number).padStart(2, '0')}`, data, callId });
  }
  review(id, state) {
    this.load();
    return this.append({ type: 'review', id, state, actor: 'human' });
  }
}
