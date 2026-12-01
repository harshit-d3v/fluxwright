// Probe: drive a stock Firefox over WebDriver BiDi with no geckodriver, printing every raw
// message, to pin down what a Rust client must expect: the line Firefox prints with its
// WebSocket URL, the session handshake, and the shapes of navigate, script.evaluate (values,
// promises, thrown errors), locateNodes and captureScreenshot.
//
//   node tests/firefox/bidi-probe.mjs [path-to-firefox]
//
// The WebSocket client is hand-written so the handshake carries no Origin header, which
// Firefox's remote agent refuses by default.
import { spawn, spawnSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';

const firefox = process.argv[2] || process.env.FLUXWRIGHT_FIREFOX || 'firefox';
const log = (...args) => console.log('[probe]', ...args);
const show = (label, msg) =>
  log(label, JSON.stringify(msg, (k, v) => (k === 'data' && typeof v === 'string' && v.length > 120 ? `${v.slice(0, 60)}...(${v.length} chars)` : v)));

// Minimal RFC 6455 client: masked text frames out; text, continuation, ping and close in.
function connect(wsUrl) {
  const url = new URL(wsUrl);
  const key = crypto.randomBytes(16).toString('base64');
  return new Promise((resolve, reject) => {
    const req = http.request({
      host: url.hostname,
      port: url.port,
      path: url.pathname + url.search,
      headers: { Connection: 'Upgrade', Upgrade: 'websocket', 'Sec-WebSocket-Key': key, 'Sec-WebSocket-Version': '13' },
    });
    req.on('response', (res) => {
      let body = '';
      res.on('data', (c) => (body += c));
      res.on('end', () => reject(new Error(`handshake refused: HTTP ${res.statusCode} ${JSON.stringify(res.headers)} ${body}`)));
    });
    req.on('error', reject);
    req.on('upgrade', (res, socket) => {
      log('handshake', res.statusCode, JSON.stringify(res.headers));
      let buf = Buffer.alloc(0);
      let fragments = [];
      const handlers = [];
      const sendFrame = (opcode, payload) => {
        const mask = crypto.randomBytes(4);
        const len = payload.length;
        const head = len < 126 ? Buffer.from([0x80 | opcode, 0x80 | len])
          : len < 65536 ? Buffer.from([0x80 | opcode, 0x80 | 126, len >> 8, len & 0xff])
          : Buffer.concat([Buffer.from([0x80 | opcode, 0x80 | 127]), (() => { const b = Buffer.alloc(8); b.writeBigUInt64BE(BigInt(len)); return b; })()]);
        const masked = Buffer.from(payload);
        for (let i = 0; i < masked.length; i++) masked[i] ^= mask[i % 4];
        socket.write(Buffer.concat([head, mask, masked]));
      };
      socket.on('data', (chunk) => {
        buf = Buffer.concat([buf, chunk]);
        for (;;) {
          if (buf.length < 2) return;
          const fin = buf[0] & 0x80;
          const opcode = buf[0] & 0x0f;
          let len = buf[1] & 0x7f;
          let off = 2;
          if (len === 126) { if (buf.length < 4) return; len = buf.readUInt16BE(2); off = 4; }
          else if (len === 127) { if (buf.length < 10) return; len = Number(buf.readBigUInt64BE(2)); off = 10; }
          if (buf.length < off + len) return;
          const payload = buf.subarray(off, off + len);
          buf = buf.subarray(off + len);
          if (opcode === 0x9) { sendFrame(0xa, payload); continue; }
          if (opcode === 0x8) { log('server closed', payload.length >= 2 ? payload.readUInt16BE(0) : ''); continue; }
          if (opcode === 0x1 || opcode === 0x0) {
            fragments.push(Buffer.from(payload));
            if (fin) {
              const text = Buffer.concat(fragments).toString('utf8');
              fragments = [];
              for (const h of handlers) h(JSON.parse(text));
            }
          }
        }
      });
      resolve({
        send: (obj) => sendFrame(0x1, Buffer.from(JSON.stringify(obj))),
        onMessage: (h) => handlers.push(h),
        close: () => { sendFrame(0x8, Buffer.alloc(0)); socket.end(); },
      });
    });
    req.end();
  });
}

function bidi(ws) {
  let nextId = 1;
  const pending = new Map();
  ws.onMessage((msg) => {
    if (msg.type === 'event') return show('event', { method: msg.method });
    const p = pending.get(msg.id);
    if (p) { pending.delete(msg.id); p(msg); } else show('unmatched', msg);
  });
  return (method, params = {}) => {
    const id = nextId++;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error(`timed out: ${method}`)), 15_000);
      pending.set(id, (msg) => { clearTimeout(timer); show(`<- ${method}`, msg); resolve(msg); });
      show(`-> ${method}`, { id, method, params });
      ws.send({ id, method, params });
    });
  };
}

