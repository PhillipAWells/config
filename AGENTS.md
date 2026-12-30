# config

<!-- >>> baseline -->
## Shared rules

- Do not commit on `main` or `dev`, except the first commit of a new repository. Work in a worktree on a `feature/` or `fix/` branch off `dev`, or a `hotfix/` branch off `main`.
- Use merge commits only. Merge hotfixes into both `main` and `dev`. Remove merged branches and worktrees.
- Merge into `main` only a commit that passed CI. Contributors who are not code owners use pull requests.
- Use Conventional Commits. Add no AI attribution or contributor credits.
- Run `sh scripts/check.sh` and pass it before pushing.
- Never use `--no-verify`, force-push or `git add -A`.
- Create release or dev release tags only when asked.
- Do not hand-edit `CHANGELOG.md`, files listed in `baseline.lock` or text between baseline markers.
- Update `README.md`, `SPEC.md` and `AGENTS.md` in the same change as the code they describe.
- Keep `AGENTS.md` to direct instructions. Point to documents by path.
- Never commit secrets.
- Read `CHANGELOG.md` and `git log` when you need history.
- Read `SPEC.md`, if present, before changing public behaviour.
- Read `docs/CONVENTIONS.md` before releasing, publishing, adding a dependency, or changing licensing, badges or repository settings.

### Node

- Use TypeScript in strict mode, with ESM.
- Use Yarn Berry only.
- Support all Node LTS versions that are not end-of-life.
- Publish only through CI.

### Rust

- Use the latest stable Rust.
- Format with `rustfmt`.
- Treat Clippy warnings as errors.
- Publish nothing to crates.io.
<!-- <<< baseline -->

## Project

Configuration loading with pluggable providers.

- Check: `sh scripts/check.sh`
- Layout: the Rust crate is `crates/config`, the npm package `packages/config`.
- All packages share one version: `[workspace.package] version` in `Cargo.toml` and `version` in each `packages/*/package.json`. Change them together.
- The crate goes to the `pawells` registry (`.cargo/config.toml`), which builds it from a release tag. A published version is permanent, its metadata and README included.
- A crate that is published has `publish = ["pawells"]` (inherited from the workspace) and must be listed in `sources.json` of `PhillipAWells/cargo-registry`; any other member sets `publish = false`. Each published crate keeps its own `LICENSE`, and nothing its build needs lies outside its directory.
- Depend on a crate of another of our repositories by `version` and `registry = "pawells"`, never by `git` or `path`.
- This repository is public: name no private project, host, address or local path in a tracked file.
- Keep behaviour identical in both languages. Add a case to `testdata/vectors/` for every shared behaviour and follow `testdata/README.md`.
- Error messages carry key names, provider names and paths, never values.
- `reference/` is local only and never committed.

## Read on demand

- `README.md`: before changing installation or usage.
- `crates/config/SPEC.md`, `packages/config/SPEC.md`: before changing public behaviour.
