'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');

const { authorityOf, parseAuthority, validName, nameFromEndpoint } = require('../src/authority');
const { HostStore } = require('../src/hosts');
const { serverRequest, platformOf, archOf, flavourOf, expand } = require('../src/product');

test('an authority is bohio+NAME and nothing else', () => {
  assert.equal(authorityOf('box.lan'), 'bohio+box.lan');
  assert.equal(parseAuthority('bohio+box.lan'), 'box.lan');
  for (const bad of ['ssh-remote+box', 'bohio', 'bohio+', 'bohio+Box', 'bohio+a b', 'bohio+../x', 'bohio+-x']) {
    assert.throws(() => parseAuthority(bad), /authority/, bad);
  }
  assert.throws(() => authorityOf('Box'), /host name/);
  assert.equal(validName('a'), true);
  assert.equal(validName('a'.repeat(64)), false);
});

test('a name comes from an endpoint as a person would type it', () => {
  assert.equal(nameFromEndpoint('tcp://Box.LAN:7711'), 'box.lan');
  assert.equal(nameFromEndpoint('wss://[::1]:443/x'), '');
  assert.equal(nameFromEndpoint('ws://192.0.2.7:80'), '192.0.2.7');
  assert.equal(nameFromEndpoint('pipe://bohio-ab'), 'bohio-ab');
});

class Memory {
  constructor() {
    this.values = new Map();
  }
  get(key, fallback) {
    return this.values.has(key) ? this.values.get(key) : fallback;
  }
  async update(key, value) {
    this.values.set(key, value);
  }
}

test('hosts are kept, replaced and forgotten by name', async () => {
  const store = new HostStore(new Memory());
  assert.deepEqual(store.list(), []);
  await store.put({ name: 'box', endpoint: 'tcp://box:7711', server: 'sha256:aa' });
  await store.put({ name: 'nas', endpoint: 'tcp://nas:7711' });
  await store.put({ name: 'box', endpoint: 'tcp://box:7712', server: 'sha256:bb' });
  assert.deepEqual(store.list().map((host) => host.name).sort(), ['box', 'nas']);
  assert.equal(store.get('box').endpoint, 'tcp://box:7712');
  assert.equal(store.get('nas').server, '');
  assert.equal(await store.forget('box'), true);
  assert.equal(await store.forget('box'), false);
  await assert.rejects(store.put({ name: 'Bad Name', endpoint: 'x' }), /name/);
});

test('the host and the editor decide the server', () => {
  assert.equal(platformOf('linux'), 'linux');
  assert.equal(platformOf('macos'), 'darwin');
  assert.equal(platformOf('windows'), 'win32');
  assert.throws(() => platformOf('freebsd'), /no VS Code server/);
  assert.equal(archOf('x86_64'), 'x64');
  assert.equal(archOf('aarch64'), 'arm64');
  assert.throws(() => archOf('riscv64'), /no VS Code server/);

  const microsoft = { commit: 'b26542a094470aaf60ce086474e7ff20588b3d0f', quality: 'stable', applicationName: 'code', version: '1.149.1' };
  assert.deepEqual(serverRequest(microsoft, { os: 'linux', arch: 'x86_64' }), {
    commit: microsoft.commit,
    quality: 'stable',
    flavour: 'vscode',
    platform: 'linux',
    arch: 'x64',
    url: undefined,
  });

  const codium = { commit: 'c072cf642cbbadabefa22f39c58cc902a8b7427f', applicationName: 'codium', version: '1.143', release: '17232' };
  const request = serverRequest(codium, { os: 'linux', arch: 'aarch64' });
  assert.equal(request.flavour, 'vscodium');
  assert.equal(request.url, 'https://github.com/VSCodium/vscodium/releases/download/1.143.17232/vscodium-reh-linux-arm64-1.143.17232.tar.gz');

  // A setting wins, and the template fills what it names.
  const mirrored = serverRequest(microsoft, { os: 'linux', arch: 'x86_64' }, { url: 'https://mirror.lan/${commit}/${os}-${arch}.tar.gz' });
  assert.equal(mirrored.url, `https://mirror.lan/${microsoft.commit}/linux-x64.tar.gz`);
  assert.equal(flavourOf(microsoft, 'vscodium'), 'vscodium');
  assert.equal(expand('${nope} ${commit}', { commit: 'c' }), '${nope} c');

  assert.throws(() => serverRequest({ applicationName: 'code' }, { os: 'linux', arch: 'x86_64' }), /commit/);
  assert.throws(() => serverRequest({ commit: '../x' }, { os: 'linux', arch: 'x86_64' }), /commit/);
});
