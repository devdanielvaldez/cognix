#!/usr/bin/env bash
# Tauri only lipos the main binary for universal-apple-darwin builds; merge cognix-cli too so it can be bundled.
set -euo pipefail
cd "$(dirname "$0")/../src-tauri"
target="${CARGO_TARGET_DIR:-target}"
for arch in aarch64-apple-darwin x86_64-apple-darwin; do
  [ -f "$target/$arch/release/cognix-cli" ] || cargo build --release --bin cognix-cli --target "$arch"
done
mkdir -p "$target/universal-apple-darwin/release"
lipo -create -output "$target/universal-apple-darwin/release/cognix-cli" \
  "$target/aarch64-apple-darwin/release/cognix-cli" \
  "$target/x86_64-apple-darwin/release/cognix-cli"
