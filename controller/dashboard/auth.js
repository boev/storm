'use strict';
const form = document.querySelector('form');
const code = document.querySelector('#code');
const error = document.querySelector('#error');
const submit = form.querySelector('button');
let background;
try { background = localStorage.getItem('storm-dashboard-background'); } catch {}
if (background === 'light' || (!background && matchMedia('(prefers-color-scheme: light)').matches)) {
  document.body.dataset.background = 'light';
}

// Only the routing hint is remembered. The cookie stays HttpOnly and scoped
// to the random path, not every server on localhost.
async function openDashboard(path) {
  if (!/^\/private\/[0-9a-f]{64}\/$/.test(path)) return false;
  const check = await fetch(`${path}session`, {cache: 'no-store'});
  if (check.status !== 204) return false;
  location.replace(path + location.hash);
  return true;
}

form.addEventListener('submit', async event => {
  event.preventDefault();
  submit.disabled = true;
  error.textContent = '';
  try {
    const body = new URLSearchParams({token: code.value.trim()});
    code.value = '';
    const response = await fetch('/auth', {method: 'POST', cache: 'no-store',
      headers: {'Content-Type': 'application/x-www-form-urlencoded'}, body});
    if (!response.ok) throw new Error('Invalid or already used code. Check the terminal or restart strm dash.');
    if (!await openDashboard(response.headers.get('Location'))) {
      throw new Error('Session cookie unavailable. Enable cookies and restart strm dash.');
    }
  } catch (failure) {
    error.textContent = failure.message;
    submit.disabled = false;
    code.focus();
  }
});

async function resume() {
  let path;
  try { path = localStorage.getItem('storm-dashboard-path'); } catch { return; }
  if (!path) return;
  try {
    if (!await openDashboard(path) && localStorage.getItem('storm-dashboard-path') === path) {
      localStorage.removeItem('storm-dashboard-path');
    }
  } catch (failure) { error.textContent = failure.message; }
}
resume();
