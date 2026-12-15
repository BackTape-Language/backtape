#!/bin/sh
# Builds the playground into target/site. Needs: rustup target add wasm32-wasip1
set -eu
cd "$(dirname "$0")/.."
RUSTC="$(rustup which rustc)" RUSTFLAGS="-C link-arg=-zstack-size=8388608" \
    "$(rustup which cargo)" build --release --target wasm32-wasip1
mkdir -p target/site
cp web/*.html web/*.js assets/logo.png assets/logo-white.png target/wasm32-wasip1/release/bt.wasm target/site/
