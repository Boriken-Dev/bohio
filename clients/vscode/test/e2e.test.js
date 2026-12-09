'use strict';

// The extension against a real `bohio` node on loopback: pairing by a PIN, a grant, the server installed from an uploaded
// archive and started, a connection through the sidecar, a second resolve that finds the same server, and a refusal when the
// grant is gone. The editor is a stand-in (`fake_vscode.js`) and the VS Code server is a stand-in program (the Rust crate's
// `vscode_server` example); neither the machine's own editor nor the network is touched.
//
// It needs `bohio` and the stand-in built (`cargo build -p bohio --bin bohio --example vscode_server`), found in `target/debug` of
// this repository or at `BOHIO` and `BOHIO_VSCODE_STANDIN`; without them its tests are skipped, saying so.

const test = require('node:test');
const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const fs = require('node:fs');
const net = require('node:net');
const os = require('node:os');
const path = require('node:path');
const { execFileSync, spawn } = require('node:child_process');

const { fakeVscode, loadExtension, Memento } = require('./fake_vscode');

const EXE = process.platform === 'win32' ? '.exe' : '';
const DEBUG = path.join(__dirname, '..', '..', '..', 'target', 'debug');
const BOHIO = process.env.BOHIO || path.join(DEBUG, `bohio${EXE}`);
const STAND_IN = process.env.BOHIO_VSCODE_STANDIN || path.join(DEBUG, 'examples', `vscode_server${EXE}`);
const COMMIT = '0123456789abcdef0123456789abcdef01234567';

const missing = [BOHIO, STAND_IN].filter((file) => !fs.existsSync(file));
const skip = missing.length ? `not built: ${missing.join(', ')} (cargo build -p bohio --bin bohio --example vscode_server)` : false;

const run = (args, options = {}) =>
  execFileSync(BOHIO, args, { encoding: 'utf8', env: { ...process.env, BOHIO_LOG: 'warn', NO_COLOR: '1', BOHIO_CONFIG: '' }, windowsHide: true, ...options });

/** A server archive: the stand-in under a top folder, as Microsoft's is. */
function makeArchive(dir) {
  const top = path.join(dir, 'stage', 'vscode-server-linux-x64');
  fs.mkdirSync(path.join(top, 'bin'), { recursive: true });
  fs.writeFileSync(path.join(top, 'product.json'), JSON.stringify({ serverApplicationName: 'code-server', commit: COMMIT }));
  fs.copyFileSync(STAND_IN, path.join(top, 'bin', `code-server${EXE}`));
  if (process.platform === 'win32') {
    // As the real `code-server.cmd` reads its arguments: the first is compared as text, so a quoted flag is a syntax error.
    const script = [
      '@echo off',
      'setlocal',
      'set HERE=%~dp0',
      'set _FIRST_ARG=%1',
      'if "%_FIRST_ARG:~0,9%"=="--inspect" (',
      '\tshift',
      ')',
      ':loop1',
      'if "%~1"=="" goto after_loop',
      'set RESTVAR=%RESTVAR% %1',
      'shift',
      'goto loop1',
      ':after_loop',
      '"%HERE%code-server.exe" %RESTVAR%',
      'endlocal & exit /b %errorlevel%',
      '',
    ].join('\r\n');
    fs.writeFileSync(path.join(top, 'bin', 'code-server.cmd'), script);
  }
  // `tar` runs in the stage with relative names: a drive letter in an argument is read by GNU tar as a host.
  execFileSync('tar', ['-czf', '../server.tar.gz', 'vscode-server-linux-x64'], { cwd: path.join(dir, 'stage') });
  return path.join(dir, 'stage', '..', 'server.tar.gz');
}

/** Makes `dir` one only its owner, SYSTEM and the administrators may change, as Bohio requires of a folder with a configuration layer. */
function makePrivate(dir) {
  if (process.platform === 'win32') {
    const me = `${process.env.USERDOMAIN || '.'}\\${os.userInfo().username}`;
    execFileSync('icacls', [dir, '/inheritance:r', '/grant:r', `${me}:(OI)(CI)F`, '*S-1-5-18:(OI)(CI)F', '*S-1-5-32-544:(OI)(CI)F'], { stdio: 'ignore' });
  }
  return dir;
}

