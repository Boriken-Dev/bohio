'use strict';

// A stand-in for the `vscode` module, enough for `src/extension.js` to run in Node: what the extension asks of the editor is
// recorded, and what a person would answer is what the test says.

const Module = require('node:module');
const path = require('node:path');

class EventEmitter {
  constructor() {
    this.listeners = [];
    this.event = (listener) => {
      this.listeners.push(listener);
      return { dispose() {} };
    };
  }
  fire(value) {
    this.listeners.forEach((listener) => listener(value));
  }
}

class RemoteAuthorityResolverError extends Error {
  static NotAvailable(message, handled) {
    return Object.assign(new RemoteAuthorityResolverError(message), { kind: 'NotAvailable', handled });
  }
  static TemporarilyNotAvailable(message) {
    return Object.assign(new RemoteAuthorityResolverError(message), { kind: 'TemporarilyNotAvailable' });
  }
}

class ResolvedAuthority {
  constructor(host, port, connectionToken) {
    Object.assign(this, { host, port, connectionToken });
  }
}

/**
 * @param {{settings?: Record<string, unknown>, appRoot: string, answers?: Record<string, unknown>}} options
 * `answers`: what the person types or picks, by prompt text fragment; a function is called with the prompt.
 */
function fakeVscode(options) {
  const shown = [];
  const commands = new Map();
  const executed = [];
  const clipboard = { text: '' };
  const answer = (kind, text, fallback) => {
    shown.push({ kind, text });
    for (const [fragment, value] of Object.entries(options.answers || {})) {
      if (String(text).includes(fragment)) {
        return typeof value === 'function' ? value(text) : value;
      }
    }
    return fallback;
  };
  const vscode = {
    shown,
    registered: commands,
    executed,
    clipboard,
    resolvers: new Map(),
    providers: new Map(),
    output: [],
    EventEmitter,
    RemoteAuthorityResolverError,
    ResolvedAuthority,
    ThemeIcon: class {
      constructor(id) {
        this.id = id;
      }
    },
    TreeItem: class {
      constructor(label, state) {
        Object.assign(this, { label, collapsibleState: state });
      }
    },
    TreeItemCollapsibleState: { None: 0 },
    ProgressLocation: { Notification: 15 },
    env: { appRoot: options.appRoot, clipboard: { writeText: async (text) => (clipboard.text = text) } },
    window: {
      createOutputChannel: () => ({
        appendLine: (line) => vscode.output.push(line),
        show() {},
        dispose() {},
      }),
      registerTreeDataProvider: (id, provider) => {
        vscode.providers.set(id, provider);
        return { dispose() {} };
      },
      withProgress: async (_options, task) => task({ report() {} }),
      showWarningMessage: async (text, ...rest) => answer('warning', text, undefined, rest),
      showErrorMessage: async (text) => answer('error', text, undefined),
      showInformationMessage: async (text) => answer('information', text, undefined),
      showInputBox: async (input) => answer('input', input.prompt, undefined),
      showQuickPick: async (items) => answer('pick', 'quick pick', items[0]),
    },
    workspace: {
      getConfiguration: () => ({ get: (key) => (options.settings || {})[key] }),
      registerRemoteAuthorityResolver: (scheme, resolver) => {
        vscode.resolvers.set(scheme, resolver);
        return { dispose() {} };
      },
    },
    commands: {
      registerCommand: (id, run) => {
        commands.set(id, run);
        return { dispose() {} };
      },
      executeCommand: async (id, ...args) => {
        executed.push({ id, args });
        return commands.has(id) ? commands.get(id)(...args) : undefined;
      },
    },
  };
  return vscode;
}

/** Loads `src/extension.js` with `fake` as the `vscode` module. */
function loadExtension(fake) {
  const target = path.join(__dirname, '..', 'src', 'extension.js');
  const original = Module._load;
  Module._load = function load(request, ...rest) {
    return request === 'vscode' ? fake : original.call(this, request, ...rest);
  };
  delete require.cache[target];
  try {
    return require(target);
  } finally {
    Module._load = original;
  }
}

class Memento {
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

module.exports = { fakeVscode, loadExtension, Memento };
