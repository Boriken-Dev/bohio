'use strict';

// What the host's server has to be: the build of the editor that connects. The editor's own `product.json` names its commit,
// quality and flavour; the host (reached with `bohio remote HOST info`) names its system and architecture.

/** The editor's spelling of a Rust `std::env::consts::OS`. */
function platformOf(os) {
  switch (String(os).toLowerCase()) {
    case 'linux':
      return 'linux';
    case 'macos':
    case 'darwin':
      return 'darwin';
    case 'windows':
    case 'win32':
      return 'win32';
    default:
      throw new Error(`the host runs "${os}", which has no VS Code server`);
  }
}

/** The editor's spelling of a Rust `std::env::consts::ARCH`. */
function archOf(arch) {
  switch (String(arch).toLowerCase()) {
    case 'x86_64':
    case 'x64':
      return 'x64';
    case 'aarch64':
    case 'arm64':
      return 'arm64';
    case 'arm':
    case 'armv7':
    case 'armhf':
      return 'armhf';
    default:
      throw new Error(`the host's "${arch}" processor has no VS Code server`);
  }
}

/** `vscodium` for a VSCodium build, `vscode` for every other; `setting` (`auto`, `vscode`, `vscodium`) decides when it is not `auto`. */
function flavourOf(product, setting) {
  if (setting === 'vscode' || setting === 'vscodium') {
    return setting;
  }
  const names = [product.applicationName, product.nameShort, product.nameLong].join(' ').toLowerCase();
  return /codium/.test(names) ? 'vscodium' : 'vscode';
}

/** The quality of the editor's build: `stable`, `insiders` or `exploration`. */
function qualityOf(product) {
  return ['stable', 'insiders', 'exploration'].includes(product.quality) ? product.quality : 'stable';
}

/** The default address of a server that the host's own default (Microsoft's) does not cover: VSCodium's release of the editor's version. */
const VSCODIUM_TEMPLATE =
  'https://github.com/VSCodium/vscodium/releases/download/${version}.${release}/vscodium-reh-${os}-${arch}-${version}.${release}.tar.gz';

/** `template` with `${commit}`, `${quality}`, `${version}`, `${release}`, `${os}` and `${arch}` replaced. */
function expand(template, values) {
  return template.replace(/\$\{(commit|quality|version|release|os|arch)\}/g, (_, key) => String(values[key] ?? ''));
}

/**
 * The `bohio remote ... vscode` request for an editor and a host.
 * @param {object} product the editor's product.json
 * @param {{os: string, arch: string}} remote what `info` says of the host
 * @param {{flavour?: string, url?: string}} settings `bohio.serverFlavour` and `bohio.serverUrl`
 */
function serverRequest(product, remote, settings = {}) {
  if (typeof product.commit !== 'string' || !/^[0-9a-f]{7,64}$/.test(product.commit)) {
    throw new Error('this editor build names no commit in its product.json: its server cannot be chosen');
  }
  const platform = platformOf(remote.os);
  const arch = archOf(remote.arch);
  const flavour = flavourOf(product, settings.flavour);
  const quality = qualityOf(product);
  const values = {
    commit: product.commit,
    quality,
    version: product.version,
    release: product.release,
    os: platform,
    arch,
  };
  let template = settings.url || '';
  if (!template && flavour === 'vscodium') {
    template = VSCODIUM_TEMPLATE;
  }
  return {
    commit: product.commit,
    quality,
    flavour,
    platform,
    arch,
    url: template ? expand(template, values) : undefined,
  };
}

module.exports = { platformOf, archOf, flavourOf, qualityOf, serverRequest, expand, VSCODIUM_TEMPLATE };
