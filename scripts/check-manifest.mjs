// Asserts the required package.json fields and the one-version rule. Run by
// scripts/check.node.sh; --cargo-metadata reads `cargo metadata` output from stdin.
// Managed by baseline: no dependencies, reads only the project it is in.
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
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

function checkLicenseAndFunding(file, pkg, config) {
  if (pkg.license !== LICENSES[config.visibility]) fail(file, 'license');
  if (pkg.funding !== FUNDING) fail(file, 'funding');
}

function checkPublishable(file, pkg, config) {
  if (!isPublishable(pkg)) return;
  if (typeof pkg.name !== 'string' || !pkg.name.startsWith(SCOPE)) fail(file, 'name');
  checkLicenseAndFunding(file, pkg, config);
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
  for (const { file, pkg } of workspaces) checkPublishable(file, pkg, config);
  for (const { file, field } of publishProblems(packages, config.visibility)) fail(file, field);
  for (const { file, field } of versionProblems(packages, readCargoVersions())) fail(file, field);
}

check();
for (const problem of problems) console.error(problem);
process.exitCode = problems.size > 0 ? 1 : 0;
