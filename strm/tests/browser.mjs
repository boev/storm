// Whole dashboard flows: the real strm, a real browser, and the settings file.
// scenarios/browser.rs prepares the home folder and runs one flow per test.
import assert from 'node:assert/strict';
import {spawn, spawnSync} from 'node:child_process';
import {readFileSync} from 'node:fs';
import http from 'node:http';
import net from 'node:net';

const [flow, strm, browserPath] = process.argv.slice(2);
const home = process.env.HOME;
const settingsFile = `${process.env.XDG_CONFIG_HOME}/storm/storm.yml`;
const settings = () => readFileSync(settingsFile, 'utf8');
const children = new Set();
const sleep = ms => new Promise(done => setTimeout(done, ms));

function stopAll() { for (const child of children) child.kill('SIGKILL'); }
process.on('exit', stopAll);
setTimeout(() => { console.error(`${flow}: no result after 90 seconds`); process.exit(1); }, 90_000).unref();

async function until(what, check) {
  let last;
  for (const end = Date.now() + 15_000; Date.now() < end; await sleep(50)) {
    try { if (last = await check()) return last; } catch (failure) { last = failure; }
  }
  throw new Error(`timed out waiting for ${what}: ${last}`);
}

function cli(...args) {
  const result = spawnSync(strm, args, {encoding: 'utf8'});
  assert.equal(result.status, 0, `strm ${args.join(' ')}: ${result.stdout}${result.stderr}`);
  return result.stdout;
}
const effective = () => JSON.parse(cli('config', '--json')).effective;

