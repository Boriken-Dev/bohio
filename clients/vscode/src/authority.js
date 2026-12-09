'use strict';

// The remote authority of a Bohío host: `bohio+NAME`. The name is what the extension keeps the host under; an editor may
// lowercase an authority, so a name is lowercase letters, digits, dots, underscores and dashes.

const PREFIX = 'bohio';
const NAME = /^[a-z0-9][a-z0-9._-]{0,62}$/;

/** Whether `name` can be a host's name. */
function validName(name) {
  return typeof name === 'string' && NAME.test(name);
}

/** The authority an editor window of host `name` has. */
function authorityOf(name) {
  if (!validName(name)) {
    throw new Error(`"${name}" is not a host name: lowercase letters, digits, ".", "_" and "-"`);
  }
  return `${PREFIX}+${name}`;
}

/** The host name of `authority`, or an error when it is not a Bohío one. */
function parseAuthority(authority) {
  const at = String(authority).indexOf('+');
  if (at < 0 || authority.slice(0, at) !== PREFIX || !validName(authority.slice(at + 1))) {
    throw new Error(`"${authority}" is not a bohio+NAME authority`);
  }
  return authority.slice(at + 1);
}

/** A name for a host that is reached at `endpoint` (`tcp://box.lan:7711`), as a person would type it. */
function nameFromEndpoint(endpoint) {
  const text = String(endpoint).replace(/^[a-z+]+:\/\//i, '');
  const host = text.replace(/^\[([^\]]*)\].*$/, '$1').split(/[/:?#]/)[0];
  const name = host.toLowerCase().replace(/[^a-z0-9._-]/g, '-').replace(/^[^a-z0-9]+/, '');
  return validName(name) ? name : '';
}

module.exports = { PREFIX, validName, authorityOf, parseAuthority, nameFromEndpoint };
