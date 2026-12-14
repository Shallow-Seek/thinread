# Omapdf

[![Linux builds](https://github.com/qwlp/omapdf/actions/workflows/build.yml/badge.svg)](https://github.com/qwlp/omapdf/actions/workflows/build.yml)

A native Wayland PDF, EPUB and DjVu reader for Linux, built in Rust with GPUI and MuPDF.
Keyboard navigation, smooth scrolling, research tools and an interface that follows
your Omarchy theme.

![Omapdf on Wayland with Omarchy document colors and a highlighted CC0 sample](docs/images/omapdf.png)

## Install

**Arch Linux (AUR):**

```sh
yay -S omapdf-bin
```

This installs the reader, desktop entry and icons. No build step or FUSE is
required. Any other AUR helper works too.

**Any other Linux:** download the portable executable for your architecture
from [GitHub Releases](https://github.com/qwlp/omapdf/releases) —
`omapdf-linux-x86_64` or `omapdf-linux-aarch64` — then:

```sh
chmod +x omapdf-linux-x86_64
./omapdf-linux-x86_64 paper.pdf
```

Release AppImages use names such as `Omapdf-0.0.16-x86_64.AppImage`.
Mark the file executable and launch it; if FUSE is unavailable, run it with
`--appimage-extract-and-run`. SHA-256 checksum files accompany every download.
The current version is **0.0.16**.

Both forms run on Linux Wayland or X11 desktops and prefer your host GPU drivers.
The standalone executable requires a working host Vulkan driver. The AppImage
includes a Mesa Lavapipe CPU fallback for machines without a hardware Vulkan device.
Wayland is preferred when both display environments are available.
To make Omapdf your default PDF reader afterward:

```sh
xdg-mime default io.omapdf.desktop application/pdf
```

## Why I’m making this

I started Omapdf after getting frustrated with Sioyek as my default PDF reader
on Omarchy. I liked its reading and research tools, but wanted smooth scrolling,
a simpler interface and settings that were easier to use.

Omapdf runs directly on Wayland, follows my Omarchy theme and font, and handles
both papers and books. Document processing is built in, so there are no Poppler
or Calibre commands to install.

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
- EPUB code uses the Omarchy monospace font selected at startup. Restart Omapdf
  after changing that font to refresh code layout.
- Narrow pages use smaller side margins and more compact code listings.
- Adjustable text size, line spacing, page width and page height.
- Background reflow with text anchors that relocate reading positions, bookmarks,
  marks and matching highlights.
- The same search, annotations, layouts and reading history used for PDFs.

### SyncTeX

Word-precise navigation between TeX sources and PDFs compiled with `-synctex=1`.
SyncTeX records only lines; Omapdf matches words on both sides to find the exact
word.

- **Inverse search:** Ctrl+click a word to open its source position in your
  editor. By default Omapdf asks VimTeX to jump in the Neovim instance that has
  the project open and puts the cursor on the clicked word, by byte position, so
  it stays exact on lines wrapped with `linebreak`. For another editor, set
  `inverse_search_command`; `%{file}`, `%{line}`, `%{column}` (character) and
  `%{byte_column}` are replaced:

  ```
  inverse_search_command code --goto %{file}:%{line}:%{column}
  ```

  On PDFs without a SyncTeX file, Ctrl+click keeps following references.
- **Forward search:** `omapdf --synctex-forward LINE:COLUMN:FILE paper.pdf`
  shows the PDF, scrolls to the source position and highlights the word under the
  cursor. COLUMN is a 1-based byte column, as Vim's `col('.')` reports it. A
  running Omapdf reuses the tab that shows the PDF. With VimTeX:

  ```lua
  vim.g.vimtex_view_method = 'general'
  vim.g.vimtex_view_general_viewer = 'omapdf'
  vim.g.vimtex_view_general_options = '--synctex-forward @line:@col:@tex @pdf'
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
Omapdf is still under active development.

## Build and run

You need a Rust toolchain, a C/C++ build toolchain for the bundled native dependencies,
`pkg-config`, and the development libraries needed by GPUI’s Linux Wayland and X11 backends.
The build targets Linux x86-64 and ARM64. Portable packages are built natively
on each architecture.

```sh
cargo build --release --locked
./target/release/omapdf paper.pdf
./target/release/omapdf book.epub
```

Build the portable executable after building the release reader:

```sh
python3 scripts/build_portable.py
./dist/omapdf paper.pdf
```

Or use `make portable` to run both steps. Portable packaging uses `ldd` and
`readelf` to collect the local user-space runtime. On first launch, the executable
extracts a private, versioned runtime under `$XDG_CACHE_HOME/omapdf/runtime`.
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

This creates `dist/omapdf-appimage` for packaging and keeps `dist/omapdf` lean.

Check portable library resolution with `python3 scripts/portable_runtime_smoke.py`.
Release CI builds inside Ubuntu 22.04 containers on both architectures and uses
`--max-glibc 2.35` to check every embedded ELF file, including bundled libraries.
Add `--gpu` to also exercise Vulkan instance creation and host ICD/layer loading
under the reader's exact library search path (requires a C compiler). A real window smoke test additionally exercises GPUI shader pipelines:
`python3 scripts/wayland_smoke.py --binary ./dist/omapdf examples/reading-lab.pdf`.
A shader compilation failure can have a separate cause from ICD loading; capture
`VK_LOADER_DEBUG=all RUST_LOG=info RUST_BACKTRACE=full ./dist/omapdf paper.pdf`
when reporting one, together with `vulkaninfo --summary` and the driver version.

To install the portable build and desktop entry for your user:

```sh
make install PREFIX="$HOME/.local"
```

Then choose Omapdf as your PDF reader in your desktop’s application settings, or:

```sh
xdg-mime default io.omapdf.desktop application/pdf
```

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

The toolbar is hidden by default; the page number and zoom level show briefly
in the bottom-right corner when they change. Run `toggle_toolbar` or turn on
**Settings → Appearance → Toolbar** to show it. Press `t` to open the sidebar,
and use the buttons at its top to switch between the table of contents and
page thumbnails (`toggle_contents` and `toggle_thumbnails` do the same). Launch Omapdf without a file to
restore the main window’s tabs and active document. Launching with file
arguments starts with those documents. Tabs opened in separate windows are
outside the saved tab session.

## Configuration and library

Omapdf uses the XDG directories:

| Contents | Default location |
| --- | --- |
| Configuration | `~/.config/omapdf/` |
| Reading history and annotations | `~/.local/share/omapdf/library.json` |
| Retained import originals | `~/.local/share/omapdf/library.json.imports/` |
| Tab session | `~/.local/share/omapdf/library.json.tabs.json` |
| Portable runtime | `~/.cache/omapdf/runtime/` |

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

Omapdf keeps up to 256 recent documents and 512 navigation steps. Older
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
omapdf paper.pdf --page 12
omapdf first.pdf second.pdf
omapdf paper.pdf --execute-command 'search compiler'
omapdf --inspect book.epub
omapdf --config /path/to/settings --library /path/to/library.json paper.pdf
```

`--execute-command` is repeatable. Additional launches forward requests to the
running instance for that library. Separate library files allow isolated sessions.

Mouse-wheel scrolling uses a short, crisp animation by default. Enable
**Settings → Scrolling → Classic mouse-wheel glide** to restore the original
longer animation. Under **Settings → Appearance**, **Page separators** adds thin
lines between pages and **Scrollbar** enables click and drag navigation.
Both appearance options default to off. The scrollbar follows horizontal strip
layouts horizontally.

These options can also be saved with `set_preference wheel_scroll_glide 1`,
`set_preference page_separators 1`, and `set_preference scrollbar 1`.

## Continuous integration

[GitHub Actions](https://github.com/qwlp/omapdf/actions/workflows/build.yml) runs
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
`cargo test --locked --bin omapdf`. The Wayland smoke scripts cover compositor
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
python3 scripts/memory_smoke.py --binary target/release/omapdf
python3 scripts/settings_smoke.py paper.pdf --binary target/release/omapdf
python3 scripts/reload_smoke.py --binary dist/omapdf --no-tools
python3 scripts/epub_smoke.py examples/reading-lab.epub --binary dist/omapdf --no-tools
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
