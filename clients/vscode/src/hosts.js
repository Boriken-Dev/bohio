'use strict';

const { validName } = require('./authority');

// The hosts this extension knows, each a name, the endpoint `bohio remote` dials and the id of the key the host proved when
// they were paired (`--server` pins it, so a path that leads elsewhere learns nothing). They are kept in the extension's own
// global state, never in a settings file: the keys and grants are Bohío's own, in its configuration and data directory.

const KEY = 'bohio.hosts';

/** @typedef {{name: string, endpoint: string, server: string}} Host */

class HostStore {
  /** @param {{get(key: string, fallback?: unknown): unknown, update(key: string, value: unknown): Thenable<void>}} memento */
  constructor(memento) {
    this.memento = memento;
  }

  /** @returns {Host[]} */
  list() {
    const kept = this.memento.get(KEY, []);
    return Array.isArray(kept) ? kept.filter((host) => host && validName(host.name)) : [];
  }

  /** @returns {Host | undefined} */
  get(name) {
    return this.list().find((host) => host.name === name);
  }

  /** Adds `host`, or replaces the one of that name. */
  async put(host) {
    if (!validName(host.name) || !host.endpoint) {
      throw new Error('a host needs a name and an endpoint');
    }
    const others = this.list().filter((other) => other.name !== host.name);
    await this.memento.update(KEY, [...others, { name: host.name, endpoint: host.endpoint, server: host.server || '' }]);
  }

  /** Forgets `name`; true when it was known. */
  async forget(name) {
    const all = this.list();
    const rest = all.filter((host) => host.name !== name);
    await this.memento.update(KEY, rest);
    return rest.length !== all.length;
  }
}

module.exports = { HostStore, KEY };
