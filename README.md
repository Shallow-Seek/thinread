# Thinread

A minimal PDF, EPUB and DjVu reader for Linux Wayland, built in Rust with GPUI
and MuPDF. It stays out of the way like Zathura: no toolbar by default, tabs as
thin coloured marks on the window edge, and a sidebar with the table of contents
or page thumbnails when you want it. Word-precise SyncTeX connects it to Neovim
and VimTeX.

Thinread is a fork of [Omapdf](https://github.com/qwlp/omapdf) by qwlp, which
began as a rewrite of Sioyek. It keeps Omapdf's license (GPL-3.0-or-later) and
its smooth scrolling, research tools and Omarchy theme and font integration.

![Omapdf, which Thinread is based on, with Omarchy document colors and a highlighted CC0 sample](docs/images/omapdf.png)

## Install

On Arch Linux, build a pacman package as your own user and install it:

```sh
make package
sudo pacman -U dist/thinread-*.pkg.tar.zst
```

This installs `/usr/bin/thinread`, a launcher entry (`io.thinread.desktop`) and
the icon. Pacman and paru manage it like any other package: run the same two
commands again to upgrade, and `sudo pacman -R thinread` (or `paru -R thinread`)
to remove it. Each commit gets a newer package version
(`0.0.16.r131.g1a2b3c4`). Thinread is not in the AUR, so `paru -Syu` does not
update it.

Without pacman, `make portable && sudo make install` installs under
`/usr/local`, and `sudo make uninstall` removes it.

On first start, Thinread copies your settings and reading history from an
earlier Omapdf (`~/.config/omapdf`, `~/.local/share/omapdf`) into its own
folders, leaving the originals untouched.

To make Thinread your default PDF reader:

```sh
xdg-mime default io.thinread.desktop application/pdf
```

## Features

### Reading

- PDF and EPUB support through the bundled native MuPDF engine.
- DjVu support through the pure-Rust `djvu-rs` decoder, with its OCR text layer
  for search and selection, and its bookmarks as the table of contents.
- Single-page, two-page spread, continuous horizontal and continuous vertical layouts.
- Smooth keyboard and mouse-wheel scrolling, adjustable response and wheel speed,
  and direct trackpad scrolling.
- Cursor-anchored zoom, fit to width, fit to height and whole-page fit.
- Tabs or separate windows, recent documents, file chooser, typed paths and drag/drop.
- Fullscreen reading, dark mode and saved reading positions, zoom and offsets.
- A sidebar with a collapsible table of contents or page thumbnails, plus a
  searchable contents popup and chapter navigation.
- Internal links, external web/email links, local/global marks and back/forward history.
- A text-line reading ruler with keyboard movement across pages and optional
  line-by-line wheel scrolling.
- Password-protected PDFs with a masked unlock prompt. Passwords stay in the running
  session; exported annotated PDFs retain source encryption.

### Search and research

- Live document search with case-sensitive, whole-word and regular-expression options.
- Search-result snippets, page labels, match overlays and next/previous navigation.
- Background PDF text indexing so you can start reading large documents first.
- Inline page previews and portals linking locations within or between documents.
- A separate portal helper window for keeping a reference visible while reading.
- Searchable command palette, descriptions, fuzzy completion, argument hints and
  session command history.
- Numeric navigation prefixes, configurable key sequences and command sequences.

### Selection and annotations

- Text selection and copying, including selections spanning visible pages.
- Bookmarks, 26 configurable highlight colors, underline and strikeout types.
- Comments on highlights, annotation lists and navigation between annotations.
- Cross-page highlights grouped for comment editing, navigation, export and deletion.
- Import PDF highlights, underline, strikeout and text/free-text notes into the library.
- Export annotations to a new PDF while preserving the source document and its
  existing embedded annotations.
- Rectangle selection across visible pages, native PNG clipboard copying and PNG export.
- JSON library backups and read-only migration from legacy JSON or combined/split
  SQLite libraries. Import reports retain unresolved records for later retry.

### EPUB books

- Native pagination with chapter structure, images, code and basic publisher styling.
- Sans-serif body text by default. Enable **Serif book text** in EPUB typography
  or set `epub_serif 1` to switch to serif.
- EPUB code uses the Omarchy monospace font selected at startup. Restart Thinread
  after changing that font to refresh code layout.
- Narrow pages use smaller side margins and more compact code listings.
- Adjustable text size, line spacing, page width and page height.
- Background reflow with text anchors that relocate reading positions, bookmarks,
  marks and matching highlights.
- The same search, annotations, layouts and reading history used for PDFs.

### SyncTeX

Word-precise navigation between TeX sources and PDFs compiled with `-synctex=1`.
SyncTeX records only lines; Thinread matches words on both sides to find the exact
word.

- **Inverse search:** Ctrl+click a word to open its source position in your
  editor. By default Thinread asks VimTeX to jump in the Neovim instance that has
  the project open and puts the cursor on the clicked word, by byte position, so
  it stays exact on lines wrapped with `linebreak`. For another editor, set
  `inverse_search_command`; `%{file}`, `%{line}`, `%{column}` (character) and
  `%{byte_column}` are replaced:

  ```
  inverse_search_command code --goto %{file}:%{line}:%{column}
  ```

  An editor can also name itself when it opens the PDF, as Zathura's `-x`
  does: `--inverse-search COMMAND` (same placeholders) sends Ctrl+clicks in that
  tab back to it. A forward search without it goes back to the default editor,
  so Neovim and another editor can share one Thinread.

  On PDFs without a SyncTeX file, Ctrl+click keeps following references.
- **Forward search:** `thinread --synctex-forward LINE:COLUMN:FILE paper.pdf`
  shows the PDF, scrolls to the source position and highlights the word under the
  cursor. COLUMN is a 1-based byte column, as Vim's `col('.')` reports it. A
  running Thinread reuses the tab that shows the PDF. With VimTeX:

  ```lua
  vim.g.vimtex_view_method = 'general'
  vim.g.vimtex_view_general_viewer = 'thinread'
  vim.g.vimtex_view_general_options = '--synctex-forward @line:@col:@tex @pdf'
  ```

  With Zed's LaTeX extension, set texlab's forward search in Zed's
  `settings.json`. Stock texlab passes only the line; the patched texlab in
  `packaging/texlab` (`make texlab-package`, pacman package `texlab-wordsync`)
  adds `%c`, the cursor's byte column, and follows the cursor as it moves.
  texlab drops a lone `%`, so Thinread's placeholders are written `%%{...}`:

  ```json
  "lsp": { "texlab": { "settings": { "texlab": {
    "build": { "onSave": true, "forwardSearchAfter": true },
    "forwardSearch": {
      "executable": "/usr/bin/thinread",
      "args": ["--synctex-forward", "%l:%c:%f",
               "--inverse-search", "zeditor %%{file}:%%{line}:%%{column}", "%p"]
    }
  } } } }
  ```

  Setting `forwardSearch` stops the extension from turning on build-on-save,
  hence the `build` switches. Without the patch, `%c` arrives as `c` and the
  forward search falls back to the line.

  Without a PDF, `--synctex-forward` shows the project's: Thinread finds the
  main file (`%!TEX root`, `\documentclass`, or the file that `\input`s this
  one). That makes a "show here" key in Zed that neither saves nor builds, and
  goes to the live tab when the live preview runs. `$ZED_COLUMN` is already a
  byte column. In `~/.config/zed/tasks.json`:

  ```json
  [{ "label": "Thinread: show here",
     "command": "setsid -f thinread --synctex-forward \"$ZED_ROW:$ZED_COLUMN:$ZED_FILE\" >/dev/null 2>&1",
     "allow_concurrent_runs": true, "reveal": "never", "hide": "always" }]
  ```

  and in `keymap.json`, with vim mode, VimTeX's `\lv`:

  ```json
  { "context": "Editor && vim_mode == normal && extension == tex",
    "bindings": { "\\ l v": ["task::Spawn", { "task_name": "Thinread: show here" }] } }
  ```
- **Live LaTeX preview:** `thinread --lsp` is a language server that runs
  beside texlab and redraws the document in Thinread as you type, before you
  save. In Zed, install the ready-made extension in
  `editors/zed/prebuilt/thinread-live/` (two files to copy, no build needed;
  see [editors/zed/README.md](editors/zed/README.md)), then run the code action
  **Thinread: start live preview** in a `.tex` file.

  In Neovim, register the server and, if you like, put the preview on
  VimTeX's view key. The start command takes the cursor (1-based line and byte
  column), so `\lv` opens the live preview at the word under the cursor:

  ```lua
  vim.lsp.config('thinread', { cmd = { 'thinread', '--lsp' }, filetypes = { 'tex' } })
  vim.lsp.enable('thinread')
  vim.api.nvim_create_autocmd('LspAttach', { callback = function(args)
    local client = vim.lsp.get_client_by_id(args.data.client_id)
    if not client or client.name ~= 'thinread' then return end
    vim.keymap.set('n', '<localleader>lv', function()
      local cursor = vim.api.nvim_win_get_cursor(0)
      client:request('workspace/executeCommand', { command = 'thinread.live.start',
        arguments = { vim.uri_from_bufnr(args.buf), cursor[1], cursor[2] + 1 } }, nil, args.buf)
    end, { buffer = args.buf })
  end })
  ```

