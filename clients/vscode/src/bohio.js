'use strict';

const { execFile } = require('node:child_process');

// The `bohio` program as a library of this extension: one function for each command it runs, each returning what the command
// printed. The program holds the keys, the pairing and the grants; the extension holds none of them.

/**
 * Runs `bohio args` to its end.
 * @param {{path: string, env?: NodeJS.ProcessEnv}} program
 * @param {string[]} args
 * @param {{input?: string, timeout?: number}} [options]
 * @returns {Promise<{stdout: string, stderr: string}>}
 */
function run(program, args, options = {}) {
  return new Promise((resolve, reject) => {
    const child = execFile(
      program.path,
      args,
      { env: { ...process.env, ...program.env }, windowsHide: true, timeout: options.timeout ?? 120000, maxBuffer: 1 << 24 },
      (error, stdout, stderr) => {
        if (error) {
          const why = (stderr || stdout || error.message).trim().split(/\r?\n/).pop();
          reject(Object.assign(new Error(why), { stdout, stderr, code: error.code }));
        } else {
          resolve({ stdout, stderr });
        }
      },
    );
    if (options.input !== undefined) {
      child.stdin.end(options.input);
    }
  });
}

/** The id of this user's key, which the host's operator approves. */
async function myId(program) {
  return (await run(program, ['id'])).stdout.trim();
}

/** What the host at `host` says of itself: `{os, arch, ...}`, from `bohio remote ... info`. */
async function info(program, host) {
  const { stdout } = await run(program, ['--format', 'json', 'remote', host.endpoint, ...serverArgs(host), 'info']);
  return JSON.parse(stdout);
}

/** Pairs with the host that shows `pin` at `endpoint`: `{paired: hostId, peer: myId, file}`. The PIN goes in on standard input. */
async function join(program, endpoint, pin) {
  const { stdout } = await run(program, ['--format', 'json', 'join', endpoint], { input: `${pin}\n` });
  return JSON.parse(stdout.trim().split(/\r?\n/).pop());
}

/** The flags that pin the key a host must prove. */
function serverArgs(host) {
  return host.server ? ['--server', host.server] : [];
}

module.exports = { run, myId, info, join, serverArgs };
