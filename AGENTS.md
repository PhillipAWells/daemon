# daemon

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

Inter-process communication between a Node.js or Rust host and a Python worker.

- Check: `sh scripts/check.sh`. Set `PYTHON` if `python3`, `python` and `py` are not usable.
- Python tests only: `sh scripts/check.project.sh`
- Rust tests only: `sh scripts/check.rust.sh`
- After changing `testdata/vectors/`, run the TypeScript, Rust and Python test suites.
- A protocol change updates `SPEC.md` and every codec: `packages/daemon/src/protocol.ts`, `crates/daemon/src/protocol.rs` and `python/src/pawells_daemon/_protocol.py`.
- A change of host behaviour applies to both hosts and their `SPEC.md`.
- The Python helper uses the standard library only and ships inside the npm package.
- Keep the version in `Cargo.toml` (`[workspace.package]`), `packages/daemon/package.json`, `python/pyproject.toml` and `pawells_daemon.__version__` equal.
- The crate goes to the `pawells` registry (`.cargo/config.toml`), which builds it from a release tag. A published version is permanent, its metadata and README included.
- A crate that is published has `publish = ["pawells"]` and must be listed in `sources.json` of `PhillipAWells/cargo-registry`; any other member sets `publish = false`. Nothing its build needs lies outside its directory.
- Rust tests that read files outside the crate go under `crates/daemon/tests/`, which the published crate excludes.
- This repository is public: name no private project, host, address or local path in a tracked file.
- `reference/` is ignored by Git and never committed.

## Read on demand

- `README.md`: before changing installation or usage.
- `SPEC.md`: before changing the protocol or `testdata/vectors/`.
- `packages/daemon/SPEC.md`, `crates/daemon/SPEC.md`: before changing host behaviour.
- `python/SPEC.md`: before changing the helper.
