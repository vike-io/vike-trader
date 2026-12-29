#!/usr/bin/env bash
# `compare/`'s `vike_direct` engine: this crate's bench target `vike_direct` (`main.rs` beside this file). `--build`
# builds it (`cargo bench --no-run`, the bench profile) and prints its path: the runner's untimed `prepare`, run before
# any pinning, whose path the runner hands back as $VIKE_DIRECT_BIN. Anything else runs that binary with the
# contract's arguments (`compare/README.md`), building it first when $VIKE_DIRECT_BIN names none.
set -euo pipefail
build() {
    (cd "$(dirname "$0")" && cargo bench -p vike-bench --bench vike_direct --no-run --message-format=json) \
        | jq -r 'select(.reason == "compiler-artifact" and .target.name == "vike_direct" and .executable != null) | .executable'
}
if [ "${1-}" = --build ]; then
    build
    exit
fi
bin=${VIKE_DIRECT_BIN:-$(build)}
[ -x "$bin" ] || { echo "vike_direct: no binary at [$bin]" >&2; exit 1; }
exec "$bin" "$@"
