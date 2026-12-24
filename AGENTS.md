# Instructions for future agents

Thinread is a fork of Omapdf (https://github.com/qwlp/omapdf). The user-facing
name, binary (`thinread`), Wayland app ID and desktop entry (`io.thinread`) and
data folders (`~/.config/thinread`, `~/.local/share/thinread`,
`~/.cache/thinread`) say Thinread. The Rust library is still named `omapdf`
(`omapdf::…`) so upstream changes merge cleanly; do not rename it. File-format
markers such as the `Omapdf…` annotation keys and the `omapdf` export key are
also kept so existing annotations and exports keep loading.

Thinread is published at https://github.com/Shallow-Seek/thinread (remote
`origin`), a standalone repository that keeps Omapdf's history. The remote
`upstream` is qwlp/omapdf: fetch it and merge `upstream/main` to take upstream
changes; never push there.

## Installed application

The user installs Thinread as a pacman package so pacman and paru can manage it
(not with `make install`, and never in `~/.local`):

```text
/usr/bin/thinread
/usr/share/applications/io.thinread.desktop
/usr/share/icons/hicolor/{scalable,512x512}/apps/io.thinread.{svg,png}
```

After changing application code, runtime assets, dependencies, or packaging:

1. Finish the implementation and run appropriate checks. Normally use:
   ```sh
   cargo fmt --all --check
   cargo clippy --locked --all-targets -- -D warnings
   cargo test --locked
   ```
   Run relevant Wayland smoke scripts in `scripts/` for interaction changes.
   Use isolated settings/library files and restore desktop focus and cursor.
   The desktop is niri, not Hyprland: the bundled smoke scripts call
   `hyprctl` and need adapting before they run here.

2. Commit, then build the package as the user. `make package` builds the
   release reader, the portable executable and
   `dist/thinread-<version>-<arch>.pkg.tar.zst`. The version comes from the
   commit, so build after committing.

3. Installing needs root. Run
   `sudo pacman -U --noconfirm <absolute path to package>` in a tab of the
   user's Terminal panel (the desktop app's `run_in_terminal`), link that tab,
   and ask the user to type the password there. Do not use pkexec: on niri its
   polkit dialog may never appear on screen, leaving the user nothing to find.
   Agents never type the password themselves.

4. Verify:
   ```sh
   pacman -Qi thinread
   cmp dist/thinread /usr/bin/thinread
   thinread --version
   desktop-file-validate /usr/share/applications/io.thinread.desktop
   ```

5. Report the implementation, verification, and whether the installed copy was
   updated. If installation is blocked, say so explicitly.

Documentation-only changes do not require rebuilding or reinstalling unless
the user requests it. Do not kill or restart the user's running reader without
authorization; mention when reopening it is needed to use the new build.

VimTeX (`~/.config/nvim/lua/plugins/vimtex.lua`) launches `/usr/bin/thinread`
for forward search. Zed does too, through texlab (`lsp.texlab` in
`~/.config/zed/settings.json`), passing `--inverse-search` so Ctrl+click
returns to Zed. A Zed task "Thinread: show here" (`~/.config/zed/tasks.json`,
bound to `\lv` in vim normal mode in `keymap.json`; the extension has the same
task) runs
`thinread --synctex-forward` without a PDF, so it neither saves nor builds;
Thinread then finds the main file's PDF itself. Its word precision needs the patched texlab in
`packaging/texlab`, installed as the pacman package `texlab-wordsync`: build it
with `make texlab-package` and install it like Thinread. When texlab moves to a
new release, update `pkgver`, the checksums and the patch together.

## Live LaTeX preview

