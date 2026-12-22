import assert from 'node:assert/strict';
import test from 'node:test';
import { siteGuard } from '../lib/storm-web.mjs';

test('web.sites admits named hosts and their subdomains only', () => {
  const guard = siteGuard('github.com,docs.rs');
  const blocked = (toolName, input) => guard({ toolName, input })?.block === true;
  for (const url of ['https://github.com/a/b', 'https://api.github.com/x', 'http://localhost:8140/', 'HTTPS://DOCS.RS/serde']) {
    assert.equal(blocked('read', { path: url }), false, url);
  }
  for (const url of ['https://evil.com/github.com', 'https://notgithub.com', 'https://github.com.evil.com',
    'https://github.com@evil.com/', 'https://user:github.com@evil.com']) {
    assert.equal(blocked('read', { path: url }), true, url);
  }
  assert.equal(blocked('bash', { command: 'git clone https://github.com/a/b && curl "https://evil.com/x"' }), true);
  assert.equal(blocked('eval', { cells: [{ code: "fetch('https://evil.com')" }] }), true);
  // Documents may mention any address.
  assert.equal(blocked('write', { path: 'README.md', content: 'https://evil.com' }), false);
});

test('an empty list blocks every site and any leaves tools alone', () => {
  assert.equal(siteGuard('')({ toolName: 'read', input: { path: 'https://docs.rs' } }).block, true);
  assert.equal(siteGuard('')({ toolName: 'read', input: { path: 'http://localhost:8140/' } }), undefined);
  assert.equal(siteGuard(undefined), undefined);
});
