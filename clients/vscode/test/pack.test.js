'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const zlib = require('node:zlib');

const { pack, files } = require('../tools/pack');

/** The entries of a zip, read back with nothing but the central directory. */
function entriesOf(bytes) {
  const end = bytes.lastIndexOf(Buffer.from([0x50, 0x4b, 0x05, 0x06]));
  const count = bytes.readUInt16LE(end + 10);
  let at = bytes.readUInt32LE(end + 16);
  const entries = new Map();
  for (let index = 0; index < count; index += 1) {
    assert.equal(bytes.readUInt32LE(at), 0x02014b50);
    const [method, crc, packed, size, nameLength, extraLength, commentLength, local] = [
      bytes.readUInt16LE(at + 10),
      bytes.readUInt32LE(at + 16),
      bytes.readUInt32LE(at + 20),
      bytes.readUInt32LE(at + 24),
      bytes.readUInt16LE(at + 28),
      bytes.readUInt16LE(at + 30),
      bytes.readUInt16LE(at + 32),
      bytes.readUInt32LE(at + 42),
    ];
    const name = bytes.toString('utf8', at + 46, at + 46 + nameLength);
    const start = local + 30 + bytes.readUInt16LE(local + 26) + bytes.readUInt16LE(local + 28);
    assert.equal(method, 8);
    const data = zlib.inflateRawSync(bytes.subarray(start, start + packed));
    assert.equal(data.length, size);
    assert.equal(zlib.crc32(data), crc, name);
    entries.set(name, data);
    at += 46 + nameLength + extraLength + commentLength;
  }
  return entries;
}

test('the package holds the manifest, the sources and the VSIX manifest, and is the same every time', () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'bohio-pack-'));
  try {
    const first = pack(path.join(__dirname, '..'), path.join(dir, 'a.vsix'));
    const second = pack(path.join(__dirname, '..'), path.join(dir, 'b.vsix'));
    const bytes = fs.readFileSync(first);
    assert.deepEqual(bytes, fs.readFileSync(second));
    const entries = entriesOf(bytes);
    assert.deepEqual([...entries.keys()], files().map((file) => file.name));
    const manifest = entries.get('extension.vsixmanifest').toString('utf8');
    assert.match(manifest, /Id="bohio-remote" Version="0\.0\.0-alpha\.0" Publisher="boriken-dev"/);
    assert.match(manifest, /EnabledApiProposals" Value="resolvers"/);
    assert.match(manifest, /ExtensionKind" Value="ui"/);
    assert.ok(entries.has('[Content_Types].xml'));
    const code = JSON.parse(entries.get('extension/package.json')).main;
    assert.ok(entries.has(`extension/${code.replace(/^\.\//, '')}`), `${code} is packed`);
    for (const name of ['authority', 'bohio', 'extension', 'hosts', 'product', 'sidecar']) {
      assert.ok(entries.has(`extension/src/${name}.js`), name);
    }
    // Nothing of the tests, and no key or token, is in the package.
    assert.ok([...entries.keys()].every((name) => !name.includes('test') && !/\.(pem|key|pfx)$/.test(name)));
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