`thinread --lsp` (`src/lsp.rs`, `src/live.rs`) is a language server that
editors run beside texlab. It never compiles a project until the user runs
its code action "Thinread: start live preview" (documents can run Lua).
Nothing is remembered between editor sessions: opening a file never starts a
preview (the user chose this on 2026-12-14; an old `live-projects.json`
beside the library is no longer read). Editor view keys
(VimTeX's `\lv`, the Zed task) only forward-search: they must never start the
preview, which the user turns on and off with the code actions. A forward
search goes to the live tab while it shows the source, otherwise to the
compiled PDF. A session that ends removes its source map, so its tab stops
counting as live; the stop code action also closes the tab (`live_close`),
while an editor that quits leaves it open. The LSP process hosts the realtime-tex
session (a pinned submodule, `third_party/realtime-tex`: run
`git submodule update --init` after cloning), builds into
`~/.cache/thinread/live/`, and tells the reader to show or reload the layout
PDF over the control socket (`live_open`, `live_reload`). The reader keeps one
library entry per live project and leaves Recent alone. rtex's TeX support
files are embedded by `build.rs`. Neovim registers the server in
`~/.config/nvim/lua/plugins/lspconfig.lua`; Zed through the extension in
`editors/zed`.

## Zed extension

`editors/zed` is "Thinread LaTeX" (`thinread-latex`): the LaTeX and BibTeX
languages, texlab, LuaLaTeX builds on save, SyncTeX and `thinread --lsp`. It is
distributed only from GitHub: `install.sh` downloads
`prebuilt/thinread-latex.tar.gz`. After any change there, run `cargo test` (also
in `colour-test/`, which compares the colours of sample files) and `build.sh`,
and commit the archive with the change (`rust-wasm` or the `wasm32-wasip2`
target is needed). `parser/build.sh` rebuilds the parsers and needs WASI SDK and
the tree-sitter command; `parser/verb.patch` adds `\verb` to the LaTeX one, and
`parser/table_lexer.py` makes it quick to load.

It replaces a private fork in `~/Applications/zed-latex-thinread`, based on
rzukic/zed-latex, which has no licence: never copy or adapt code from either,
except the parts written for Thinread. Keep `licenses/` complete.

What to know before changing the rules:

- Zed waits for every `.scm` file before it shows colours. Rules that name
  fields but use `_` for nodes load fastest, but can match more; compare results
  on real files.
- Zed follows at most 64 unfinished matches, so no rule may start at the
  document environment and wait for something inside.
- Zed doesn't call `language_server_command` when the settings give a binary
  path, so nothing else may depend on it.
- Zed closes a hidden task's terminal at once; "Thinread: show here" must detach
  (`setsid -f`) before its shell ends.
- Close Zed before swapping extensions, or open files lose their servers.

## Live preview internals

While a preview runs, the LSP publishes LaTeX's errors as diagnostics
(`src/live_errors.rs`), from the engine's report on each layout pass. A pass
that writes no layout names no file or line: its log is read at once, before
the next pass overwrites it. New errors wait until typing pauses; fixed ones
clear at once.

Each retypeset paragraph is drawn at once: `src/live_overlay.rs` writes
its display list as an overlay PDF (one page per layout page: white boxes
over the old rows, then the new glyphs; TeX fonts found through
`pdftex.map` and kpsewhich and embedded), the LSP sends `live_overlay
<generation> <path>`, and the rasterizer draws that page over the layout
page. About 0.1 s from keystroke to screen. Once typing pauses, a layout
pass replaces the overlay and moves what follows the paragraph.

rtex writes no SyncTeX file. At each layout the LSP writes
`<job>.thinread-map.json` beside the layout PDF (each unit's source lines
and rows, and the sources as built); `src/synctex.rs` searches it instead.
A forward search for a source shown in a live tab goes to that tab, not
to the PDF the editor compiled.

## Logs

Every Thinread process (the reader, `thinread --lsp`, and the short-lived
processes that forward an editor's request to the reader) appends to
`~/.local/state/thinread/thinread.log` (`src/logging.rs`; the cache folder on
macOS). It records each SyncTeX search with its result and the engine's
warning, status-bar messages, live-preview events, gpui warnings and panics.
`THINREAD_LOG=debug` adds more; past 1 MiB it is moved to `thinread.log.1` at
start-up. Read it first when the user reports a sync or preview problem.

## Desktop integration

The desktop entry's `Exec` and `TryExec` use the absolute, unquoted path
`/usr/bin/thinread`: this machine's `xdg-mime` skips quoted executable names.
The PKGBUILD writes the path; pacman's hooks refresh the desktop database and
icon cache.

As of 2026-12-13 the default PDF handler is Zathura
(`org.pwmt.zathura.desktop`). Do not change MIME defaults or other
applications' associations unless the user asks.

## Portability

Use the Omarchy skill when changing desktop/system configuration. Back up
existing configuration before editing it. Do not modify `/usr/share/omarchy/`.

Keep PDF/DjVu processing native through the bundled engines. Do not add
runtime requirements for Poppler commands, Calibre, or repository-local files.
Thinread no longer reads EPUB: MuPDF is built without its `epub`, `html` and
`svg` features (on 2026-12-15 the user chose this). Old `epub_*` preference
keys are accepted and ignored.
The portable artifact has a static launcher and an embedded runtime; the host
still provides its Wayland compositor and GPU drivers. Preserve required
third-party license notices, including the credit to Omapdf, when changing the
package.
