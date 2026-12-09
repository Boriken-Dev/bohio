'use strict';

const fs = require('node:fs');
const path = require('node:path');
const vscode = require('vscode');

const { authorityOf, parseAuthority, nameFromEndpoint, validName } = require('./authority');
const { HostStore } = require('./hosts');
const { serverRequest } = require('./product');
const bohio = require('./bohio');
const { startSidecar, kindOf } = require('./sidecar');

// The remote window of a Bohío host. `registerRemoteAuthorityResolver` is a proposed API of the editor: the extension declares
// `enabledApiProposals: ["resolvers"]`, and an editor runs it with `--enable-proposed-api boriken-dev.bohio-remote` (or the id in
// `argv.json`), or in a build that allows it (VSCodium, Insiders).

const LICENSE_URL = 'https://aka.ms/vscode-server-license';

/** The program as the settings name it. */
function programOf() {
  const settings = vscode.workspace.getConfiguration('bohio');
  const config = settings.get('config');
  return { path: settings.get('path') || 'bohio', env: config ? { BOHIO_CONFIG: config } : {} };
}

/** The editor's own `product.json`: its commit, quality and flavour decide which server runs. */
function readProduct() {
  const file = path.join(vscode.env.appRoot, 'product.json');
  return JSON.parse(fs.readFileSync(file, 'utf8'));
}

/** The hosts as a tree of the Bohío view. */
class HostsView {
  constructor(store) {
    this.store = store;
    this.changed = new vscode.EventEmitter();
    this.onDidChangeTreeData = this.changed.event;
  }

  refresh() {
    this.changed.fire();
  }

  getTreeItem(host) {
    const item = new vscode.TreeItem(host.name, vscode.TreeItemCollapsibleState.None);
    item.description = host.endpoint;
    item.tooltip = host.server ? `${host.endpoint}\n${host.server}` : host.endpoint;
    item.contextValue = 'bohio.host';
    item.iconPath = new vscode.ThemeIcon('remote');
    item.command = { command: 'bohio.connect', title: 'Connect', arguments: [host] };
    return item;
  }

  getChildren() {
    return this.store.list();
  }
}

