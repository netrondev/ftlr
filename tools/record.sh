#!/bin/bash
# Records every rustc call of a build, for ftl-expand, ftl-resolve and names.sh:
#   tools/record.sh DIRECTORY cargo build --release
# Use a new CARGO_TARGET_DIR, since cargo does not call rustc for what is already built.
if [ -z "$FTL_RECORD" ]; then
  mkdir -p "$1"; export FTL_RECORD=$(realpath "$1"); shift
  RUSTC_WRAPPER=$(realpath "$0") exec "$@"
fi
rustc=$1; shift
"$rustc" "$@"; r=$?
[[ "$*" == *"--crate-name "* && "$*" != *"--crate-name ___"* ]] || exit $r
keep=()
for a in "$@"; do
  [ "$prev" = --crate-name ] && name=$a
  prev=$a
  case "$a" in --emit=*|--error-format=*|--json=*) ;; *) keep+=("$a");; esac
done
out=$FTL_RECORD/$name-$$
printf '%s\0' "$PWD" "$@" > "$out.args"
env | grep -E '^(CARGO_|OUT_DIR|STD_ENV)' > "$out.env"
RUSTC_BOOTSTRAP=1 "$rustc" "${keep[@]}" -Zunpretty=expanded > "$out.rs" 2> "$out.err"
exit $r
