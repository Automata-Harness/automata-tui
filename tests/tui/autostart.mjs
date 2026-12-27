import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import net from 'node:net';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const target = process.env.AUTOMATA_TARGET_DIR || path.join(root, 'target');
const tui = path.join(target, 'debug/automata-tui');
const cli = path.join(target, 'debug/automata');
const daemon = path.join(target, 'debug/automatad');
const sandbox = path.join(target, 'debug/automata-sandbox-exec');
function resolvePython() {
  if (process.env.AUTOMATA_PYTHON_PATH) return process.env.AUTOMATA_PYTHON_PATH;
  for (const candidate of [
    path.join(root, 'python'),
    path.join(root, '..', 'automata-base', 'python'),
    path.join(root, '..', 'base', 'python'),
    path.join(root, '..', '..', 'components', 'base', 'python'),
  ]) {
    if (fs.existsSync(path.join(candidate, 'automata_runtime'))) return candidate;
  }
  return path.join(root, '..', 'automata-base', 'python');
}

async function freePort() {
  return await new Promise((resolve, reject) => {
    const server = net.createServer();
    server.on('error', reject);
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address();
      server.close(() => resolve(port));
    });
  });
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
function assert(cond, msg) {
  if (!cond) throw new Error(msg || 'assertion failed');
}
function baseEnv(stateDir, port, ws) {
  const env = { ...process.env };
  delete env.AUTOMATA_BACKEND;
  delete env.AUTOMATA_NO_START;
  env.AUTOMATA_STATE_DIR = stateDir;
  env.AUTOMATA_PORT = String(port);
  env.AUTOMATA_WORKSPACE = ws;
  env.AUTOMATA_DAEMON = daemon;
  env.AUTOMATA_PYTHON_PATH = resolvePython();
  env.AUTOMATA_SANDBOX_EXEC = sandbox;
  env.NO_COLOR = '1';
  return env;
}
let passed = 0;
const failures = [];
async function test(name, fn) {
  try {
    await fn();
    passed += 1;
    console.log('ok ' + passed + ' - ' + name);
  } catch (error) {
    failures.push({ name, error: error?.stack || String(error) });
    console.log('not ok - ' + name + ': ' + (error?.message || error));
  }
}

const state1 = fs.mkdtempSync(path.join(os.tmpdir(), 'automata-tui-auto-state-'));
const ws1 = fs.mkdtempSync(path.join(os.tmpdir(), 'automata-tui-auto-ws-'));
const port1 = await freePort();
const env1 = baseEnv(state1, port1, ws1);
const state2 = fs.mkdtempSync(path.join(os.tmpdir(), 'automata-daemon-web-state-'));
const ws2 = fs.mkdtempSync(path.join(os.tmpdir(), 'automata-daemon-web-ws-'));
const port2 = await freePort();
const state3 = fs.mkdtempSync(path.join(os.tmpdir(), 'automata-tui-nostart-state-'));
const ws3 = fs.mkdtempSync(path.join(os.tmpdir(), 'automata-tui-nostart-ws-'));
const port3 = await freePort();
const state4 = fs.mkdtempSync(path.join(os.tmpdir(), 'automata-tui-stale-state-'));
const ws4 = fs.mkdtempSync(path.join(os.tmpdir(), 'automata-tui-stale-ws-'));
const port4 = await freePort();
const env4 = baseEnv(state4, port4, ws4);
let daemon1;
let daemon2;
let daemon4;

