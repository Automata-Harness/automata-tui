// SPDX-License-Identifier: MIT OR Apache-2.0
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import net from 'node:net';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const target = process.env.AUTOMATA_TARGET_DIR || path.join(root, 'target');
const tui = path.join(target, 'debug/automata-tui');
const daemon = path.join(target, 'debug/automatad');
const sandbox = path.join(target, 'debug/automata-sandbox-exec');
const python = process.env.AUTOMATA_PYTHON_PATH || path.join(root, '..', 'automata-base', 'python');

function freePort() {
  return new Promise((resolve, reject) => {
    const server = net.createServer();
    server.on('error', reject);
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address();
      server.close(() => resolve(port));
    });
  });
}

function assert(condition, message) {
  if (!condition) throw new Error(message || 'assertion failed');
}

function waitFor(fn, timeoutMs, label) {
  return new Promise((resolve, reject) => {
    const deadline = Date.now() + timeoutMs;
    const tick = async () => {
      try {
        const value = await fn();
        if (value) return resolve(value);
      } catch {}
      if (Date.now() > deadline) return reject(new Error('timeout waiting for ' + label));
      setTimeout(tick, 40);
    };
    tick();
  });
}

const base = fs.mkdtempSync(path.join(os.tmpdir(), 'automata-multi-ws-'));
const state = path.join(base, 'state');
const wsA = path.join(base, 'wsA');
const wsB = path.join(base, 'wsB');
fs.mkdirSync(state, { recursive: true });
fs.mkdirSync(wsA, { recursive: true });
fs.mkdirSync(wsB, { recursive: true });
const port = await freePort();
const env = {
  ...process.env,
  AUTOMATA_STATE_DIR: state,
  AUTOMATA_PORT: String(port),
  AUTOMATA_DAEMON: daemon,
  AUTOMATA_PYTHON_PATH: python,
  AUTOMATA_SANDBOX_EXEC: sandbox,
  NO_COLOR: '1',
};

function runTui(workspace) {
  return spawnSync(tui, ['--once', '--width', '100', '--height', '30'], {
    cwd: workspace,
    env: { ...env, AUTOMATA_WORKSPACE: workspace },
    encoding: 'utf8',
    timeout: 30000,
  });
}

async function stateFor(focus) {
  const info = JSON.parse(fs.readFileSync(path.join(state, 'server.json'), 'utf8'));
  const headers = focus ? { 'X-Automata-Focus-Workspace': focus } : {};
  const response = await fetch(info.url + '/api/tui/state', { headers });
  assert(response.ok, 'state fetch failed: ' + response.status);
  return response.json();
}

async function action(payload) {
  const info = JSON.parse(fs.readFileSync(path.join(state, 'server.json'), 'utf8'));
  const response = await fetch(info.url + '/api/action', {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      'X-Automata-UI': '1',
      Origin: info.url,
    },
    body: JSON.stringify(payload),
  });
  if (!response.ok) {
    throw new Error('action failed: ' + response.status + ' ' + (await response.text()));
  }
  return response.json();
}

let daemonPid = null;
let failures = 0;
async function test(name, fn) {
  try {
    await fn();
    console.log('ok - ' + name);
  } catch (error) {
    failures += 1;
    console.log('not ok - ' + name + ': ' + (error?.message || error));
  }
}

try {
  await test('a second workspace attaches to the same daemon without restarting it', async () => {
    const first = runTui(wsA);
    assert(first.status === 0, 'first TUI exit ' + first.status + ': ' + first.stderr);
    const before = JSON.parse(fs.readFileSync(path.join(state, 'server.json'), 'utf8'));
    daemonPid = before.pid;
    const second = runTui(wsB);
    assert(second.status === 0, 'second TUI exit ' + second.status + ': ' + second.stderr);
    const after = JSON.parse(fs.readFileSync(path.join(state, 'server.json'), 'utf8'));
    assert(after.pid === before.pid, 'daemon restarted: ' + before.pid + ' -> ' + after.pid);
    const health = await (await fetch(after.url + '/api/health')).json();
    assert(
      health.daemon && health.daemon.multi_workspace === true,
      'health is not multi-workspace',
    );
  });

  await test('every workspace has its own session database and focus view', async () => {
    const all = await stateFor(null);
    assert(all.workspaces.length === 2, 'workspaces: ' + JSON.stringify(all.workspaces));
    assert(all.sessions.length === 2, 'global sessions: ' + JSON.stringify(all.sessions));
    const a = await stateFor(wsA);
    const b = await stateFor(wsB);
    assert(a.sessions.length === 1, 'wsA sessions: ' + JSON.stringify(a.sessions));
    assert(b.sessions.length === 1, 'wsB sessions: ' + JSON.stringify(b.sessions));
    assert(a.sessions[0].workspace === fs.realpathSync(wsA), 'wsA row workspace');
    assert(b.sessions[0].workspace === fs.realpathSync(wsB), 'wsB row workspace');
    assert(
      fs.readdirSync(path.join(wsA, '.automata', 'sessions')).length === 1,
      'wsA event log directory',
    );
    assert(
      fs.readdirSync(path.join(wsB, '.automata', 'sessions')).length === 1,
      'wsB event log directory',
    );
  });

  await test('a daemon restart restores every registered workspace', async () => {
    process.kill(daemonPid, 'SIGTERM');
    const socket = path.join(state, 'run', 'restart.sock');
    try {
      fs.rmSync(socket, { force: true });
    } catch {}
    const restartPort = await freePort();
    const child = spawn(
      daemon,
      ['serve', '--root', wsA, '--socket', socket, '--web-port', String(restartPort)],
      {
        cwd: wsA,
        env: { ...env, AUTOMATA_PORT: String(restartPort) },
        stdio: 'ignore',
      },
    );
    daemonPid = child.pid;
    const info = await waitFor(
      () => {
        try {
          const parsed = JSON.parse(fs.readFileSync(path.join(state, 'server.json'), 'utf8'));
          return parsed.pid === child.pid && parsed.port === restartPort ? parsed : null;
        } catch {
          return null;
        }
      },
      20000,
      'restarted daemon',
    );
    const response = await fetch(info.url + '/api/tui/state');
    const snapshot = await response.json();
    assert(snapshot.workspaces.length === 2, 'restart workspaces: ' + snapshot.workspaces.length);
    assert(snapshot.sessions.length === 2, 'restart sessions: ' + snapshot.sessions.length);
  });

  await test('new_session creates in the requested workspace only', async () => {
    const beforeA = await stateFor(wsA);
    const beforeB = await stateFor(wsB);
    const created = await action({ type: 'new_session', workspace: wsB, title: 'B only' });
    assert(created.sessions.length === 3, 'sessions after create: ' + created.sessions.length);
    const afterA = await stateFor(wsA);
    const afterB = await stateFor(wsB);
    assert(afterA.sessions.length === beforeA.sessions.length, 'wsA grew');
    assert(afterB.sessions.length === beforeB.sessions.length + 1, 'wsB did not grow');
    assert(
      afterB.sessions.some((session) => session.title === 'B only'),
      'wsB missing new session',
    );
  });
} finally {
  if (daemonPid) {
    try {
      process.kill(daemonPid, 'SIGTERM');
    } catch {}
  }
  fs.rmSync(base, { recursive: true, force: true });
  console.log(failures === 0 ? 'multi-workspace: all passed' : failures + ' failed');
  if (failures) process.exit(1);
}
