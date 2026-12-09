'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const { EventEmitter } = require('node:events');
const { PassThrough } = require('node:stream');

const { startSidecar, argsOf, kindOf } = require('../src/sidecar');

const REQUEST = { commit: 'b26542a094470aaf60ce086474e7ff20588b3d0f', quality: 'stable', platform: 'linux', arch: 'x64', flavour: 'vscode' };
const HOST = { name: 'box', endpoint: 'tcp://127.0.0.1:7711', server: 'sha256:aa' };

/** A child process that says what the test makes it say. */
function fakeSpawn(script) {
  const calls = [];
  const spawn = (program, args, options) => {
    const child = new EventEmitter();
    child.stdout = new PassThrough();
    child.stderr = new PassThrough();
    child.killed = false;
    child.kill = () => {
      child.killed = true;
      child.emit('exit', null, 'SIGTERM');
    };
    calls.push({ program, args, options });
    setImmediate(() => script(child));
    return child;
  };
  spawn.calls = calls;
  return spawn;
}

test('the arguments name the host, its key, the server and what the editor needs', () => {
  const args = argsOf(HOST, { ...REQUEST, url: 'https://x/y.tar.gz' }, { acceptLicense: true, upload: 'C:/a b/s.tar.gz', offline: true });
  assert.deepEqual(args.slice(0, 5), ['remote', 'tcp://127.0.0.1:7711', '--server', 'sha256:aa', 'vscode']);
  const flag = (name) => args[args.indexOf(name) + 1];
  assert.equal(flag('--commit'), REQUEST.commit);
  assert.equal(flag('--flavour'), 'vscode');
  assert.equal(flag('--url'), 'https://x/y.tar.gz');
  assert.equal(flag('--upload'), 'C:/a b/s.tar.gz');
  assert.equal(flag('--local'), '127.0.0.1:0');
  assert.ok(args.includes('--accept-license') && args.includes('--offline'));
  // Nothing the caller did not give is passed.
  assert.ok(!argsOf(HOST, REQUEST).includes('--url'));
  assert.ok(!argsOf({ name: 'n', endpoint: 'ws://h' }, REQUEST).includes('--server'));
});

test('the port and the token are read from what the program prints', async () => {
  const logged = [];
  const spawn = fakeSpawn((child) => {
    child.stdout.write('prepared installed\ntoken ');
    child.stdout.write('abc123\r\nlistening 127.0.0.1:40123\n');
  });
  const sidecar = await startSidecar({ path: 'bohio' }, HOST, REQUEST, { spawn, log: (line) => logged.push(line), acceptLicense: true });
  assert.deepEqual([sidecar.host, sidecar.port, sidecar.token, sidecar.prepared], ['127.0.0.1', 40123, 'abc123', 'installed']);
  assert.equal(spawn.calls[0].program, 'bohio');
  assert.ok(!logged.join('\n').includes('abc123'), 'the token is never logged');
  sidecar.stop();
  assert.equal(sidecar.child.killed, true);
});

test('a program that ends before it listens is an error that says why', async () => {
  const spawn = fakeSpawn((child) => {
    child.stderr.write('the host refused: refused: this peer may not do that\n');
    child.emit('exit', 1, null);
  });
  await assert.rejects(startSidecar({ path: 'bohio' }, HOST, REQUEST, { spawn }), (error) => {
    assert.match(error.message, /may not do that/);
    assert.equal(error.kind, 'not-granted');
    return true;
  });
});

test('a program that cannot run, and one that never answers, are errors too', async () => {
  const missing = fakeSpawn((child) => child.emit('error', new Error('spawn bohio ENOENT')));
  await assert.rejects(startSidecar({ path: 'bohio' }, HOST, REQUEST, { spawn: missing }), /could not run/);
  const silent = fakeSpawn(() => {});
  await assert.rejects(startSidecar({ path: 'bohio' }, HOST, REQUEST, { spawn: silent, timeout: 30 }), /did not answer/);
});

test('a listening line with no token is refused, and a later exit is told', async () => {
  const bad = fakeSpawn((child) => child.stdout.write('listening 127.0.0.1:1\n'));
  await assert.rejects(startSidecar({ path: 'bohio' }, HOST, REQUEST, { spawn: bad }), /without a token/);

  let ended = '';
  const spawn = fakeSpawn((child) => {
    child.stdout.write('prepared present\ntoken t\nlistening 127.0.0.1:5\n');
    setTimeout(() => {
      child.stderr.write('the link ended\n');
      child.emit('exit', 1, null);
    }, 20);
  });
  const sidecar = await startSidecar({ path: 'bohio' }, HOST, REQUEST, { spawn, onExit: (reason) => (ended = reason) });
  await new Promise((resolve) => setTimeout(resolve, 80));
  assert.equal(ended, 'the link ended');
  assert.equal(sidecar.port, 5);
});

test('a refusal is told apart by its words', () => {
  assert.equal(kindOf('the host refused: refused: this peer may not open that'), 'not-granted');
  assert.equal(kindOf('the host refused: the permission was taken away: x'), 'not-granted');
  assert.equal(kindOf("the host refused: the server's license terms were not accepted"), 'license');
  assert.equal(kindOf('the host refused: this host does not serve the VS Code server'), 'not-served');
  assert.equal(kindOf('the host could not download the server and no archive was given to send'), 'no-archive');
  assert.equal(kindOf('something else'), 'failed');
});
