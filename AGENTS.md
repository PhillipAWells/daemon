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

Inter-process communication between Node.js and Python processes.

- Check: `sh scripts/check.sh`. Set `PYTHON` if `python3`, `python` and `py` are not usable.
- Python tests only: `sh scripts/check.project.sh`
- After changing `testdata/vectors/`, run the TypeScript and Python test suites.
- A protocol change updates `SPEC.md` and every codec: `packages/daemon/src/protocol.ts` and `python/src/pawells_daemon/_protocol.py`.
- The Python helper uses the standard library only and ships inside the npm package.
- Keep the version in `packages/daemon/package.json`, `python/pyproject.toml` and `pawells_daemon.__version__` equal.
- `reference/` is ignored by Git and never committed.

## Read on demand

- `README.md`: before changing installation or usage.
- `SPEC.md`: before changing the protocol or `testdata/vectors/`.
- `packages/daemon/SPEC.md`: before changing host behaviour.
- `python/SPEC.md`: before changing the helper.