### Desktop and appearance

- Native Wayland windows and GPU rendering through GPUI.
- Live Omarchy palette and system monospace font integration, with built-in fallbacks.
- Optional document colors that follow Omarchy’s paper and ink colors while
  preserving embedded images and colored figures.
- Minimal by default: the toolbar is optional, and with several tabs each one
  is a coloured mark on the left edge.
- Compact icon toolbar, tooltips, rounded-corner preference and optional UI animations.
- Searchable settings, editable preference/keybinding files and live configuration reload.
- Automatic document reload that tolerates partial writes and atomic file replacement,
  while retaining your reading position and library annotations.
- A portable executable bundling the reader, document engine, fonts and user-space runtime.

Outstanding features and behavioral gaps are tracked as TODOs in the
[roadmap](docs/ROADMAP.md). The list above describes implemented functionality;
Thinread is still under active development.

## Build and run

You need a Rust toolchain, a C/C++ build toolchain for the bundled native dependencies,
`pkg-config`, and the development libraries needed by GPUI’s Linux Wayland and X11 backends.
The build targets Linux x86-64 and ARM64. Portable packages are built natively
on each architecture.

```sh
cargo build --release --locked
./target/release/thinread paper.pdf
./target/release/thinread book.epub
```

Build the portable executable after building the release reader:

