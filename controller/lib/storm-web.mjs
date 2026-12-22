// Keeps agent tools on the websites named in web.sites. It reads what a tool is asked to open;
// it cannot see addresses a program builds for itself, so it is a guard and not a firewall.
const TOOLS = new Set(['read', 'bash', 'eval', 'browser']);
const LOCAL = new Set(['localhost', '127.0.0.1', '[::1]']);

function strings(value) {
  if (typeof value === 'string') return [value];
  return value && typeof value === 'object' ? Object.values(value).flatMap(strings) : [];
}

export function siteGuard(setting) {
  if (setting === undefined) return undefined;
  const sites = setting.split(',').filter(Boolean);
  const allowed = host => LOCAL.has(host) || sites.some(site => host === site || host.endsWith(`.${site}`));
  return event => {
    if (!TOOLS.has(event.toolName)) return;
    for (const [address] of strings(event.input).join('\n').matchAll(/\bhttps?:\/\/[^\s'"`<>|;)\\]+/gi)) {
      let host;
      try { host = new URL(address).hostname.replace(/\.$/, ''); } catch { host = ''; }
      if (!allowed(host)) {
        return { block: true, reason: `${host || 'That address'} is not in web.sites. Ask the user to allow it; do not reach it another way.` };
      }
    }
  };
}
