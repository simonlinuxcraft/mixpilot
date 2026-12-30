// Bug report proxy for the app's curl: keeps the Web3Forms key on the server. POST /submit only.
// Secret: WEB3FORMS_KEY. Optional KV binding RATE_LIMIT.

const MAX_SUBJECT = 300;
const MAX_MESSAGE = 20000;
const MAX_EMAIL = 200;
const RATE_LIMIT_PER_HOUR = 5;
const RATE_LIMIT_PER_DAY = 30;

export default {
  async fetch(request, env) {
    try {
      return await handle(request, env);
    } catch (e) {
      console.log('worker error', String(e));
      return jsonResponse({ success: false, message: 'server error' }, 500);
    }
  }
};

async function handle(request, env) {
  const url = new URL(request.url);
  if (url.pathname !== '/submit') return new Response('Not Found', { status: 404 });
  if (request.method !== 'POST') return new Response('Method Not Allowed', { status: 405 });
  // browsers send JSON cross-origin only after a CORS preflight, which is never granted here
  if (!(request.headers.get('Content-Type') || '').toLowerCase().startsWith('application/json')) {
    return jsonResponse({ success: false, message: 'json only' }, 415);
  }

  if (Number(request.headers.get('Content-Length')) > 65536) {
    return jsonResponse({ success: false, message: 'too large' }, 413);
  }

  let payload;
  try { payload = await request.json(); }
  catch { return jsonResponse({ success: false, message: 'invalid json' }, 400); }
  if (!payload || typeof payload !== 'object') {
    return jsonResponse({ success: false, message: 'invalid payload' }, 400);
  }

  const subject = sanitize(payload.subject, MAX_SUBJECT);
  const message = sanitize(payload.message, MAX_MESSAGE, true);
  if (!subject || !message) {
    return jsonResponse({ success: false, message: 'subject + message required' }, 400);
  }
  const email = [sanitize(payload.email, MAX_EMAIL)].find((e) => /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(e)) || '';

  // counted only for reports that would reach Web3Forms
  const ip = request.headers.get('CF-Connecting-IP') || 'unknown';
  const key = await ipKey(ip, env.WEB3FORMS_KEY);
  if (env.BURST && !(await env.BURST.limit({ key }).catch(() => ({ success: true }))).success) {
    return jsonResponse({ success: false, message: 'rate-limited' }, 429);
  }
  if (env.RATE_LIMIT && await rateLimited(env.RATE_LIMIT, key, RATE_LIMIT_PER_HOUR, 3600)) {
    return jsonResponse({ success: false, message: 'rate-limited' }, 429);
  }
  if (env.RATE_LIMIT && await rateLimited(env.RATE_LIMIT, 'rl:all', RATE_LIMIT_PER_DAY, 86400)) {
    return jsonResponse({ success: false, message: 'rate-limited-all' }, 429);
  }

  const forwardBody = {
    access_key: env.WEB3FORMS_KEY,
    subject,
    from_name: 'Mixpilot App',
    ...sections(message),
    botcheck: ''
  };
  if (email) forwardBody.email = email;

  try {
    const res = await fetch('https://api.web3forms.com/submit', {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        'Accept': 'application/json',
        // without an Origin, Web3Forms treats the call as server-side (paid plan only) and answers 403
        'Origin': 'https://localhost',
        'Referer': 'https://localhost/',
        // Cloudflare's WAF in front of web3forms blocks the default worker UA (error 1106)
        'User-Agent': 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36'
      },
      body: JSON.stringify(forwardBody)
    });
    const rawBody = await res.text();
    let data = {};
    try { data = JSON.parse(rawBody); } catch {}
    const ok = res.ok && data.success === true;
    // the client only needs ok / not ok, the full answer goes to the worker log
    if (!ok) console.log('web3forms upstream', res.status, rawBody.slice(0, 500));
    return jsonResponse({
      success: ok,
      message: ok ? 'sent' : 'upstream rejected'
    }, res.ok ? 200 : 502);
  } catch {
    return jsonResponse({ success: false, message: 'upstream error' }, 502);
  }
}

// Control characters out; the message keeps its line breaks and tabs, so log and system info stay readable.
function sanitize(v, max, multiline = false) {
  const control = multiline ? /[\x00-\x08\x0b-\x1f\x7f]/g : /[\x00-\x1f\x7f]/g;
  return String(v ?? '').replace(control, '').slice(0, max).trim();
}

function jsonResponse(body, status) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json', 'Cache-Control': 'no-store' }
  });
}

// The app joins its parts with "--- Name ---" headers; Web3Forms shows each field as its own block.
// Only known names become fields, a header typed into the description stays text.
const SECTIONS = { 'Error messages': 'Error messages', 'Wish': 'Wish', 'System': 'System', 'Core log (last 60 lines)': 'Core log' };

function sections(message) {
  const body = message.replace(/\n\nUser-Email: [^\n]*$/, '');
  // split with a capture group: [text, name, text, name, text, ...]
  const parts = body.split(/\n\n--- (.+?) ---\n/);
  const out = { message: parts[0] };
  for (let i = 1; i < parts.length; i += 2) {
    const field = Object.hasOwn(SECTIONS, parts[i]) && SECTIONS[parts[i]];
    if (field && !(field in out)) out[field] = parts[i + 1];
    else out.message += '\n\n--- ' + parts[i] + ' ---\n' + parts[i + 1];
  }
  return out;
}

async function ipKey(ip, secret) {
  const k = await crypto.subtle.importKey('raw', new TextEncoder().encode(secret || ''), { name: 'HMAC', hash: 'SHA-256' }, false, ['sign']);
  const mac = new Uint8Array(await crypto.subtle.sign('HMAC', k, new TextEncoder().encode(ip)));
  return 'rl:' + Array.from(mac.slice(0, 16), (b) => b.toString(16).padStart(2, '0')).join('');
}

async function rateLimited(kv, key, max, window) {
  const now = Math.floor(Date.now() / 1000);
  try {
    const raw = await kv.get(key);
    let count = 0;
    let windowStart = now;
    if (raw) {
      try {
        const obj = JSON.parse(raw);
        if (typeof obj.windowStart === 'number' && now - obj.windowStart < window) {
          count = obj.count || 0;
          windowStart = obj.windowStart;
        }
      } catch {}
    }
    if (count >= max) return true;
    await kv.put(key, JSON.stringify({ count: count + 1, windowStart }), { expirationTtl: window });
    return false;
  } catch (e) {
    // a KV outage must not swallow bug reports
    console.log('rate limit unavailable', String(e));
    return false;
  }
}