const toml = (file) => `'${file}'`;

/** What a server answers `GET /version` with, asked through `port`. */
function version(port) {
  return new Promise((resolve, reject) => {
    const socket = net.connect(port, '127.0.0.1', () => socket.write('GET /version HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n'));
    let text = '';
    socket.on('data', (chunk) => (text += chunk));
    socket.on('close', () => resolve(text));
    socket.on('error', reject);
    setTimeout(() => socket.destroy(new Error('no answer')), 20000).unref();
  });
}

/** A line the child prints, waited for. */
function line(child, prefix, ms = 60000) {
  return new Promise((resolve, reject) => {
    let held = '';
    const timer = setTimeout(() => reject(new Error(`no "${prefix}" line: ${held}`)), ms);
    let said = '';
    child.stderr.on('data', (chunk) => (said += chunk));
    child.stdout.on('data', (chunk) => {
      held += chunk;
      const found = held.split(/\r?\n/).find((text) => text.startsWith(prefix));
      if (found) {
        clearTimeout(timer);
        resolve(found.slice(prefix.length).trim());
      }
    });
    child.on('exit', () => reject(new Error(`ended before "${prefix}": ${held} ${said}`)));
  });
}

test('pair, grant, connect, reconnect and be refused, against a real node', { skip, timeout: 300000 }, async (t) => {
  const dir = makePrivate(fs.mkdtempSync(path.join(os.tmpdir(), 'bohio-ext-')));
  const host = path.join(dir, 'host.cfg');
  const client = path.join(dir, 'client.cfg');
  for (const [file, name] of [[host, 'host'], [client, 'client']]) {
    fs.writeFileSync(file, `[service]\nname = "${name}"\ndata_dir = ${toml(path.join(dir, `${name}-data`))}\n[link]\nrecheck = "1s"\n`);
  }
  let serving;
  t.after(() => {
    if (serving) {
      serving.kill();
    }
    // The node ends its servers with it; a moment lets Windows release the folder.
    setTimeout(() => fs.rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 }), 500).unref();
  });
  try {
    run(['id', '--config', client]);
  } catch (error) {
    // A temporary folder another account may change is refused for a layer; the check is Bohío's, not this extension's.
    t.skip(`the machine's temporary folder is not private enough for a configuration layer: ${error.stderr || error.message}`);
    return;
  }
  const clientId = run(['id', '--config', client]).trim();
  const archive = makeArchive(dir);
  assert.ok(fs.statSync(archive).size > 0);

  serving = spawn(BOHIO, ['serve', '--config', host, '--listen', 'tcp://127.0.0.1:0'], { env: { ...process.env, BOHIO_LOG: 'warn', BOHIO_CONFIG: '' }, windowsHide: true });
  const endpoint = await line(serving, 'listening ');
  assert.match(endpoint, /^tcp:\/\/127\.0\.0\.1:\d+$/);

  const appRoot = path.join(dir, 'app');
  fs.mkdirSync(appRoot);
  fs.writeFileSync(path.join(appRoot, 'product.json'), JSON.stringify({ commit: COMMIT, quality: 'stable', applicationName: 'code', version: '1.149.1' }));

  // The pairing asks the host for a PIN as an operator would, and the extension's command joins with it.
  const door = spawn(BOHIO, ['pair', '--config', host, '--timeout', '120s'], { env: { ...process.env, BOHIO_LOG: 'warn', BOHIO_CONFIG: '' }, windowsHide: true });
  t.after(() => door.kill());
  const pin = await line(door, 'pin ');

  const fake = fakeVscode({
    appRoot,
    settings: { path: BOHIO, config: client, serverArchive: archive, serverFlavour: 'auto' },
    answers: {
      'The address the host printed': endpoint,
      'The PIN the host shows': pin,
      'A name for this host': 'box',
      'license terms': 'Accept',
    },
  });
  const extension = loadExtension(fake);
  const context = { globalState: new Memento(), subscriptions: [] };
  extension.activate(context);
  t.after(() => context.subscriptions.forEach((subscription) => subscription.dispose && subscription.dispose()));

  await fake.registered.get('bohio.pair')();
  assert.ok(fake.shown.some((message) => message.text.startsWith('Paired with box') && message.text.includes(clientId)), JSON.stringify(fake.shown));
  const stored = fake.providers.get('bohio.hosts').getChildren();
  assert.equal(stored.length, 1);
  assert.equal(stored[0].name, 'box');
  assert.match(stored[0].server, /^sha256:/);

  // Paired and not yet granted: the connect says whose key to approve, with no server started.
  const resolver = fake.resolvers.get('bohio');
  await assert.rejects(resolver.resolve('bohio+box', { resolveAttempt: 1 }), (error) => error.kind === 'NotAvailable');
  const refusal = fake.shown.filter((message) => message.kind === 'error').pop();
  assert.ok(refusal && refusal.text.includes('has not granted `vscode`') && refusal.text.includes(clientId), JSON.stringify(refusal));

  // The operator grants it.
  run(['peer', 'approve', clientId, '--allow', 'info,vscode', '--config', host]);
  const first = await resolver.resolve('bohio+box', { resolveAttempt: 1 });
  assert.equal(first.host, '127.0.0.1');
  assert.ok(first.port > 0 && first.connectionToken.length >= 32);
  const first_answer = await version(first.port);
  assert.ok(first_answer.includes(COMMIT), first_answer);
  assert.ok(!fake.output.join('\n').includes(first.connectionToken), 'the token is never logged');
  const licenses = fake.shown.filter((message) => message.kind === 'warning');
  assert.equal(licenses.length, 1, 'the license is asked once');

  // After a drop the editor resolves again: the same server, found running, with the same token; no license again.
  const second = await resolver.resolve('bohio+box', { resolveAttempt: 2 });
  assert.equal(second.connectionToken, first.connectionToken);
  assert.ok((await version(second.port)).includes(COMMIT));
  assert.equal(fake.shown.filter((message) => message.kind === 'warning').length, 1);
  assert.ok(fake.output.some((text) => text.includes('prepared present')), fake.output.join('\n'));

  // The connect command opens the window of the authority.
  await fake.registered.get('bohio.connect')(stored[0]);
  assert.deepEqual(fake.executed.pop(), { id: 'vscode.newWindow', args: [{ remoteAuthority: 'bohio+box', reuseWindow: true }] });

  // A grant taken away is a refusal again.
  run(['peer', 'approve', clientId, '--allow', 'info', '--config', host]);
  fake.shown.length = 0;
  await new Promise((resolve) => setTimeout(resolve, 2500));
  let lastError;
  await assert.rejects(resolver.resolve('bohio+box', { resolveAttempt: 3 }), (error) => ((lastError = error), error.kind === 'NotAvailable'));
  const why = `${lastError && lastError.message} :: ${fake.output.slice(-6).join(" | ")}`;
  assert.ok(fake.shown.some((message) => message.kind === 'error' && message.text.includes('has not granted `vscode`')), why);

  // The key's id is shown on request, and a host is forgotten.
  await fake.registered.get('bohio.showKey')();
  assert.ok(fake.shown.some((message) => message.text === `This key: ${clientId}`));
  await fake.registered.get('bohio.forgetHost')(stored[0]);
  assert.equal(fake.providers.get('bohio.hosts').getChildren().length, 0);
});

test('the archive the test makes is the one a host can check', { skip }, () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'bohio-ext-archive-'));
  try {
    const archive = makeArchive(dir);
    const digest = crypto.createHash('sha256').update(fs.readFileSync(archive)).digest('hex');
    assert.match(digest, /^[0-9a-f]{64}$/);
    assert.match(execFileSync('tar', ['-tzf', 'server.tar.gz'], { cwd: dir, encoding: 'utf8' }), /vscode-server-linux-x64\/product\.json/);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
