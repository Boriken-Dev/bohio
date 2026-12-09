'use strict';

const childProcess = require('node:child_process');
const { serverArgs } = require('./bohio');

// The sidecar: `bohio remote HOST vscode ...`, which installs and starts the VS Code server on the host and listens on a local
// loopback port that reaches it. It prints `prepared present|installed`, `token TOKEN` and `listening ADDRESS`, and runs until
// the link ends. The extension starts one for each window, hands its port and token to the editor and stops it with the window.

/** What the program's refusal says, in a word the extension can act on. */
function kindOf(text) {
  if (/may not (?:do|open) that|may not use the VS Code|access was revoked|permission was taken away/i.test(text)) {
    return 'not-granted';
  }
  if (/license/i.test(text)) {
    return 'license';
  }
  if (/does not serve the VS Code server|no \[vscode\] root/i.test(text)) {
    return 'not-served';
  }
  if (/no archive was given|could not download/i.test(text)) {
    return 'no-archive';
  }
  if (/server key|not the host|did not prove|pinned/i.test(text)) {
    return 'untrusted';
  }
  return 'failed';
}

/** The argument list of `bohio` for a host and a server request. */
function argsOf(host, request, options = {}) {
  const args = ['remote', host.endpoint, ...serverArgs(host), 'vscode', '--commit', request.commit];
  const flags = [
    ['--quality', request.quality],
    ['--platform', request.platform],
    ['--arch', request.arch],
    ['--flavour', request.flavour],
    ['--url', request.url],
    ['--sha256', request.sha256],
    ['--upload', options.upload],
    ['--local', options.local || '127.0.0.1:0'],
  ];
  for (const [flag, value] of flags) {
    if (value) {
      args.push(flag, value);
    }
  }
  if (options.offline) {
    args.push('--offline');
  }
  if (options.acceptLicense) {
    args.push('--accept-license');
  }
  return args;
}

/**
 * Starts the sidecar and waits until it listens.
 * @param {{path: string, env?: NodeJS.ProcessEnv}} program
 * @param {{name: string, endpoint: string, server?: string}} host
 * @param {object} request quality, platform, arch, flavour, commit, url, sha256 (see product.serverRequest)
 * @param {{acceptLicense?: boolean, upload?: string, offline?: boolean, local?: string, timeout?: number,
 *          spawn?: typeof childProcess.spawn, onExit?: (reason: string) => void, log?: (line: string) => void}} [options]
 * @returns {Promise<{host: string, port: number, token: string, prepared: string, stop: () => void, child: object}>}
 */
function startSidecar(program, host, request, options = {}) {
  const spawn = options.spawn || childProcess.spawn;
  const log = options.log || (() => {});
  const args = argsOf(host, request, options);
  return new Promise((resolve, reject) => {
    const child = spawn(program.path, args, {
      env: { ...process.env, ...program.env },
      windowsHide: true,
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    const said = { prepared: '', token: '', address: '' };
    let errors = '';
    let settled = false;
    let timer;
    const finish = (error, value) => {
      if (settled) {
        return;
      }
      settled = true;
      clearTimeout(timer);
      if (error) {
        try {
          child.kill();
        } catch {
          // already gone
        }
        reject(error);
      } else {
        resolve(value);
      }
    };
    const lines = (stream, each) => {
      let held = '';
      stream.on('data', (chunk) => {
        held += chunk.toString('utf8');
        let at;
        while ((at = held.search(/\r?\n/)) >= 0) {
          each(held.slice(0, at));
          held = held.slice(held.indexOf('\n', at) + 1);
        }
      });
      stream.on('end', () => held && each(held));
    };
    lines(child.stdout, (line) => {
      // The token is never logged.
      log(line.startsWith('token ') ? 'token <hidden>' : line);
      const [word, ...rest] = line.trim().split(/\s+/);
      const value = rest.join(' ');
      if (word === 'prepared') {
        said.prepared = value;
      } else if (word === 'token') {
        said.token = value;
      } else if (word === 'listening') {
        said.address = value;
        const port = Number(value.slice(value.lastIndexOf(':') + 1));
        if (!said.token || !Number.isInteger(port) || port <= 0) {
          finish(new Error(`the program said "listening ${value}" without a token or a port`));
          return;
        }
        finish(undefined, {
          host: value.slice(0, value.lastIndexOf(':')).replace(/^\[|\]$/g, ''),
          port,
          token: said.token,
          prepared: said.prepared,
          child,
          stop: () => child.kill(),
        });
      }
    });
    lines(child.stderr, (line) => {
      log(line);
      errors += `${line}\n`;
    });
    child.on('error', (error) => finish(Object.assign(new Error(`${program.path} could not run: ${error.message}`), { kind: 'failed' })));
    child.on('exit', (code, signal) => {
      const text = errors.trim().split('\n').pop() || `bohio ended (${signal || `status ${code}`})`;
      if (!settled) {
        finish(Object.assign(new Error(text), { kind: kindOf(errors || text), detail: errors.trim() }));
      } else if (options.onExit) {
        options.onExit(text);
      }
    });
    if (options.timeout) {
      timer = setTimeout(() => finish(Object.assign(new Error(`the host did not answer within ${options.timeout} ms`), { kind: 'failed' })), options.timeout);
    }
  });
}

module.exports = { startSidecar, argsOf, kindOf };
