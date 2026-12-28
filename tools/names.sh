#!/bin/bash
# Compares what ftl-resolve and rustc say about each path of a recorded build:
#   tools/names.sh LIBRARY-RECORDS RECORDS WORK-DIRECTORY
# or, with TYPES=1, what ftl-types and rustc say about each local and method call.
# The records are made with record.sh, and the target directories they mention must still exist.
set -e
root=$(realpath "$(dirname "$0")/.."); lib=$(realpath "$1"); records=$(realpath "$2"); work=$(realpath -m "$3")
export T=$root/.toolchain PATH=$root/.toolchain/bin:$PATH
cargo build --release --manifest-path "$root/Cargo.toml" -p ftl-resolve -p ftl-types -p rustc-names
[ -z "$TYPES" ] || export NAMES_TYPES=1
export B=$root/target/release/rustc-names OUT=$work/rustc LD_LIBRARY_PATH=$T/lib RUSTC_ICE=0 RUSTC_BOOTSTRAP=1 STD_ENV_ARCH=x86_64
mkdir -p "$work/rustc" "$work/ftl"
one() {
  id=$(basename "$1" .args); mapfile -d '' -t A < "$1"; cd "${A[0]}"; keep=()
  for a in "${A[@]:1}"; do case "$a" in --emit=*|--error-format=*|--json=*) ;; *) keep+=("$a");; esac; done
  while IFS= read -r l; do export "$l"; done < "${1%.args}.env"
  NAMES_OUT=$OUT/$id $B --sysroot $T "${keep[@]}" --cap-lints allow > "$OUT/$id.log" 2>&1 || echo "rustc failed: $OUT/$id.log"
}
export -f one
ls "$lib"/*.args "$records"/*.args | xargs -P 6 -I{} bash -c 'one {}'
tool=${TYPES:+types}; tool=${tool:-names}
"$root/target/release/ftl-${tool/names/resolve}" "$lib" "$records" "$work/ftl"
python3 -I "$root/tools/compare-$tool.py" "$lib" "$records" "$work"
