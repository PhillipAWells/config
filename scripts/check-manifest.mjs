// Asserts the required package.json fields and the one-version rule. Run by
// scripts/check.node.sh; --cargo-metadata reads `cargo metadata` output from stdin.
// Managed by baseline: no dependencies, reads only the project it is in.
import { lstatSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import {
  cargoVersions,
  isPublishable,
  namesRepository,
  publishProblems,
  readPackages,
  versionProblems,
} from './packages.mjs';

const FUNDING = 'https://github.com/sponsors/PhillipAWells';
const SCOPE = '@pawells/';
const SCRIPTS = ['format:check', 'lint', 'build', 'test'];
const LICENSES = { public: 'MIT', private: 'UNLICENSED' };
// What .baseline.json `licenses` may declare for a package of a public repository.
const LICENSE_OVERRIDES = ['Apache-2.0'];

const root = fileURLToPath(new URL('..', import.meta.url));
const problems = new Set();
const fail = (file, field) => problems.add(`FAIL: ${file}: ${field}`);
const isObject = (value) => typeof value === 'object' && value !== null && !Array.isArray(value);

function readConfig() {
  const file = '.baseline.json';
  let text;
  try {
    text = readFileSync(join(root, file), 'utf8');
  } catch (error) {
    if (error.code !== 'ENOENT') throw error;
    fail(file, 'missing');
    return null;
  }
  try {
    const value = JSON.parse(text);
    if (isObject(value)) return value;
  } catch (error) {
    if (!(error instanceof SyntaxError)) throw error;
  }
  fail(file, 'invalid JSON');
  return null;
}

function readCargoVersions() {
  if (!process.argv.includes('--cargo-metadata')) return [];
  const metadata = readFileSync(0, 'utf8');
  try {
    return cargoVersions(metadata, root);
  } catch (error) {
    fail('cargo metadata', error instanceof SyntaxError ? 'invalid JSON' : error.message);
    return [];
  }
}

// The declared overrides, keyed by the package.json they apply to.
function readOverrides(config) {
  const { licenses = {} } = config;
  if (!isObject(licenses)) {
    fail('.baseline.json', 'licenses');
    return new Map();
  }
  const entries = Object.entries(licenses);
  if (entries.length > 0 && config.visibility !== 'public') fail('.baseline.json', 'licenses');
  for (const [dir, license] of entries) {
    if (!LICENSE_OVERRIDES.includes(license)) fail('.baseline.json', `licenses.${dir}`);
  }
  return new Map(entries.map(([dir, license]) => [`${dir}/package.json`, license]));
}

// A package under another licence than the repository's carries its own texts.
// npm always packs LICENSE, but NOTICE only when `files` allows it.
function checkLicenseFiles(file, pkg) {
  const stat = (name) => lstatSync(join(root, dirname(file), name), { throwIfNoEntry: false });
  if (!stat('LICENSE')?.isFile()) fail(file, 'LICENSE missing');
  const notice = stat('NOTICE');
  if (!notice) return;
  if (!notice.isFile()) fail(file, 'NOTICE is not a file');
  else if (pkg.files !== undefined && !(Array.isArray(pkg.files) && pkg.files.includes('NOTICE'))) {
    fail(file, 'files must list NOTICE');
  }
}

function checkLicenseAndFunding(file, pkg, config, license = LICENSES[config.visibility]) {
  if (pkg.license !== license) fail(file, 'license');
  if (pkg.funding !== FUNDING) fail(file, 'funding');
}

function checkPublishable(file, pkg, config, override) {
  if (!isPublishable(pkg)) return;
  if (typeof pkg.name !== 'string' || !pkg.name.startsWith(SCOPE)) fail(file, 'name');
  checkLicenseAndFunding(file, pkg, config, override);
  if (override !== undefined) checkLicenseFiles(file, pkg);
  const url = typeof pkg.repository === 'string' ? pkg.repository : pkg.repository?.url;
  if (!namesRepository(url, String(config.repo), { ignoreCase: true })) fail(file, 'repository');
}

function checkRoot(pkg, config) {
  checkLicenseAndFunding('package.json', pkg, config);
  const yarn = typeof pkg.packageManager === 'string' ? /^yarn@(\d+)\./.exec(pkg.packageManager) : null;
  if (!yarn || Number(yarn[1]) < 2) fail('package.json', 'packageManager');
  for (const script of SCRIPTS) {
    if (typeof pkg.scripts?.[script] !== 'string') fail('package.json', `scripts.${script}`);
  }
  checkPublishable('package.json', pkg, config);
}

function check() {
  const config = readConfig();
  const overrides = config ? readOverrides(config) : new Map();
  if (config) {
    if (!Object.hasOwn(LICENSES, config.visibility)) fail('.baseline.json', 'visibility');
    if (typeof config.repo !== 'string' || !config.repo.includes('/')) fail('.baseline.json', 'repo');
  }
  const configValid = problems.size === 0;
  const { packages, problems: unread } = readPackages(root);
  for (const { file, field } of unread) fail(file, field);
  const [first, ...workspaces] = packages;
  if (!configValid || first?.file !== 'package.json') return;

  checkRoot(first.pkg, config);
  for (const { file, pkg } of workspaces) checkPublishable(file, pkg, config, overrides.get(file));
  // An entry that applies to nothing is a mistake or left over.
  const publishable = new Set(workspaces.filter(({ pkg }) => isPublishable(pkg)).map(({ file }) => file));
  for (const file of overrides.keys()) {
    if (!publishable.has(file)) {
      fail('.baseline.json', `licenses.${dirname(file)}: not a publishable workspace package`);
    }
  }
  for (const { file, field } of publishProblems(packages, config.visibility)) fail(file, field);
  for (const { file, field } of versionProblems(packages, readCargoVersions())) fail(file, field);
}

check();
for (const problem of problems) console.error(problem);
process.exitCode = problems.size > 0 ? 1 : 0;
