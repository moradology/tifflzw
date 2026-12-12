#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ -n "${LIBTIFF_PREFIX:-}" ]]; then
  export PKG_CONFIG_PATH="$LIBTIFF_PREFIX/lib/pkgconfig:$LIBTIFF_PREFIX/lib64/pkgconfig:${PKG_CONFIG_PATH:-}"
  export LD_LIBRARY_PATH="$LIBTIFF_PREFIX/lib:$LIBTIFF_PREFIX/lib64:${LD_LIBRARY_PATH:-}"
fi
test "$(pkg-config --modversion libtiff-4)" = "$(cat oracle/LIBTIFF_VERSION)"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cc -std=c11 -Wall -Wextra -Werror oracle/generate.c $(pkg-config --cflags --libs libtiff-4) -o "$tmp/gen"
(cd "$tmp" && ./gen)
for f in widths runs tail; do
  cmp "$tmp/$f.lzw" "tests/fixtures/$f.lzw"
done
cargo test --locked --test libtiff