function activate(context) {
  const output = vscode.window.createOutputChannel('Bohío');
  const store = new HostStore(context.globalState);
  const view = new HostsView(store);
  /** The sidecar of each open authority: one per window. */
  const sidecars = new Map();
  const stopSidecar = (name) => {
    const old = sidecars.get(name);
    sidecars.delete(name);
    if (old) {
      old.stop();
    }
  };

  /** Whether the person accepted the license of the server they are about to have a host download. */
  async function licenseAccepted(request) {
    const key = `bohio.license.${request.flavour}`;
    if (context.globalState.get(key)) {
      return true;
    }
    const accept = 'Accept';
    const answer = await vscode.window.showWarningMessage(
      `Bohío will have the host download the ${request.flavour === 'vscodium' ? 'VSCodium' : 'VS Code'} server and run it. ` +
        `The server is its vendor's, and its license terms (${LICENSE_URL}) apply to you.`,
      { modal: true },
      accept,
    );
    if (answer !== accept) {
      return false;
    }
    await context.globalState.update(key, true);
    return true;
  }

  async function notGranted(host, error) {
    const copy = 'Copy My Key';
    const retry = 'Retry';
    let id = '';
    try {
      id = await bohio.myId(programOf());
    } catch {
      // the message still stands
    }
    const choice = await vscode.window.showErrorMessage(
      `${host.name} has not granted \`vscode\` to this key${id ? ` (${id})` : ''}: ask its operator to run ` +
        `\`bohio peer approve ${id || 'KEY'} --allow info,vscode --add\`. (${error.message})`,
      copy,
      retry,
    );
    if (choice === copy && id) {
      await vscode.env.clipboard.writeText(id);
    }
    return choice === retry;
  }

  const resolver = {
    async resolve(authority, resolveContext) {
      const name = parseAuthority(authority);
      const host = store.get(name);
      if (!host) {
        throw vscode.RemoteAuthorityResolverError.NotAvailable(`${name} is not a host of this extension: pair with it first`, true);
      }
      // A window that lost its link resolves again: the host's server stays up, so the new sidecar finds it.
      stopSidecar(name);
      const program = programOf();
      const settings = vscode.workspace.getConfiguration('bohio');
      return vscode.window.withProgress(
        { location: vscode.ProgressLocation.Notification, title: `Connecting to ${name}`, cancellable: false },
        async (progress) => {
          for (;;) {
            try {
              progress.report({ message: 'asking the host what it runs' });
              const remote = await bohio.info(program, host);
              const request = serverRequest(readProduct(), remote, { flavour: settings.get('serverFlavour'), url: settings.get('serverUrl') || undefined });
              if (!(await licenseAccepted(request))) {
                throw vscode.RemoteAuthorityResolverError.NotAvailable('the server license was not accepted', true);
              }
              progress.report({ message: 'installing and starting the server' });
              const sidecar = await startSidecar(program, host, request, {
                acceptLicense: true,
                upload: settings.get('serverArchive') || undefined,
                offline: Boolean(settings.get('serverArchive')),
                log: (line) => output.appendLine(`[${name}] ${line}`),
                onExit: (reason) => {
                  if (sidecars.get(name) === sidecar) {
                    sidecars.delete(name);
                    output.appendLine(`[${name}] the link ended: ${reason}`);
                  }
                },
              });
              sidecars.set(name, sidecar);
              return new vscode.ResolvedAuthority(sidecar.host, sidecar.port, sidecar.token);
            } catch (error) {
              if (error && error.constructor === vscode.RemoteAuthorityResolverError) {
                throw error;
              }
              output.appendLine(`[${name}] ${error.message}`);
              if ((error.kind || kindOf(error.message)) === 'not-granted') {
                if (await notGranted(host, error)) {
                  continue;
                }
                throw vscode.RemoteAuthorityResolverError.NotAvailable(error.message, true);
              }
              throw vscode.RemoteAuthorityResolverError.NotAvailable(error.message, false);
            }
          }
        },
      );
    },
  };

  const pick = async (given) => {
    if (given && given.name) {
      return given;
    }
    const hosts = store.list();
    if (hosts.length === 0) {
      await vscode.window.showInformationMessage('No Bohío host is paired yet.', 'Pair with Host...').then((choice) => choice && vscode.commands.executeCommand('bohio.pair'));
      return undefined;
    }
    const chosen = await vscode.window.showQuickPick(hosts.map((host) => ({ label: host.name, description: host.endpoint, host })), { placeHolder: 'Connect to which host?' });
    return chosen && chosen.host;
  };
  const open = (reuseWindow) => async (given) => {
    const host = await pick(given);
    if (host) {
      await vscode.commands.executeCommand('vscode.newWindow', { remoteAuthority: authorityOf(host.name), reuseWindow });
    }
  };

  /** The resolver is a proposed API: an editor that does not allow it refuses here, and the rest of the extension still works. */
  function registerResolver(handler) {
    try {
      return vscode.workspace.registerRemoteAuthorityResolver('bohio', handler);
    } catch (error) {
      output.appendLine(`the remote resolver is not available: ${error.message}`);
      vscode.window.showWarningMessage(
        `Bohío Remote needs the editor's proposed API "resolvers": start it with --enable-proposed-api boriken-dev.bohio-remote (or list the id in argv.json's "enable-proposed-api"), or use VSCodium or Insiders. Pairing and the hosts view work without it.`,
      );
      return { dispose() {} };
    }
  }

  context.subscriptions.push(
    output,
    vscode.window.registerTreeDataProvider('bohio.hosts', view),
    registerResolver(resolver),
    vscode.commands.registerCommand('bohio.connect', open(true)),
    vscode.commands.registerCommand('bohio.connectNewWindow', open(false)),
    vscode.commands.registerCommand('bohio.pair', async () => {
      const endpoint = await vscode.window.showInputBox({ prompt: 'The address the host printed for `bohio pair` (tcp://HOST:PORT, ws://..., wss://...)', ignoreFocusOut: true });
      if (!endpoint) {
        return;
      }
      const pin = await vscode.window.showInputBox({ prompt: 'The PIN the host shows', password: true, ignoreFocusOut: true, validateInput: (text) => (/^\d+$/.test(text) ? undefined : 'digits only') });
      if (!pin) {
        return;
      }
      const suggested = nameFromEndpoint(endpoint);
      const name = await vscode.window.showInputBox({ prompt: 'A name for this host', value: suggested, ignoreFocusOut: true, validateInput: (text) => (validName(text) ? undefined : 'lowercase letters, digits, ".", "_" and "-"') });
      if (!name) {
        return;
      }
      try {
        const paired = await bohio.join(programOf(), endpoint, pin);
        await store.put({ name, endpoint, server: paired.paired });
        view.refresh();
        const copy = 'Copy My Key';
        const choice = await vscode.window.showInformationMessage(
          `Paired with ${name}. Its operator grants this key what it may do: \`bohio peer approve ${paired.peer} --allow info,vscode --add\`.`,
          copy,
        );
        if (choice === copy) {
          await vscode.env.clipboard.writeText(paired.peer);
        }
      } catch (error) {
        output.appendLine(`pairing with ${endpoint}: ${error.message}`);
        vscode.window.showErrorMessage(`Pairing failed: ${error.message}`);
      }
    }),
    vscode.commands.registerCommand('bohio.showKey', async () => {
      try {
        const id = await bohio.myId(programOf());
        const copy = 'Copy';
        if ((await vscode.window.showInformationMessage(`This key: ${id}`, copy)) === copy) {
          await vscode.env.clipboard.writeText(id);
        }
      } catch (error) {
        vscode.window.showErrorMessage(error.message);
      }
    }),
    vscode.commands.registerCommand('bohio.forgetHost', async (given) => {
      const host = await pick(given);
      if (host && (await store.forget(host.name))) {
        stopSidecar(host.name);
        view.refresh();
      }
    }),
    vscode.commands.registerCommand('bohio.showLog', () => output.show()),
    { dispose: () => [...sidecars.keys()].forEach(stopSidecar) },
  );
}

function deactivate() {}

module.exports = { activate, deactivate };
