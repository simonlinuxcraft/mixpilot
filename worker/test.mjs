// node worker/test.mjs: request filtering, sanitizing and the rate limit, with Web3Forms and KV faked
import assert from 'node:assert/strict';
import w from './src/worker.js';
let sent = [];
globalThis.fetch = async (url, opts) => { sent.push(JSON.parse(opts.body)); return new Response(JSON.stringify({ success: true }), { status: 200 }); };
const kvStore = new Map();
const kv = { get: async (k) => kvStore.get(k) ?? null, put: async (k, v) => { kvStore.set(k, v); } };
const env = { WEB3FORMS_KEY: 'k', RATE_LIMIT: kv };
const req = (body, headers = { 'Content-Type': 'application/json', 'CF-Connecting-IP': '1.2.3.4' }, method = 'POST', path = '/submit') =>
  new Request('https://x.dev' + path, { method, headers, body: method === 'POST' ? body : undefined });
const call = async (...a) => { const r = await w.fetch(req(...a), env); return [r.status, await r.text(), r.headers]; };

// line breaks and tabs survive in the message, not in subject/email
let [st] = await call(JSON.stringify({ subject: 'S\nX', message: 'a\nb\tc\r\u0000d', email: 'e@x\n.de' }));
assert.equal(st, 200);
assert.equal(sent[0].message, 'a\nb\tcd');
assert.equal(sent[0].subject, 'SX');
assert.equal(sent[0].email, 'e@x.de');
// text/plain (what a web page can post without preflight) is refused before parsing and before the rate limit
[st] = await call(JSON.stringify({ subject: 's', message: 'm' }), { 'Content-Type': 'text/plain', 'CF-Connecting-IP': '9.9.9.9' });
assert.equal(st, 415);
assert.equal(kvStore.size, 2);
// no CORS: preflight gets 405 without Allow-Origin
let [s2, , h] = await call(null, { 'Origin': 'https://evil.example' }, 'OPTIONS');
assert.equal(s2, 405); assert.equal(h.get('Access-Control-Allow-Origin'), null);
// invalid payloads do not count against the limit
for (let i = 0; i < 10; i++) await call('{"subject":"","message":""}', { 'Content-Type': 'application/json', 'CF-Connecting-IP': '5.5.5.5' });
assert.equal(kvStore.size, 2);
// 5 per hour, the 6th is refused
for (let i = 0; i < 5; i++) assert.equal((await call('{"subject":"s","message":"m"}', { 'Content-Type': 'application/json', 'CF-Connecting-IP': '7.7.7.7' }))[0], 200);
assert.equal((await call('{"subject":"s","message":"m"}', { 'Content-Type': 'application/json', 'CF-Connecting-IP': '7.7.7.7' }))[0], 429);
assert.equal(kvStore.size, 3);
assert.ok([...kvStore.keys()].every((k) => /^rl:([0-9a-f]{32}|all)$/.test(k)));
// sections become their own fields, a typed header that is not ours stays in the text
sent = [];
await call(JSON.stringify({ subject: 's', message: 'Bug\n\n--- redirect ---\nx\n\n--- Wish ---\nW\n\n--- System ---\nOS\n\n--- Wish ---\nW2\n\n--- Core log (last 60 lines) ---\nl1\nl2\n\nUser-Email: (not provided)' }), { 'Content-Type': 'application/json', 'CF-Connecting-IP': '3.3.3.3' });
assert.equal(sent[0].message, 'Bug\n\n--- redirect ---\nx\n\n--- Wish ---\nW2');
assert.equal(sent[0].Wish, 'W'); assert.equal(sent[0].System, 'OS'); assert.equal(sent[0]['Core log'], 'l1\nl2');
assert.equal(sent[0].redirect, undefined);
const post = (e, ip) => w.fetch(req('{"subject":"s","message":"m"}', { 'Content-Type': 'application/json', 'CF-Connecting-IP': ip }), e);
const full = JSON.stringify({ count: 30, windowStart: Math.floor(Date.now() / 1000) });
const capped = await post({ WEB3FORMS_KEY: 'k', RATE_LIMIT: { get: async (k) => (k === 'rl:all' ? full : null), put: async () => {} } }, '8.8.8.1');
assert.equal(capped.status, 429); assert.equal((await capped.json()).message, 'rate-limited-all');
const keys = [];
const burst = { limit: async ({ key }) => { keys.push(key); return { success: true }; } };
await post({ WEB3FORMS_KEY: 'k', BURST: burst }, '8.8.8.4'); await post({ WEB3FORMS_KEY: 'k', BURST: burst }, '8.8.8.5');
assert.ok(keys[0] !== keys[1] && keys.every((k) => /^rl:[0-9a-f]{32}$/.test(k)));
sent = [];
assert.equal((await post({ WEB3FORMS_KEY: 'k', BURST: { limit: async () => ({ success: false }) } }, '8.8.8.2')).status, 429);
assert.equal(sent.length, 0);
assert.equal((await post({ WEB3FORMS_KEY: 'k', BURST: { limit: async () => { throw new Error('down'); } } }, '8.8.8.3')).status, 200);
sent = [];
await call(JSON.stringify({ subject: 's', message: 'Bug\n\n--- constructor ---\nx', email: 'not an address' }), { 'Content-Type': 'application/json', 'CF-Connecting-IP': '3.3.3.4' });
assert.deepEqual(Object.keys(sent[0]), ['access_key', 'subject', 'from_name', 'message', 'botcheck']);
assert.equal((await call('{}', { 'Content-Type': 'application/json', 'Content-Length': '70000' }))[0], 413);
// KV outage: report still goes through
const broken = { get: async () => { throw new Error('kv down'); }, put: async () => {} };
const r = await w.fetch(req('{"subject":"s","message":"m"}'), { WEB3FORMS_KEY: 'k', RATE_LIMIT: broken });
assert.equal(r.status, 200);
// an unexpected throw still answers JSON with a message
const r2 = await w.fetch({ url: 'not a url' }, env);
assert.equal(r2.status, 500); assert.equal((await r2.json()).message, 'server error');
console.log('worker tests ok');