try {
  await test('automata-tui with no --backend starts daemon and renders a frame', async () => {
    const result = spawnSync(tui, ['--once', '--width', '100', '--height', '30'], {
      cwd: ws1,
      env: env1,
      encoding: 'utf8',
      timeout: 20000,
    });
    assert(result.status === 0, 'tui exit ' + result.status + ': ' + result.stderr);
    assert(result.stdout.includes('automata /'), 'rendered title');
    assert(result.stdout.includes('System') && result.stdout.includes('Plugins'), 'rendered tabs');
    const discovery = path.join(state1, 'server.json');
    assert(fs.existsSync(discovery), 'daemon published server.json');
    const info = JSON.parse(fs.readFileSync(discovery, 'utf8'));
    assert(info.url === 'http://127.0.0.1:' + port1, 'published URL ' + info.url);
    assert(Number.isInteger(info.pid) && info.pid > 0, 'published pid');
    assert(
      fs.realpathSync(info.workspace) === fs.realpathSync(ws1),
      'published workspace ' + info.workspace,
    );
    const health = await (await fetch(info.url + '/api/health')).json();
    assert(
      health.ok === true && health.service === 'automata-web',
      'health ok: ' + JSON.stringify(health),
    );
    assert(health.url === info.url, 'health reports its own URL');
    assert(health.daemon && health.daemon.workspace, 'health reports daemon workspace');
    assert(
      health.daemon.socket.endsWith(path.join('run', 'automata.sock')),
      'machine socket path ' + health.daemon.socket,
    );
    const page = await fetch(info.url + '/');
    assert(page.status === 200, 'web UI served by daemon');
    const html = await page.text();
    assert(html.includes('<title>Automata</title>') && html.includes('/boot.js'), 'web UI served');
    const boot = await fetch(info.url + '/boot.js');
    assert(boot.status === 200 && (await boot.text()).includes('/app.js'), 'web bootstrap served');
    const app = await fetch(info.url + '/app.js');
    assert(
      app.status === 200 && (await app.text()).includes('app_bg.wasm'),
      'embedded WASM loader served',
    );
    daemon1 = info.pid;
  });

  await test('automata url reads the daemon-published URL', async () => {
    const result = spawnSync(cli, ['url'], {
      cwd: ws1,
      env: env1,
      encoding: 'utf8',
      timeout: 10000,
    });
    assert(result.status === 0, 'cli url exit ' + result.status + ': ' + result.stderr);
    assert(
      result.stdout.trim() === 'http://127.0.0.1:' + port1,
      'url verb printed ' + result.stdout,
    );
  });

  await test('second client attaches to the same machine daemon', async () => {
    const before = JSON.parse(fs.readFileSync(path.join(state1, 'server.json'), 'utf8'));
    const result = spawnSync(tui, ['--once', '--width', '90', '--height', '28'], {
      cwd: ws1,
      env: env1,
      encoding: 'utf8',
      timeout: 20000,
    });
    assert(result.status === 0, 'second tui exit ' + result.status + ': ' + result.stderr);
    const after = JSON.parse(fs.readFileSync(path.join(state1, 'server.json'), 'utf8'));
    assert(after.pid === before.pid, 'same daemon pid: ' + before.pid + ' -> ' + after.pid);
  });

  await test('automatad serve hosts the web UI itself and publishes its URL', async () => {
    const env2 = baseEnv(state2, port2, ws2);
    daemon2 = spawn(
      daemon,
      ['serve', '--root', ws2, '--socket', path.join(state2, 'run', 'automata.sock')],
      {
        cwd: ws2,
        env: env2,
        stdio: ['ignore', 'pipe', 'pipe'],
      },
    );
    let log = '';
    daemon2.stdout.on('data', (d) => {
      log += d;
    });
    daemon2.stderr.on('data', (d) => {
      log += d;
    });
    const discovery = path.join(state2, 'server.json');
    const info = await waitFor(
      () => {
        if (!fs.existsSync(discovery)) return null;
        const parsed = JSON.parse(fs.readFileSync(discovery, 'utf8'));
        return parsed.url === 'http://127.0.0.1:' + port2 ? parsed : null;
      },
      15000,
      'daemon web discovery: ' + log,
    );
    assert(
      info.pid === daemon2.pid,
      'daemon process published itself: ' + info.pid + ' vs ' + daemon2.pid,
    );
    const health = await (await fetch(info.url + '/api/health')).json();
    assert(
      health.url === info.url && health.daemon && health.daemon.workspace,
      'daemon web health: ' + JSON.stringify(health),
    );
    const html = await (await fetch(info.url + '/')).text();
    assert(html.includes('Automata'), 'daemon web serves frontend');
    daemon2.kill('SIGTERM');
    daemon2 = null;
  });

  await test('zero-argument TUI recovers a stale shared socket and serves web from the same daemon', async () => {
    const runDir = path.join(state4, 'run');
    fs.mkdirSync(runDir, { recursive: true });
    const staleSocket = path.join(runDir, 'automata.sock');
    const made = spawnSync(
      'python3',
      [
        '-c',
        'import socket,sys; s=socket.socket(socket.AF_UNIX); s.bind(sys.argv[1])',
        staleSocket,
      ],
      { encoding: 'utf8' },
    );
    assert(made.status === 0 && fs.existsSync(staleSocket), 'stale socket fixture: ' + made.stderr);
    const result = spawnSync(tui, ['--once', '--width', '100', '--height', '30'], {
      cwd: ws4,
      env: env4,
      encoding: 'utf8',
      timeout: 20000,
    });
    assert(result.status === 0, 'tui exit ' + result.status + ': ' + result.stderr);
    assert(result.stdout.includes('automata /'), 'rendered frame after stale cleanup');
    const info = JSON.parse(fs.readFileSync(path.join(state4, 'server.json'), 'utf8'));
    assert(info.url === 'http://127.0.0.1:' + port4, 'published URL ' + info.url);
    assert(fs.existsSync(staleSocket), 'a fresh socket replaced the stale file');
    const health = await (await fetch(info.url + '/api/health')).json();
    assert(
      health.ok === true && health.service === 'automata-web',
      'same daemon serves web: ' + JSON.stringify(health),
    );
    assert(health.daemon.socket === staleSocket, 'daemon uses the shared machine socket');
    const second = spawnSync(tui, ['--once', '--width', '90', '--height', '28'], {
      cwd: ws4,
      env: env4,
      encoding: 'utf8',
      timeout: 20000,
    });
    assert(second.status === 0, 'second client exit ' + second.status + ': ' + second.stderr);
    const again = JSON.parse(fs.readFileSync(path.join(state4, 'server.json'), 'utf8'));
    assert(again.pid === info.pid, 'second client shares pid ' + info.pid + ' -> ' + again.pid);
    daemon4 = info.pid;
  });

  await test('--no-start refuses to launch a daemon when none is running', async () => {
    const env3 = baseEnv(state3, port3, ws3);
    const result = spawnSync(tui, ['--once', '--no-start'], {
      cwd: ws3,
      env: env3,
      encoding: 'utf8',
      timeout: 10000,
    });
    assert(result.status !== 0, 'no-start must fail without a server');
    assert(
      result.stderr.includes('no automata daemon'),
      'refusal names missing daemon: ' + result.stderr,
    );
    assert(!fs.existsSync(path.join(state3, 'server.json')), 'no discovery file created');
  });
} finally {
  if (daemon1) {
    try {
      process.kill(daemon1, 'SIGTERM');
    } catch {}
  }
  if (daemon2) {
    try {
      daemon2.kill('SIGTERM');
    } catch {}
  }
  if (daemon4) {
    try {
      process.kill(daemon4, 'SIGTERM');
    } catch {}
  }
  fs.rmSync(state1, { recursive: true, force: true });
  fs.rmSync(ws1, { recursive: true, force: true });
  fs.rmSync(state2, { recursive: true, force: true });
  fs.rmSync(ws2, { recursive: true, force: true });
  fs.rmSync(state3, { recursive: true, force: true });
  fs.rmSync(ws3, { recursive: true, force: true });
  fs.rmSync(state4, { recursive: true, force: true });
  fs.rmSync(ws4, { recursive: true, force: true });
  console.log('\n' + passed + ' passed, ' + failures.length + ' failed');
  if (failures.length) {
    for (const f of failures) console.log('\n--- ' + f.name + ' ---\n' + f.error);
    process.exit(1);
  }
}
