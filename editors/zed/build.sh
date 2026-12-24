#!/bin/sh
# Builds the extension into dist/thinread-latex/ and packs it as
# prebuilt/thinread-latex.tar.gz, which install.sh installs. Run it after any
# change here and commit the archive with the change.
# Needs Rust with the wasm32-wasip2 target (Arch: the rust-wasm package).
set -eu
cd "$(dirname "$0")"
# Keep this computer's paths (home folder, cargo registry) out of the binary.
RUSTFLAGS="--remap-path-prefix=$HOME=~ --remap-path-prefix=$PWD=." \
	cargo build --release --locked --target wasm32-wasip2 \
	--target-dir target/prebuilt
out=dist/thinread-latex
rm -rf "$out"
mkdir -p "$out/grammars" prebuilt
install -m 644 target/prebuilt/wasm32-wasip2/release/thinread_latex.wasm "$out/extension.wasm"
install -m 644 grammars/latex.wasm grammars/bibtex.wasm "$out/grammars/"
cp -R languages licenses "$out/"
install -m 644 ../../LICENSE "$out/licenses/LICENSE"
# Without a Cargo.toml beside it, Zed loads the wasm only when the manifest
# says what it is: [lib] with the zed_extension_api version it was built with.
api=$(sed -n 's/^zed_extension_api = "\(.*\)"$/\1/p' Cargo.toml)
{
	cat extension.toml
	printf '\n[lib]\nkind = "Rust"\nversion = "%s"\n' "$api"
} >"$out/extension.toml"
if grep -aq "$HOME" "$out/extension.wasm" "$out"/grammars/*.wasm; then
	echo "A .wasm file still contains $HOME" >&2
	exit 1
fi
# The same files always give the same archive (GNU tar).
tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner --mode=u=rwX,go=rX \
	-C dist -cf - thinread-latex | gzip -9n >prebuilt/thinread-latex.tar.gz
ls -l prebuilt "$out"
