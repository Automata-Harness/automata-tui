import { execFileSync } from 'node:child_process';
import path from 'node:path';
import fs from 'node:fs';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const port = process.argv[2];
if (!port) throw new Error('usage: node interactions.mjs PORT');
const base = `http://127.0.0.1:${port}`;
const target = process.env.AUTOMATA_TARGET_DIR || path.join(root, 'target');
const tui = path.join(target, 'debug/automata-tui');
const artifacts = path.join(root, 'tests/tui/artifacts');
fs.mkdirSync(artifacts, { recursive: true });

async function post(body) {
  const res = await fetch(base + '/api/action', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Automata-UI': '1' },
    body: JSON.stringify(body),
  });
  return await res.json();
}
async function state() {
  return await (await fetch(base + '/api/state')).json();
}
async function wait(predicate, timeout = 14000) {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    const snapshot = await state();
    if (predicate(snapshot)) return snapshot;
    await new Promise((r) => setTimeout(r, 40));
  }
  throw new Error('state condition not met');
}
function frame(name, width = 120, height = 36, color = false, style = 'loom', theme = '') {
  const args = [
    '--backend',
    base,
    '--width',
    String(width),
    '--height',
    String(height),
    '--once',
    '--style',
    style,
  ];
  if (theme) args.push('--theme', theme);
  if (color) args.push('--color');
  const env = { ...process.env };
  if (color) delete env.NO_COLOR;
  const out = execFileSync(tui, args, { encoding: 'utf8', env });
  fs.writeFileSync(path.join(artifacts, name), out);
  return out;
}
function assert(condition, message) {
  if (!condition) throw new Error(message || 'assertion failed');
}

await post({ type: 'reset', scenario: 'showcase' });
let text = frame('tui-interaction-showcase.txt');
assert(text.includes('automata / harness') && text.includes('Subagents ('), 'showcase frame');
assert(
  text.includes('Plugin activity') && text.includes('automata-ui'),
  'Automata UI plugin pane projected into TUI sidebar: ' + text.slice(-400),
);
const loomColour = frame('tui-color-loom.ansi', 120, 36, true);
await post({ type: 'set_style', style: 'folio' });
const folioColour = frame('tui-color-folio.ansi', 120, 36, true, 'folio');
assert(loomColour !== folioColour, 'style changes ANSI theme output');
const folioPlain = frame('tui-style-folio.txt', 120, 36, false, 'folio');
assert(
  folioPlain.includes('automata / harness') && !folioPlain.includes('Subagents ('),
  'folio reading layout hides sidebar',
);
const tokyo = frame('tui-color-tokyo.ansi', 120, 36, true, 'loom', 'tokyo-night');
assert(tokyo.includes('38;2;122;162;247'), 'AST syntax keyword colour in Tokyo Night frame');
const mocha = frame('tui-color-mocha.ansi', 120, 36, true, 'loom', 'catppuccin-mocha');
assert(
  tokyo !== mocha && mocha.includes('38;2;137;180;250'),
  'Catppuccin Mocha syntax colours differ',
);
await post({ type: 'set_style', style: 'loom' });

await post({ type: 'new_session' });
const created = await state();
const createdTabs = created.open_sessions || [];
assert(
  createdTabs.length === 6 &&
    createdTabs[createdTabs.length - 1].active &&
    createdTabs[createdTabs.length - 1].id === created.session.id,
  'new session must append an active tab on the right',
);
text = frame('tui-interaction-new-session.txt');
assert(text.includes('● Idle') && text.includes('automata'), 'new session frame');

await post({ type: 'reset', scenario: 'empty' });
await post({ type: 'submit', text: 'Compute a cell now' });
await wait((s) => s.status === 'complete');
text = frame('tui-interaction-prompt.txt');
assert(text.includes('Compute a cell now'), 'prompt user block');
assert(text.includes('computed 42'), 'cell output');
assert(text.includes('Live check'), 'final answer');

await post({ type: 'reset', scenario: 'permission' });
text = frame('tui-interaction-permission-pending.txt');
assert(
  text.includes('Permission pending') && text.includes('[ Approve once ]'),
  'permission pending controls',
);
await post({ type: 'permission_answer', permission: 'perm_demo', decision: 'once' });
await wait((s) => s.status === 'complete');
text = frame('tui-interaction-permission-approved.txt');
assert(
  !text.includes('Permission approved') && !text.includes('Permission pending'),
  'permission answer shows no result',
);

await post({ type: 'reset', scenario: 'showcase' });
await post({ type: 'rerun', cell: 0 });
await wait(
  (s) => s.status === 'complete' && s.transcript.filter((b) => b.type === 'cell').length >= 6,
);
text = frame('tui-interaction-rerun.txt');
assert(text.includes('REPL cell 5') && text.includes('rerun of cell 0'), 'rerun cell frame');

text = frame('tui-interaction-too-small.txt', 40, 10);
assert(text.includes('terminal too small') && text.includes('60x16'), 'too small floor');
console.log('tui interactions: 7 frames passed');
