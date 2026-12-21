'use strict';
(async () => {
  let token = location.hash.slice(1);
  history.replaceState(null, '', '/auth');
  try {
    if (!token) throw new Error('Open the URL printed by strm dash');
    const response = await fetch('/auth', {method: 'POST', credentials: 'same-origin', cache: 'no-store',
      headers: {'Content-Type': 'application/x-www-form-urlencoded'}, body: new URLSearchParams({token})});
    token = '';
    if (!response.ok) throw new Error((await response.json()).error || `HTTP ${response.status}`);
    location.replace(response.headers.get('Location'));
  } catch (error) { document.querySelector('#error').textContent = error.message; }
})();
