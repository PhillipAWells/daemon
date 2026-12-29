#!/bin/sh
# Python checks, run by scripts/check.sh.
set -eu

cd "$(dirname "$0")/.."

# Takes the first candidate that runs: some systems have placeholder commands.
python=
for candidate in "${PYTHON:-}" python3 python py; do
  [ -n "$candidate" ] || continue
  if "$candidate" -c 'import sys; sys.exit(sys.version_info < (3, 11))' >/dev/null 2>&1; then
    python=$candidate
    break
  fi
done
if [ -z "$python" ]; then
  printf 'FAIL: Python 3.11 or later not found (set PYTHON)\n' >&2
  exit 1
fi

export PYTHONDONTWRITEBYTECODE=1
export PYTHONPATH=python/src

# One version per repository. Dev releases stamp only package.json, so compare without the suffix.
"$python" - <<'PY'
import json, sys, tomllib
import pawells_daemon

package = json.load(open("packages/daemon/package.json", encoding="utf-8"))["version"].split("-")[0]
project = tomllib.load(open("python/pyproject.toml", "rb"))["project"]["version"]
if not package == project == pawells_daemon.__version__:
    sys.exit(f"FAIL: versions differ: package.json {package}, pyproject.toml {project}, __version__ {pawells_daemon.__version__}")
PY

"$python" -m unittest discover -s python/tests -t python/tests