```sh
python3 scripts/build_portable.py
./dist/thinread paper.pdf
```

Or use `make portable` to run both steps. Portable packaging uses `ldd` and
`readelf` to collect the local user-space runtime. On first launch, the executable
extracts a private, versioned runtime under `$XDG_CACHE_HOME/thinread/runtime`.
The host supplies glibc and its ELF loader, the GCC runtime, Wayland libraries,
the Vulkan loader, a Wayland compositor or X11 server, GPU drivers and desktop portals. The portable runtime deliberately
excludes glibc (including libm), GCC, Wayland, core X11/XCB and Vulkan loader libraries so
current Mesa/Intel/AMD Vulkan drivers use the same system ABI as other applications. A glibc-based
Linux distribution at least as new as the build baseline (Ubuntu 22.04 / glibc 2.35 for
release downloads) is required; musl-only distributions are unsupported.

Only the AppImage bundles the optional CPU renderer. Its Vulkan libraries are isolated under
`software-vulkan/` and enter the library path only after restarting in CPU mode.
It still uses host glibc and GCC libraries; hardware drivers and the compositor
remain supplied by the host.

Build the separate AppImage payload (requires Mesa Lavapipe 25 or newer on the build host):

```sh
python3 scripts/build_portable.py --with-software-renderer
python3 scripts/build_appimage.py --appimagetool /path/to/appimagetool
```

This creates `dist/thinread-appimage` for packaging and keeps `dist/thinread` lean.

Check portable library resolution with `python3 scripts/portable_runtime_smoke.py`.
Release CI builds inside Ubuntu 22.04 containers on both architectures and uses
`--max-glibc 2.35` to check every embedded ELF file, including bundled libraries.
Add `--gpu` to also exercise Vulkan instance creation and host ICD/layer loading
under the reader's exact library search path (requires a C compiler). A real window smoke test additionally exercises GPUI shader pipelines:
`python3 scripts/wayland_smoke.py --binary ./dist/thinread examples/reading-lab.pdf`.
A shader compilation failure can have a separate cause from ICD loading; capture
`VK_LOADER_DEBUG=all RUST_LOG=info RUST_BACKTRACE=full ./dist/thinread paper.pdf`
when reporting one, together with `vulkaninfo --summary` and the driver version.

