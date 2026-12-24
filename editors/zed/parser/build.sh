#!/bin/sh
# Rebuilds the parsers in ../grammars/. Only needed when a commit in
# ../extension.toml, verb.patch or table_lexer.py changes. Needs git, python3, a C
# compiler for this computer, the tree-sitter command (0.27, with Node.js), and
# WASI SDK: https://github.com/WebAssembly/wasi-sdk
#
#   WASI_SDK_PATH=/path/to/wasi-sdk parser/build.sh
set -eu
cd "$(dirname "$0")"
: "${WASI_SDK_PATH:?set it to the folder that holds WASI SDK\'s bin/clang}"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

fetch() { # name: the repository and commit that extension.toml gives for it
	section=$(sed -n "/^\[grammars\.$1\]/,/^commit/p" ../extension.toml)
	url=$(printf '%s\n' "$section" | sed -n 's/^repository = "\(.*\)"$/\1/p')
	commit=$(printf '%s\n' "$section" | sed -n 's/^commit = "\(.*\)"$/\1/p')
	git clone --quiet --no-checkout "$url" "$work/$1"
	git -C "$work/$1" checkout --quiet "$commit"
	command cp -f "$work/$1/LICENSE" "../licenses/tree-sitter-$1-MIT.txt"
}

compile() { # name parser.c [scanner.c]: with the options that Zed uses
	name=$1
	shift
	"$WASI_SDK_PATH/bin/clang" --target=wasm32-wasip1 -fPIC -shared -Os \
		"-Wl,--export=tree_sitter_$name" -I "$work/$name/src" \
		-o "../grammars/$name.wasm" "$@"
}

fetch bibtex
compile bibtex "$work/bibtex/src/parser.c"

fetch latex
# Teaches the parser \verb|...|, whose contents it took for text and math.
git -C "$work/latex" apply "$PWD/verb.patch"
(cd "$work/latex" && tree-sitter generate --abi 14)
python3 table_lexer.py --check "$work/latex/src/parser.c" >"$work/check.c"
"${CC:-cc}" -O1 -w -I "$work/latex/src" -o "$work/check" "$work/check.c"
"$work/check"
python3 table_lexer.py "$work/latex/src/parser.c" >"$work/table.c"
compile latex "$work/table.c" "$work/latex/src/scanner.c"
ls -l ../grammars
