#!/bin/sh
# Rebuilds the ready-made extension in prebuilt/thinread-live/ from src/.
# Run it after changing src/ or extension.toml, then commit both.
# Needs Rust with the wasm32-wasip2 target (Arch: the rust-wasm package).
set -eu
cd "$(dirname "$0")"
# Keep build machine paths (home folder, cargo registry) out of the binary.
RUSTFLAGS="--remap-path-prefix=$HOME=~ --remap-path-prefix=$PWD=." \
	cargo build --release --locked --target wasm32-wasip2 \
	--target-dir target/prebuilt
mkdir -p prebuilt/thinread-live
cp target/prebuilt/wasm32-wasip2/release/thinread_live.wasm \
	prebuilt/thinread-live/extension.wasm
# Without a Cargo.toml beside it, Zed loads the wasm only when the manifest
# says what it is: [lib] with the zed_extension_api version it was built with.
api=$(sed -n 's/^zed_extension_api = "\(.*\)"$/\1/p' Cargo.toml)
{
	cat extension.toml
	printf '\n[lib]\nkind = "Rust"\nversion = "%s"\n' "$api"
} >prebuilt/thinread-live/extension.toml
if strings prebuilt/thinread-live/extension.wasm | grep -q "$HOME"; then
	echo "extension.wasm still contains $HOME" >&2
	exit 1
fi
ls -l prebuilt/thinread-live
