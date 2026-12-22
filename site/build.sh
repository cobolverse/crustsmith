#!/usr/bin/env bash
# Build the GitHub Pages site into _site/ (or $1): the static pages, the README
# artwork, and crustsmith.wasm compiled from this checkout's generator.
# Needs: rustup target add wasm32-unknown-unknown
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
out="${1:-$here/../_site}"
cargo build --release --target wasm32-unknown-unknown --manifest-path "$here/wasm/Cargo.toml"
rm -rf "$out"
mkdir -p "$out/assets"
cp "$here"/index.html "$here"/style.css "$here"/app.js "$here"/levels.js "$here"/optlevels.json "$out/"
cp "$here"/../assets/*.svg "$out/assets/"
cp "$here/wasm/target/wasm32-unknown-unknown/release/crustsmith_web.wasm" "$out/crustsmith.wasm"
touch "$out/.nojekyll"
echo "site: $out ($(du -sh "$out" | cut -f1)), crustsmith.wasm $(stat -c %s "$out/crustsmith.wasm") bytes"
