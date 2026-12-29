// Finds the packages of a project and applies the one-version rule.
// Managed by baseline: no dependencies, and nothing runs on import.
import { readdirSync, readFileSync, realpathSync, statSync } from 'node:fs';
import { basename, dirname, isAbsolute, join, relative, sep } from 'node:path';

const isObject = (value) => typeof value === 'object' && value !== null && !Array.isArray(value);
const hasVersion = (pkg) => typeof pkg.version === 'string' && pkg.version !== '';

const statOf = (path) => statSync(path, { throwIfNoEntry: false });
const isDirectory = (root, dir) => statOf(join(root, dir))?.isDirectory() ?? false;

/** Whether the existing `path`, with every link resolved, is in the real `root`. */
export function isInside(root, path) {
  const rest = relative(realpathSync.native(root), realpathSync.native(path));
  return rest !== '..' && !rest.startsWith(`..${sep}`) && !isAbsolute(rest);
}

// The object in a JSON file, or null with a problem recorded.
function readObject(root, file, problems) {
  if (statOf(join(root, file)) !== undefined && !isInside(root, join(root, file))) {
    problems.push({ file, field: 'outside the project' });
    return null;
  }
  let text;
  try {
    text = readFileSync(join(root, file), 'utf8');
  } catch (error) {
    if (error.code !== 'ENOENT') throw error;
    problems.push({ file, field: 'missing' });
    return null;
  }
  try {
    const value = JSON.parse(text);
    if (isObject(value)) return value;
  } catch (error) {
    if (!(error instanceof SyntaxError)) throw error;
  }
  problems.push({ file, field: 'invalid JSON' });
  return null;
}

// Directories matching a workspace pattern of literal and `*` segments, or null
// for any other pattern, including one that could leave the project. A linked
// directory that resolves outside is added to `outside` and not entered.
function expand(root, pattern, outside) {
  const segments = pattern.split('/').filter((segment) => segment !== '' && segment !== '.');
  if (
    pattern.startsWith('!') ||
    /[{}?[\]\\]/.test(pattern) ||
    /^(\/|[A-Za-z]:)/.test(pattern) ||
    segments.some((s) => s === '..' || (s !== '*' && s.includes('*')))
  ) {
    return null;
  }
  const contained = (path) => {
    if (!isDirectory(root, path)) return false;
    if (isInside(root, join(root, path))) return true;
    outside.add(path);
    return false;
  };
  let dirs = [''];
  for (const segment of segments) {
    dirs = dirs.flatMap((dir) => {
      const names = segment !== '*'
        ? [segment]
        : readdirSync(join(root, dir)).filter((name) => !name.startsWith('.') && name !== 'node_modules');
      return names.map((name) => (dir ? `${dir}/${name}` : name)).filter(contained);
    });
  }
  return dirs;
}

// The package.json files of the workspaces, sorted.
function workspaceFiles(root, pkg, problems) {
  if (pkg.workspaces === undefined) return [];
  const patterns = Array.isArray(pkg.workspaces) ? pkg.workspaces : pkg.workspaces?.packages;
  if (!Array.isArray(patterns) || !patterns.every((pattern) => typeof pattern === 'string')) {
    problems.push({ file: 'package.json', field: 'workspaces' });
    return [];
  }
  const dirs = new Set();
  const outside = new Set();
  for (const pattern of new Set(patterns)) {
    const matches = expand(root, pattern, outside);
    if (matches === null) {
      problems.push({ file: 'package.json', field: `workspaces: unsupported pattern ${pattern}` });
    } else {
      for (const dir of matches) dirs.add(dir);
    }
  }
  for (const dir of [...outside].sort()) {
    problems.push({ file: 'package.json', field: `workspaces: ${dir} is outside the project` });
  }
  // The root is already listed.
  dirs.delete('');
  return [...dirs]
    .sort()
    .map((dir) => `${dir}/package.json`)
    .filter((file) => statOf(join(root, file)) !== undefined);
}

/** The root package.json first, then the workspaces; `file` is relative to `root`. */
export function readPackages(root) {
  const packages = [];
  const problems = [];
  const add = (file) => {
    const pkg = readObject(root, file, problems);
    if (pkg) packages.push({ file, pkg });
    return pkg;
  };
  const rootPackage = add('package.json');
  if (rootPackage) workspaceFiles(root, rootPackage, problems).forEach(add);
  return { packages, problems };
}

