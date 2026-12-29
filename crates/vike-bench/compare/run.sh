#!/usr/bin/env bash
# `compare/`'s runner (`common/run.py`), under the bench's Python: $VIKE_BENCH_PYTHON, the venv holding every
# `engines/*/requirements.txt`. No arguments: the engines and the data sets, nothing run. `compare/README.md`.
exec "${VIKE_BENCH_PYTHON:-python3}" -I "$(dirname "$0")/common/run.py" "$@"
