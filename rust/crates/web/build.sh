#!/usr/bin/env bash
# Builds the front end into rust/dist, which the server serves (WEB_DIST).
# Needs the wasm32-unknown-unknown target and
#   cargo install wasm-bindgen-cli --version 0.2.130 --locked
set -euo pipefail
cd "$(dirname "$0")/../.."

cargo build --release --locked -p maplespire-web --target wasm32-unknown-unknown
rm -rf dist
mkdir dist
wasm-bindgen target/wasm32-unknown-unknown/release/maplespire_web.wasm \
  --out-dir dist/pkg --target web --no-typescript
cp crates/web/index.html crates/web/init.js crates/web/styles.css dist/