const page = http.createServer((req, res) => {
  res.setHeader('Content-Type', 'text/html');
  res.end('<!doctype html><title>Probe Page</title><button id="b" onclick="this.textContent=\'clicked\'">Click</button><p class="x">one</p><p class="x">two</p>');
});
await new Promise((r) => page.listen(0, '127.0.0.1', r));
const pageUrl = `http://127.0.0.1:${page.address().port}/`;

const version = spawnSync(firefox, ['--version'], { encoding: 'utf8' });
log('firefox', firefox, '|', (version.stdout || '').trim(), (version.stderr || '').trim(), 'status', version.status);

// Under $HOME: a snap-packaged Firefox cannot read profiles in /tmp.
const profile = fs.mkdtempSync(path.join(os.homedir(), 'fluxwright-ff-probe-'));
const child = spawn(firefox, ['--headless', '--remote-debugging-port=0', '--profile', profile, 'about:blank'], {
  stdio: ['ignore', 'pipe', 'pipe'],
});
let exitInfo = null;
child.on('exit', (code, signal) => { exitInfo = { code, signal }; log('firefox exited', code, signal); });

const wsBase = await new Promise((resolve, reject) => {
  const timer = setTimeout(() => reject(new Error('no "WebDriver BiDi listening on" line within 30 s')), 30_000);
  for (const [name, stream] of [['stdout', child.stdout], ['stderr', child.stderr]]) {
    let rest = '';
    stream.on('data', (chunk) => {
      rest += chunk;
      const lines = rest.split(/\r?\n/);
      rest = lines.pop();
      for (const line of lines) {
        log(`firefox ${name}:`, line);
        const m = /WebDriver BiDi listening on (ws:\/\/\S+)/.exec(line);
        if (m) { clearTimeout(timer); resolve(m[1]); }
      }
    });
  }
});
log('ws url', wsBase);

let failed = false;
try {
  const send = bidi(await connect(`${wsBase}/session`));
  await send('session.new', { capabilities: {} });
  const tree = await send('browsingContext.getTree', {});
  const context = tree.result.contexts[0].context;
  await send('browsingContext.navigate', { context, url: pageUrl, wait: 'complete' });
  const target = { context };
  await send('script.evaluate', { expression: 'document.title', target, awaitPromise: false });
  await send('script.evaluate', { expression: '1 + 41', target, awaitPromise: false });
  await send('script.evaluate', { expression: "Promise.resolve('async-ok')", target, awaitPromise: true });
  await send('script.evaluate', { expression: "Promise.resolve('not-awaited')", target, awaitPromise: false });
  await send('script.evaluate', { expression: 'document.title', target }).catch((e) => log('no awaitPromise:', e.message));
  await send('script.evaluate', { expression: "(() => { throw new Error('probe-boom') })()", target, awaitPromise: false });
  await send('script.evaluate', { expression: '({ a: 1, b: [1, "two"], c: null })', target, awaitPromise: false });
  await send('script.evaluate', { expression: 'not valid js (', target, awaitPromise: false });
  await send('browsingContext.locateNodes', { context, locator: { type: 'css', value: 'p.x' } });
  await send('script.callFunction', {
    functionDeclaration: '() => { document.getElementById("b").click(); return document.getElementById("b").textContent; }',
    target,
    awaitPromise: false,
  });
  const shot = await send('browsingContext.captureScreenshot', { context });
  const png = Buffer.from(shot.result?.data || '', 'base64');
  log('screenshot bytes', png.length, 'png magic', png.subarray(0, 8).equals(Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])));
  await send('browsingContext.create', { type: 'tab' });
  await send('session.end', {});
} catch (err) {
  failed = true;
  log('FAILED', err.stack || err.message);
} finally {
  if (!exitInfo) child.kill();
  await new Promise((r) => setTimeout(r, 1000));
  page.close();
  fs.rmSync(profile, { recursive: true, force: true });
}
process.exit(failed ? 1 : 0);