async function startDashboard() {
  const child = spawn(strm, ['dash'], {stdio: ['ignore', 'pipe', 'inherit']});
  children.add(child);
  const ended = new Promise(done => child.once('exit', done));
  let output = '';
  child.stdout.on('data', data => { output += data; });
  const link = await until('the dashboard link', () => /^http:\/\/localhost:\d+\/#code=[0-9a-f]{32}\n/.exec(output)?.[0].trim());
  return {link, port: Number(new URL(link).port), async stop() {
    child.kill('SIGINT'); // Ctrl+C
    await ended;
    children.delete(child);
  }};
}

async function startBrowser() {
  const child = spawn(browserPath, ['--headless=new', '--remote-debugging-pipe', `--user-data-dir=${home}/browser`,
    '--no-first-run', '--disable-gpu', '--disable-dev-shm-usage', '--disable-background-networking', '--disable-component-update',
    '--password-store=basic', '--no-proxy-server', '--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE localhost',
    '--window-size=1280,900', 'about:blank'], {stdio: ['ignore', 'ignore', 'ignore', 'pipe', 'pipe']});
  children.add(child);
  child.stdio[3].on('error', () => {});
  const waiting = new Map(), listeners = [];
  let id = 0, buffer = '';
  child.stdio[4].setEncoding('utf8').on('data', data => {
    const messages = (buffer + data).split('\0');
    buffer = messages.pop();
    for (const message of messages.map(JSON.parse)) {
      const reply = waiting.get(message.id);
      waiting.delete(message.id);
      if (!reply) listeners.forEach(listener => listener(message));
      else if (message.error) reply.reject(new Error(message.error.message));
      else reply.resolve(message.result);
    }
  });
  const send = (method, params = {}, sessionId) => new Promise((resolve, reject) => {
    waiting.set(++id, {resolve, reject});
    child.stdio[3].write(`${JSON.stringify({id, method, params, sessionId})}\0`);
  });

  // Every profile has its own cookies and storage, like another browser.
  return {async close() {
    const ended = new Promise(done => child.once('exit', done));
    send('Browser.close').catch(() => {});
    await ended;
    children.delete(child);
  }, async newProfile() {
    const {browserContextId} = await send('Target.createBrowserContext');
    const {targetId} = await send('Target.createTarget', {url: 'about:blank', browserContextId});
    const {sessionId} = await send('Target.attachToTarget', {targetId, flatten: true});
    const call = (method, params) => send(method, params, sessionId);
    const failures = [];
    listeners.push(message => {
      if (message.sessionId === sessionId && message.method === 'Runtime.exceptionThrown') {
        failures.push(message.params.exceptionDetails.exception?.description);
      }
    });
    await Promise.all([call('Page.enable'), call('Runtime.enable')]);
    const run = async (action, ...args) => {
      const {result, exceptionDetails} = await call('Runtime.evaluate', {
        expression: `(${action})(...${JSON.stringify(args)})`, awaitPromise: true, returnByValue: true});
      if (exceptionDetails) throw new Error(exceptionDetails.exception?.description);
      return result.value;
    };
    const page = {
      failures, run,
      open: url => call('Page.navigate', {url}),
      text: (selector = '#content') => run(css => document.querySelector(css)?.innerText || '', selector),
      sees: (text, selector) => until(`"${text}" on the page`, async () => (await page.text(selector)).includes(text)),
      async signsIn(link) {
        await page.open(link);
        // In an open tab the old page stays until the new code has left the address.
        await until('the signed-in dashboard', () => run(() => document.querySelector('#content h1') && !location.href.includes('code=')));
      },
      // A real click: it fails when something covers or disables the control.
      async click(name, kind = 'a, button') {
        const point = await until(`"${name}" to be clickable`, () => run((label, css) => {
          const node = [...document.querySelectorAll(css)].find(item => !item.disabled && item.offsetParent
            && (item.getAttribute('aria-label') || item.textContent.trim()) === label);
          if (!node) return null;
          node.scrollIntoView({block: 'center'});
          const box = node.getBoundingClientRect();
          const x = box.x + box.width / 2, y = box.y + box.height / 2;
          return node.contains(document.elementFromPoint(x, y)) && {x, y};
        }, name, kind));
        for (const type of ['mousePressed', 'mouseReleased']) {
          await call('Input.dispatchMouseEvent', {type, ...point, button: 'left', clickCount: 1});
        }
      },
      fill: (name, value) => until(`the field "${name}"`, () => run((label, text) => {
        const node = document.querySelector(`[aria-label="${label}"]`);
        if (!node?.offsetParent) return false;
        node.value = text;
        for (const type of ['input', 'change']) node.dispatchEvent(new Event(type, {bubbles: true}));
        return node.value === text;
      }, name, value))
    };
    return page;
  }};
}

const flows = {
  // Change settings in the page, on the command line and across a restart.
  async settings(page) {
    const original = settings();
    let dashboard = await startDashboard();
    await page.signsIn(dashboard.link);
    await page.click('All settings');
    await page.click('Show all');
    await page.click('Edit Chat activity');
    await page.fill('New value for Chat activity', 'detailed');
    await page.click('Save');
    await page.sees(`strm config set view -- '"detailed"'`, '.config-receipt');
    assert.equal(effective().view, 'detailed');
    const asked = effective().setup?.ask_folder ?? false;
    await page.click('Ask for folder on New session', '[role=switch]');
    await page.sees(`strm config set setup.ask_folder -- ${!asked}`, '.config-receipt');
    assert.equal(effective().setup.ask_folder, !asked);
    assert(settings().includes('# Keep this note'), 'saving keeps comments');

    await page.click('Edit Spoken send phrase');
    await page.fill('New value for Spoken send phrase', 'over and out submit');
    await page.click('Save');
    await page.sees('dictation.end', '.config-receipt');
    assert.equal(effective().dictation.end, 'over and out submit');
    await page.click('Edit Web search');
    await page.fill('New value for Web search', 'example.com');
    const saved = settings();
    await page.click('Save');
    await until('the reason for the refusal', () => page.run(() =>
      [...document.querySelectorAll('.native-edit-feedback')].some(node => node.textContent)));
    assert.equal(settings(), saved, 'a refused value changes nothing');

    await dashboard.stop();
    dashboard = await startDashboard();
    await page.signsIn(dashboard.link);
    await page.click('All settings');
    await page.sees('detailed');

    cli('config', 'set', 'view', '--', 'compact');
    await page.click('Refresh state');
    await until('the value from the command line', async () => !(await page.text()).includes('detailed'));
    assert.notEqual(settings(), original);
  },

  // Change both models, then start a chat with the result.
  async models(page) {
    const dashboard = await startDashboard();
    await page.signsIn(dashboard.link);
    await page.click('Subscription AI');
    await page.click('Change Board model');
    await page.fill('Effort', 'high');
    await page.click('Save');
    await until('the Board model', () => effective().models.orchestrator === 'openai-codex/coder:high');
    assert.equal(effective().models.default, 'openai-codex/coder', 'Chats keep their model');

    // The preview shows the choice before it is saved; the closed editor means that the page has it.
    await until('the closed editor', () => page.run(() => document.querySelector('.main-model-editor')?.hidden));
    assert((await page.text('.main-model-current')).includes('Effort high'));
    await page.click('Change Chats model');
    await page.fill('Model', 'llama.cpp/demo');
    await page.sees('Providers: both → custom');
    await page.click('Save');
    await until('the Chats model', () => effective().models.default === 'llama.cpp/demo');
    assert.equal(effective().providers, 'custom');
    assert.equal(effective().models.orchestrator, 'openai-codex/coder:high', 'the Board keeps its model');
    assert.equal(effective().models.reviewer, 'anthropic/reviewer', 'other roles keep their model');
    assert(cli('ai', '--new', '--dry-run').includes('llama.cpp/demo'), 'a new chat uses the chosen model');
  },

  // Start on a busy port, start twice, use another browser, stop and start again.
  async starting(page, browser) {
    const other = net.createServer();
    await new Promise(done => other.once('error', done).listen(7876, '127.0.0.1', done));
    let dashboard = await startDashboard();
    if (other.listening) assert.notEqual(dashboard.port, 7876);
    await page.signsIn(dashboard.link);

    const again = cli('dash').trim();
    assert.notEqual(again, dashboard.link);
    assert.equal(new URL(again).port, String(dashboard.port), 'a second start finds the running dashboard');
    await page.signsIn(again);
    const second = await browser.newProfile();
    await second.open(again);
    await second.sees('Run strm dash again', '#error');
    await second.signsIn(cli('dash').trim());

    await dashboard.stop();
    dashboard = await startDashboard();
    await page.signsIn(dashboard.link);
    await page.click('Updates');
    await page.sees('strm update');
    other.close();
  },

  // Watch a local model without reloading the page.
  async 'local-model'(page) {
    let tokens = 1000;
    const model = http.createServer((request, response) => {
      tokens += 25;
      const path = request.url.split('?')[0];
      response.end({
        '/health': '{}',
        '/props': '{"model_path":"/models/demo.gguf","default_generation_settings":{"n_ctx":8192}}',
        '/slots': `[{"is_processing":true,"id_task":1,"next_token":[{"n_decoded":${tokens}}]}]`,
        '/metrics': `llamacpp:tokens_predicted_total ${tokens}\nllamacpp:tokens_predicted_seconds_total ${tokens / 50}\nllamacpp:requests_processing 1\n`
      }[path] ?? '{}');
    });
    await new Promise(done => model.listen(0, '127.0.0.1', done));
    cli('config', 'set', 'local_ai', '--', JSON.stringify([
      {name: 'Demo', url: `http://127.0.0.1:${model.address().port}`, runs_on: 'gpu'}]));
    const dashboard = await startDashboard();
    await page.signsIn(dashboard.link);
    await page.click('Local AI');
    await page.sees('Demo');
    await until('a line that grows by itself', () => page.run(() =>
      document.querySelector('polyline.local-ai-line')?.getAttribute('points').trim().split(/\s+/).length >= 3));
    const working = await page.text('.local-ai-table');
    model.close();
    model.closeAllConnections?.();
    await until('the stopped model', async () => (await page.text('.local-ai-table')) !== working
      && /not running|offline|stopped|unreachable/i.test(await page.text('.local-ai-table')));
  }
};

const browser = await startBrowser();
const page = await browser.newProfile();
try {
  await flows[flow](page, browser);
  assert.deepEqual(page.failures, [], 'errors in the page');
} catch (failure) {
  console.error(await page.text('body').catch(() => ''));
  throw failure;
}
await browser.close();
process.exit(0);