To install the portable build, launcher entry and icon, see [Install](#install).

On Wayland, pinch with two fingers on a touchpad to zoom beneath the cursor, or
on a touchscreen to zoom around the midpoint of your fingers.

## Keyboard essentials

| Key | Action |
| --- | --- |
| `j` / `k`, arrows | Scroll |
| `Space` / `Shift+Space` | Move half a screen |
| `gg` / `G` | First / last page |
| `Ctrl+PageDown` / `Ctrl+PageUp` | Next / previous page |
| `+` / `-` | Zoom |
| `w` / `f` | Fit width / whole page |
| `W` | Fit width with the page's empty margins cropped |
| `L` | Cycle layouts |
| `t` / `T` | Sidebar (contents or thumbnails) / searchable contents popup |
| `/` or `Ctrl+f` | Search |
| `n` / `N` | Next / previous match |
| `b` / `B` | Add / list bookmarks |
| `h` / `H` | Add / list highlights |
| `p` / `gp` | Set portal endpoints / follow portal |
| `Backspace` | Previous location |
| `Ctrl+o` / `o` | File chooser / enter a path |
| `O` | Recent documents |
| `gt` / `gT` | Next / previous document tab |
| `gq` / `Ctrl+w` | Close the current tab |
| `j` / `k` | Move down / up in context and page layout menus |
| `Ctrl+j` / `Ctrl+k` | Move down / up in filtered lists, search results, and command completions |
| `Ctrl+h` / `Ctrl+l` | Collapse / expand the selected table of contents branch |
| `:` / `Ctrl+p` | Command prompt / palette |
| `Ctrl+,` | Settings |
| `F7` / `F8` / `F11` | Visual scrolling / dark mode / fullscreen |
| `?` | Help |

See [default keybindings](assets/keys.config) and the
[command reference](docs/COMMANDS.md) for more actions.

With several documents open, each tab appears as a coloured mark on the left
edge of the window: hover a mark to see its file name, click it to switch, and
middle-click it to close the tab. Turn off **Settings → Appearance → Tab marks**
for a tab bar along the top instead, or turn off **Horizontal tabs** to list
tabs in a column on the left.

The toolbar is hidden by default; the page number then stays in the
bottom-right corner. Run `toggle_toolbar` or turn on
**Settings → Appearance → Toolbar** to show it. Press `t` to open the sidebar,
and use the buttons at its top to switch between the table of contents and
page thumbnails (`toggle_contents` and `toggle_thumbnails` do the same). Launch Thinread without a file to
restore the main window’s tabs and active document. Launching with file
arguments starts with those documents. Tabs opened in separate windows are
outside the saved tab session.

## Configuration and library

Thinread uses the XDG directories:

| Contents | Default location |
| --- | --- |
| Configuration | `~/.config/thinread/` |
| Reading history and annotations | `~/.local/share/thinread/library.json` |
| Retained import originals | `~/.local/share/thinread/library.json.imports/` |
| Tab session | `~/.local/share/thinread/library.json.tabs.json` |
| Portable runtime | `~/.cache/thinread/runtime/` |

Preferences load from `prefs.config`, then `prefs_user.config`; keybindings load
from `keys.config`, then `keys_user.config`. These files are optional. Settings
writes preserve comments and unrelated preferences. Valid edits apply live;
invalid edits keep the previous working configuration.

```text
# prefs_user.config
page_layout vertical
smooth_scroll 1
wheel_scroll_multiplier 2.0
document_theme 1
epub_font_size 14
highlight_color_a 0.94 0.64 1.0
```

```text
# keys_user.config
next_page J
previous_page K
execute_command <C-p>
```

See [default preferences](assets/prefs.config) for supported names and values.
Booleans use `0` or `1`; colors use three RGB values between `0` and `1`.
Library saves are atomic. Importing a library backs up the current library before
merging. Source databases are opened read-only.

Thinread keeps up to 256 recent documents and 512 navigation steps. Older
documents keep their annotations and reading positions. When copying an active
library manually, copy its adjacent `.imports` directory too. The `:export`
command and pre-import backups include the retained originals in a single JSON file.

Useful commands:

```text
:enter_visual_mark_mode
:import /path/to/library.json
:import_sqlite /path/to/database-directory
:import_report
:retry_imports
:export /path/to/backup.json
:import_annotations
:embed_annotations /path/to/annotated-copy.pdf
:copy_image
:export_image /path/to/selection.png
```

## Command line

```sh
thinread paper.pdf --page 12
thinread first.pdf second.pdf
thinread paper.pdf --execute-command 'search compiler'
thinread --inspect book.epub
thinread --config /path/to/settings --library /path/to/library.json paper.pdf
```

`--execute-command` is repeatable. Additional launches forward requests to the
running instance for that library. Separate library files allow isolated sessions.

Mouse-wheel scrolling uses a short, crisp animation by default. Enable
**Settings → Scrolling → Classic mouse-wheel glide** to restore the original
longer animation. Under **Settings → Appearance**, **Page separators** adds thin
lines between pages and **Scrollbar** enables click and drag navigation.
Both appearance options default to off. The scrollbar is a thumb with no track
that appears while you scroll or move the pointer to the window's right edge,
then fades out. It follows horizontal strip layouts along the bottom edge.

These options can also be saved with `set_preference wheel_scroll_glide 1`,
`set_preference page_separators 1`, and `set_preference scrollbar 1`.

## Continuous integration

[GitHub Actions](https://github.com/Shallow-Seek/thinread/actions/workflows/build.yml) runs
formatting, Clippy, native tests, release builds and portable CLI checks on Linux
x86-64 and ARM64. Every successful build uploads portable executables, AppImages and checksums as
workflow artifacts. Version tags publish both architectures to GitHub Releases;
tags containing a suffix such as `-alpha` produce prereleases.

CI also opens the portable and AppImage under Xvfb with IPv4/IPv6 sockets denied,
and verifies that a visible X11 window survives startup. Desktop interaction smoke
tests run separately on a real Wayland/Hyprland session.

## Development

Run `cargo test --locked` for display-independent regression tests. Tab
sessions use temporary files and keyboard tests feed synthetic keystrokes into
the reader’s shortcut handling. To run just these tests, use
`cargo test --locked --bin thinread`. The Wayland smoke scripts cover compositor
behavior and pointer interactions that require a real window.

```sh
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

Wayland smoke scripts in `scripts/` exercise real interactions using isolated
settings and libraries. They require Hyprland; screenshot/input checks also use
local desktop tools. For example:

```sh
python3 scripts/memory_smoke.py --binary target/release/thinread
python3 scripts/settings_smoke.py paper.pdf --binary target/release/thinread
python3 scripts/reload_smoke.py --binary dist/thinread --no-tools
python3 scripts/epub_smoke.py examples/reading-lab.epub --binary dist/thinread --no-tools
```

The memory check visits 121 pages and samples resident memory. It also reports
GPU memory when `nvidia-smi` provides per-process accounting.

Command descriptions live in `assets/command_docs.json`. Run
`python3 scripts/command_inventory.py` after changing the dispatcher or descriptions.
See [implementation notes](docs/PORTING.md), [validation](docs/VALIDATION.md) and
[the roadmap](docs/ROADMAP.md).

## License and credits

Project source is licensed GPL-3.0-or-later. MuPDF uses AGPL-3.0; distributions of
the combined executable must meet the applicable license requirements. GPUI,
fonts, icons and bundled libraries retain their own licenses and attribution.
See [LICENSE](LICENSE) and [third-party notices](THIRD_PARTY.md).

## Example documents

The documents in [examples/](examples/) contain original text and generated
geometric graphics, dedicated to the public domain under **CC0-1.0**. No commercial
books or downloaded publications are bundled. They cover PDF reading, nested
contents, image-only pages, EPUB reflow and a 1,220-page indexing workload.

Regenerate them with `python3 scripts/generate_examples.py`. See the
[fixture dedication](examples/LICENSE) and [fixture guide](examples/README.md).
