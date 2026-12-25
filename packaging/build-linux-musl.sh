#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

TARGET="x86_64-unknown-linux-musl"
OUT_DIR="dist/linux-musl"
export CC_x86_64_unknown_linux_musl="${CC_x86_64_unknown_linux_musl:-x86_64-linux-musl-gcc}"

mkdir -p "$OUT_DIR"

cargo build --release --target "$TARGET" -p rustmail-tracker -p rustmail-ai --bin rustmail-tracker --bin rustmail-mcp

for bin in rustmail-tracker rustmail-mcp; do
  src="target/$TARGET/release/$bin"
  dst="$OUT_DIR/$bin"
  cp "$src" "$dst"
  chmod 0755 "$dst"
  file "$dst"
  ldd "$dst" 2>&1 || true
done

(cd "$OUT_DIR" && sha256sum rustmail-tracker rustmail-mcp > SHA256SUMS.txt)
cat "$OUT_DIR/SHA256SUMS.txt"
