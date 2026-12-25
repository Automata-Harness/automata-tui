import { spawn } from 'node:child_process';
import { createInterface } from 'node:readline';
import path from 'node:path';
import fs from 'node:fs';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const port = process.argv[2];
if (!port) throw new Error('usage: node bridge.mjs PORT');
const backend = `http://127.0.0.1:${port}`;
const artifacts = path.join(root, 'tests/tui/artifacts');
fs.mkdirSync(artifacts, { recursive: true });
const target = process.env.AUTOMATA_TARGET_DIR || path.join(root, 'target');
const child = spawn(path.join(target, 'debug/automata-tui'), ['--bridge'], {
  stdio: ['pipe', 'pipe', 'inherit'],
});
const lines = createInterface({ input: child.stdout });
const waiting = [];
lines.on('line', (line) => {
  const resolve = waiting.shift();
  if (resolve) {
    try {
      resolve(JSON.parse(line));
    } catch (error) {
      resolve({ error: String(error) });
    }
  }
});
let nextId = 1;
function call(method, params = {}) {
  return new Promise((resolve, reject) => {
    const id = nextId++;
    waiting.push(resolve);
    child.stdin.write(JSON.stringify({ id, method, params }) + '\n');
    setTimeout(() => reject(new Error(`timeout waiting for ${method}`)), 15000);
  });
}
function assert(cond, msg) {
  if (!cond) throw new Error(msg || 'assertion failed');
}
async function snapshot(modal) {
  const reply = await call('snapshot', modal ? { modal } : {});
  if (reply.error) throw new Error(reply.error);
  return reply.result;
}
async function waitStatus(status) {
  for (let i = 0; i < 120; i++) {
    const snap = await snapshot();
    if (snap.status === status) return snap;
    await new Promise((r) => setTimeout(r, 60));
  }
  throw new Error(`status ${status} not reached`);
}

try {
  const opened = await call('open', { backend, width: 120, height: 40, style: 'loom' });
  if (opened.error) throw new Error(opened.error);
  assert(opened.result.ok === true, 'open ok');
  assert(opened.result.session.startsWith('sess_'), 'session id');
  assert(
    opened.result.text.includes('automata / harness') && opened.result.text.includes('Subagents ('),
    'opened frame',
  );
  assert(
    opened.result.text.includes('Plugin activity') && opened.result.text.includes('Go ui-panels'),
    'plugin pane projected',
  );
  fs.writeFileSync(path.join(artifacts, 'tui-bridge-open.txt'), opened.result.text);

  const help = await snapshot('help');
  assert(help.text.includes('Keyboard shortcuts'), 'help overlay via bridge');
  const palette = await snapshot('palette');
  assert(palette.text.includes('Command palette'), 'palette overlay via bridge');

  const styled = await call('act', { action: { type: 'set_style', style: 'signal' } });
  assert(!styled.error && styled.result.ok, 'style action');

  await call('act', { action: { type: 'reset', scenario: 'empty' } });
  await call('act', { action: { type: 'submit', text: 'Compute a cell now' } });
  const done = await waitStatus('complete');
  assert(done.text.includes('Compute a cell now'), 'user prompt frame');
  assert(done.text.includes('computed 42'), 'cell output frame');
  assert(done.text.includes('Live check'), 'final answer frame');
  fs.writeFileSync(path.join(artifacts, 'tui-bridge-prompt.txt'), done.text);

  await call('act', { action: { type: 'reset', scenario: 'permission' } });
  let permission = await snapshot();
  assert(
    permission.text.includes('Permission pending') && permission.text.includes('[ Approve once ]'),
    'permission pending',
  );
  await call('act', {
    action: { type: 'permission_answer', permission: 'perm_demo', decision: 'once' },
  });
  const approved = await waitStatus('complete');
  assert(!approved.text.includes('Permission approved'), 'permission answer shows no result');
  assert(!approved.text.includes('Permission pending'), 'permission prompt is removed');

  const invalid = await call('unknown-method', {});
  assert(typeof invalid.error === 'string', 'unknown method error');
  const closed = await call('close', {});
  assert(closed.result.ok === true, 'close');
  console.log('tui bridge: 8 checks passed');
} finally {
  child.kill();
}