export function isPublishable(pkg) {
  return pkg.private !== true;
}

// The fields whose entries are installed with a published package.
const INSTALLED_FIELDS = ['dependencies', 'peerDependencies', 'optionalDependencies'];

/** The match of an `npm:` range: the aliased name, if any, and the range. */
export const npmAlias = (range) => /^npm:(?:((?:@[^/@]+\/)?[^/@]+)@)?(.*)$/.exec(range);

/** Whether `url` is a URL of the GitHub repository `repo` (owner/name), and of nothing else. */
export function namesRepository(url, repo, { ignoreCase = false } = {}) {
  if (typeof url !== 'string') return false;
  const match = /^(?:git\+)?(?:(?:https?|ssh|git):\/\/)?(?:[^/@]+@)?github\.com[/:]([^/#?]+\/[^/#?]+?)(?:\.git)?\/?(?:#.*)?$/i.exec(url);
  if (!match) return false;
  return ignoreCase ? match[1].toLowerCase() === repo.toLowerCase() : match[1] === repo;
}

/**
 * What publishable packages may not contain: a `publishConfig` key other than
 * `access`, which npm would apply as its own setting, an access that does not
 * match `visibility`, and a dependency on a private workspace package.
 */
export function publishProblems(packages, visibility) {
  const problems = [];
  const access = visibility === 'public' ? 'public' : visibility === 'private' ? 'restricted' : undefined;
  const hidden = new Set(
    packages.filter(({ file, pkg }) => file !== 'package.json' && !isPublishable(pkg)).map(({ pkg }) => pkg.name),
  );
  for (const { file, pkg } of packages.filter(({ pkg }) => isPublishable(pkg))) {
    const config = pkg.publishConfig;
    if (config !== undefined && !isObject(config)) {
      problems.push({ file, field: 'publishConfig must be an object' });
    } else {
      for (const [key, value] of Object.entries(config ?? {})) {
        if (key !== 'access') problems.push({ file, field: `publishConfig.${key} is not allowed` });
        else if (access !== undefined && value !== access) {
          problems.push({ file, field: `publishConfig.access must be ${access}` });
        }
      }
    }
    for (const field of INSTALLED_FIELDS) {
      if (!isObject(pkg[field])) continue;
      for (const [key, range] of Object.entries(pkg[field])) {
        const target = (typeof range === 'string' ? npmAlias(range)?.[1] : undefined) ?? key;
        if (hidden.has(target)) {
          problems.push({ file, field: `${pkg.name}: ${field} has the private workspace package ${target}` });
        }
      }
    }
  }
  return problems;
}

// The long, link-free spelling of a path, so that two spellings of one place
// compare (Windows has short 8.3 names). What does not exist keeps its name below
// the nearest directory that does.
function realOf(path) {
  try {
    return realpathSync.native(path);
  } catch (error) {
    if (error.code !== 'ENOENT') throw error;
    const parent = dirname(path);
    return parent === path ? path : join(realOf(parent), basename(path));
  }
}

/** The workspace members in `cargo metadata --no-deps --format-version 1` output. */
export function cargoVersions(metadataText, root) {
  const metadata = JSON.parse(metadataText);
  const isMember = (value) =>
    isObject(value) && typeof value.manifest_path === 'string' && typeof value.version === 'string';
  if (!Array.isArray(metadata?.workspace_members) || !metadata.packages?.every?.(isMember)) {
    throw new Error('not the output of cargo metadata');
  }
  const members = new Set(metadata.workspace_members);
  const base = realOf(root);
  return metadata.packages
    .filter((member) => members.has(member.id))
    .map((member) => ({
      file: relative(base, realOf(member.manifest_path)).split(sep).join('/'),
      version: member.version,
    }));
}

/**
 * One version per repository: every publishable package, the root package if it
 * has a version, and every Cargo member agree with the first of them.
 */
export function versionProblems(packages, cargo) {
  const problems = [];
  const versions = [];
  for (const { file, pkg } of packages) {
    const publishable = isPublishable(pkg);
    if (!publishable && (file !== 'package.json' || pkg.version === undefined)) continue;
    if (hasVersion(pkg)) versions.push({ file, version: pkg.version });
    else problems.push({ file, field: 'version' });
  }
  versions.push(...cargo);
  for (const { file, version } of versions) {
    const expected = versions[0].version;
    if (version !== expected) problems.push({ file, field: `version ${version}, expected ${expected}` });
  }
  return problems;
}
