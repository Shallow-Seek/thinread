#!/bin/sh
# Installs the Thinread LaTeX extension into Zed. Needs no Rust.
#
#   curl -fsSL https://raw.githubusercontent.com/Shallow-Seek/thinread/main/editors/zed/install.sh | sh
#
# From a copy of the repository, ./install.sh installs that copy's archive.
# ZED_DATA=<folder> sets Zed's data folder where it isn't the usual one.
#
# Zed can only have one extension for a language, so the LaTeX extensions that
# this one replaces are moved to <Zed data folder>/replaced-extensions.
set -eu

url=https://raw.githubusercontent.com/Shallow-Seek/thinread/main/editors/zed/prebuilt/thinread-latex.tar.gz
name=thinread-latex

fail() {
	echo "$*" >&2
	exit 1
}

# All of it is in functions, so that a download cut short runs nothing.
data_folder() {
	if [ -n "${ZED_DATA:-}" ]; then
		echo "$ZED_DATA"
	elif [ "$(uname)" = Darwin ]; then
		echo "$HOME/Library/Application Support/Zed"
	else
		usual=${XDG_DATA_HOME:-$HOME/.local/share}/zed
		flatpak=$HOME/.var/app/dev.zed.Zed/data/zed
		if [ ! -d "$usual" ] && [ -d "$flatpak" ]; then echo "$flatpak"; else echo "$usual"; fi
	fi
}

zed_is_open() {
	if [ "$(uname)" = Darwin ]; then
		pgrep -x zed >/dev/null
	else
		pgrep -x zed-editor >/dev/null
	fi
}

main() {
	data=$(data_folder)
	installed=$data/extensions/installed

	# Swapped while Zed runs, open files lose their language servers.
	if [ -z "${ZED_DATA:-}" ] && zed_is_open; then
		fail "Zed is open. Close it, then run this again."
	fi

	mkdir -p "$installed"
	# Beside the final place, so that putting it there is a single rename.
	new=$(mktemp -d "$data/extensions/.$name.XXXXXX")
	trap 'rm -rf "$new"' EXIT

	here=
	case $0 in */install.sh | install.sh) here=$(dirname "$0")/prebuilt/$name.tar.gz ;; esac
	if [ -n "$here" ] && [ -f "$here" ]; then
		cp "$here" "$new/archive.tar.gz"
	else
		curl -fsSL -o "$new/archive.tar.gz" "$url" || fail "Couldn't download $url"
	fi
	tar -xzf "$new/archive.tar.gz" -C "$new"
	[ -f "$new/$name/extension.wasm" ] || fail "The archive isn't complete."

	replaced=$data/replaced-extensions/$(date +%Y%m%d-%H%M%S)
	for old in latex thinread-live "$name"; do
		if [ -e "$installed/$old" ] || [ -L "$installed/$old" ]; then
			mkdir -p "$replaced"
			mv "$installed/$old" "$replaced/$old"
			echo "Moved the extension \"$old\" to $replaced"
		fi
	done
	mv "$new/$name" "$installed/$name"
	echo "Installed Thinread LaTeX in $installed/$name. Start Zed and open a .tex file."
}

main
