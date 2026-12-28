#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

TARGET="x86_64-unknown-linux-musl"
OUT_DIR="dist/linux-musl"
export CC_x86_64_unknown_linux_musl="${CC_x86_64_unknown_linux_musl:-x86_64-linux-musl-gcc}"

mkdir -p "$OUT_DIR"

(cd frontend && npm ci --no-audit --no-fund && npm run typecheck && npm run build)

cargo build --release --target "$TARGET" -p rustmail-server --bin rustmail

src="target/$TARGET/release/rustmail"
dst="$OUT_DIR/rustmail"
cp "$src" "$dst"
cp config.example.yaml "$OUT_DIR/config.example.yaml"
chmod 0755 "$dst"
file "$dst"
ldd "$dst" 2>&1 || true

(cd "$OUT_DIR" && sha256sum rustmail config.example.yaml > SHA256SUMS.txt)
cat "$OUT_DIR/SHA256SUMS.txt"
