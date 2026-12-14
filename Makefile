PREFIX ?= /usr/local
DESTDIR ?=

.PHONY: build check test install uninstall portable
build:
	cargo build --release --locked

portable: build
	python3 scripts/build_portable.py

check:
	cargo fmt --all --check
	cargo clippy --locked --all-targets -- -D warnings

test:
	cargo test --locked

# Run `make portable` as yourself first: installing never compiles, so
# `sudo make install` leaves no root-owned files in the build tree.
install:
	python3 scripts/install.py --prefix "$(PREFIX)" --destdir "$(DESTDIR)"

uninstall:
	python3 scripts/install.py --prefix "$(PREFIX)" --destdir "$(DESTDIR)" --uninstall
