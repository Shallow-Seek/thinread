PREFIX ?= /usr/local
DESTDIR ?=

.PHONY: build check test install uninstall portable package texlab-package
build:
	cargo build --release --locked

portable: build
	python3 scripts/build_portable.py

check:
	cargo fmt --all --check
	cargo clippy --locked --all-targets -- -D warnings

test:
	cargo test --locked

# A pacman package (dist/thinread-*.pkg.tar.zst) that pacman and paru can
# install, upgrade and remove: sudo pacman -U dist/thinread-*.pkg.tar.zst
package: portable
	rm -rf dist/arch && mkdir -p dist/arch
	cp packaging/arch/PKGBUILD dist/arch/
	cd dist/arch && THINREAD_ROOT="$(CURDIR)" PKGDEST="$(CURDIR)/dist" makepkg --force --clean

# texlab patched to pass the cursor column to forward search (packaging/texlab),
# so Zed's LaTeX forward search reaches the word under the cursor in Thinread.
texlab-package:
	rm -rf dist/texlab && mkdir -p dist/texlab
	cp packaging/texlab/PKGBUILD packaging/texlab/cursor-column.patch dist/texlab/
	cd dist/texlab && PKGDEST="$(CURDIR)/dist" makepkg --force --clean

# Without pacman, install under PREFIX instead.
# Run `make portable` as yourself first: installing never compiles, so
# `sudo make install` leaves no root-owned files in the build tree.
install:
	python3 scripts/install.py --prefix "$(PREFIX)" --destdir "$(DESTDIR)"

uninstall:
	python3 scripts/install.py --prefix "$(PREFIX)" --destdir "$(DESTDIR)" --uninstall
