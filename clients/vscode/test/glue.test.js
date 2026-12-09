'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const { fakeVscode, loadExtension, Memento } = require('./fake_vscode');

function editor(options = {}) {
  const appRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'bohio-glue-'));
  fs.writeFileSync(path.join(appRoot, 'product.json'), JSON.stringify({ commit: 'b26542a094470aaf60ce086474e7ff20588b3d0f', applicationName: 'code' }));
  return { appRoot, fake: fakeVscode({ appRoot, settings: { path: 'bohio-that-is-not-there' }, ...options }) };
}

test('an editor that does not allow the resolver still gets the commands and the view, and is told why', () => {
  const { appRoot, fake } = editor();
  try {
    fake.workspace.registerRemoteAuthorityResolver = () => {
      throw new Error("API proposal 'resolvers' is not enabled for this extension");
    };
    const context = { globalState: new Memento(), subscriptions: [] };
    loadExtension(fake).activate(context);
    for (const command of ['bohio.connect', 'bohio.connectNewWindow', 'bohio.pair', 'bohio.showKey', 'bohio.forgetHost', 'bohio.showLog']) {
      assert.ok(fake.registered.has(command), command);
    }
    assert.ok(fake.providers.has('bohio.hosts'));
    const warning = fake.shown.find((message) => message.kind === 'warning');
    assert.ok(warning && warning.text.includes('--enable-proposed-api boriken-dev.bohio-remote'), JSON.stringify(fake.shown));
    context.subscriptions.forEach((subscription) => subscription.dispose && subscription.dispose());
  } finally {
    fs.rmSync(appRoot, { recursive: true, force: true });
  }
});

test('a host that was never paired is refused by the resolver with a reason, and connecting with none paired offers to pair', async () => {
  const { appRoot, fake } = editor({ answers: { 'No Bohío host is paired yet.': undefined } });
  try {
    const context = { globalState: new Memento(), subscriptions: [] };
    loadExtension(fake).activate(context);
    await assert.rejects(fake.resolvers.get('bohio').resolve('bohio+nobody', { resolveAttempt: 1 }), (error) => error.kind === 'NotAvailable' && /pair with it first/.test(error.message));
    await assert.rejects(fake.resolvers.get('bohio').resolve('ssh-remote+x', { resolveAttempt: 1 }), /authority/);
    await fake.registered.get('bohio.connect')();
    assert.ok(fake.shown.some((message) => message.text.startsWith('No Bohío host is paired yet.')));
    assert.deepEqual(fake.executed, []);
    context.subscriptions.forEach((subscription) => subscription.dispose && subscription.dispose());
  } finally {
    fs.rmSync(appRoot, { recursive: true, force: true });
  }
});

test('a program that is not there is told as an error of the connect, not a crash', async () => {
  const { appRoot, fake } = editor();
  try {
    const context = { globalState: new Memento(), subscriptions: [] };
    loadExtension(fake).activate(context);
    await context.globalState.update('bohio.hosts', [{ name: 'box', endpoint: 'tcp://127.0.0.1:9', server: '' }]);
    await assert.rejects(fake.resolvers.get('bohio').resolve('bohio+box', { resolveAttempt: 1 }), (error) => error.kind === 'NotAvailable' && error.handled === false);
    assert.ok(fake.output.some((line) => line.includes('[box]')), fake.output.join('\n'));
    context.subscriptions.forEach((subscription) => subscription.dispose && subscription.dispose());
  } finally {
    fs.rmSync(appRoot, { recursive: true, force: true });
  }
});
