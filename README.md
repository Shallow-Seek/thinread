<p align="center">
  <img src="assets/icons/logo.png" alt="Thinread icon" width="128">
</p>

<h1 align="center">Thinread</h1>

<p align="center">
  <b>A minimal PDF and DjVu reader for Wayland, made for writing LaTeX.</b><br>
  Rust, GPUI and MuPDF, with no toolbar in the way.<br>
  Word-precise SyncTeX with Neovim and Zed, and a preview that redraws as you type.
</p>

<p align="center">
  <img alt="version" src="https://img.shields.io/badge/dynamic/toml?url=https%3A%2F%2Fraw.githubusercontent.com%2FShallow-Seek%2Fthinread%2Fmain%2FCargo.toml&query=%24.package.version&prefix=v&label=version&color=1f6feb">
  <img alt="Rust 2024" src="https://img.shields.io/badge/Rust-2024-dea584?logo=rust&logoColor=white">
  <img alt="Wayland native" src="https://img.shields.io/badge/Wayland-native-ffbc00?logo=wayland&logoColor=white">
  <img alt="Reads PDF and DjVu" src="https://img.shields.io/badge/reads-PDF%20%C2%B7%20DjVu-6f42c1">
  <img alt="LaTeX live preview and SyncTeX" src="https://img.shields.io/badge/LaTeX-live%20preview%20%C2%B7%20SyncTeX-008080">
  <a href="https://github.com/qwlp/omapdf"><img alt="Fork of Omapdf" src="https://img.shields.io/badge/fork%20of-Omapdf-555555"></a>
  <img alt="License GPL-3.0-or-later" src="https://img.shields.io/badge/license-GPL--3.0--or--later-3da639">
</p>

<p align="center">
  <img src="docs/images/thinread.webp" width="480" alt="Thinread in dark mode searching the PGF/TikZ manual: matches highlighted on the page and listed with their page numbers above the search box">
</p>

Thinread is a fork of [Omapdf](https://github.com/qwlp/omapdf) by qwlp, which
began as a rewrite of Sioyek. Almost all of the reader comes from Omapdf, and
it keeps Omapdf's license (GPL-3.0-or-later).

This README has two parts:

1. **[Thinread](#what-thinread-adds)**: what this fork adds, how to install it,
   and how to set up SyncTeX and the live LaTeX preview.
2. **[Omapdf's README](#part-2-omapdfs-readme)**: the reader it is built on
   (reading, search, annotations, keys, configuration, building), kept from
   the original with the names changed to Thinread.

## What Thinread adds

- **Live LaTeX preview.** `thinread --lsp` runs beside texlab in Neovim or Zed
  and redraws the paragraph you are typing in about 0.1 s, from the unsaved
  buffer, with exactly LuaLaTeX's output. See [the setup guide](#live-latex-preview).
- **Word-precise SyncTeX.** Forward and inverse search land on the word, not
  just the line, in both directions. Each editor can name its own inverse
  search command, so Neovim and Zed can share one reader.
  See [SyncTeX](#synctex-with-neovim-and-zed).
- **DjVu** through the pure-Rust `djvu-rs` decoder, with its OCR text layer for
  search and selection and its bookmarks as the table of contents.
- **A minimal interface.** No toolbar by default (the page number sits in the
  bottom-right corner); several tabs show as thin coloured marks on the left
  edge, `3gt` goes to the third and `gl` shows the tab bar; `tc` and `tt`
  open a movable, resizable sidebar with the table of contents or page
  thumbnails; `W`
  fits the width with the page's empty margins cropped, minimal and adjustable search window.


## Install

On Arch Linux, build a pacman package as your own user and install it. Clone
with the realtime-tex submodule, which the live preview is built from:

```sh
git clone --recurse-submodules https://github.com/Shallow-Seek/thinread.git
cd thinread
make package
sudo pacman -U dist/thinread-*.pkg.tar.zst
```

In an existing checkout, run `git submodule update --init` first.

This installs `/usr/bin/thinread`, a launcher entry (`io.thinread.desktop`) and
the icon. Run `git pull --recurse-submodules` and the last two commands again
to upgrade, and `sudo pacman -R thinread` (or `paru -R thinread`) to remove it.
Each commit gets a newer package version (`0.0.16.r131.g1a2b3c4`). Thinread is
not in the AUR, so `paru -Syu` does not update it.

Without pacman, `make portable && sudo make install` installs under
`/usr/local`, and `sudo make uninstall` removes it. Building needs a Rust
toolchain and the libraries listed in [Build and run](#build-and-run).

## Live LaTeX preview

The live preview shows your document as you type, before you save.

### How it works

`thinread --lsp` is a small language server. Your editor starts it and sends it every change of every open `.tex` buffer. It does nothing
else until you start the preview for a project. Then it runs a
[realtime-tex](https://github.com/HenryXiaoYang/realtime-tex) session (rtex):
a LuaLaTeX process that has already loaded your preamble.

- **Each keystroke** retypesets only the paragraph you are editing. Thinread
  draws the new lines over the page about 0.1 s later.
- **When you pause**, a full LuaLaTeX pass in the background updates page
  breaks, floats, references, the table of contents and bibliographies, and
  Thinread reloads the page.

The output is exactly what LuaLaTeX produces: the same line breaks and glyphs.
The preview opens in its own tab of the running Thinread, or starts Thinread
if none is running. LuaLaTeX runs inside the language server, not inside the
reader, so a hanging or crashing document cannot take the reader down.

A document can run Lua with your privileges, so a project is only ever
compiled after you start its preview yourself.

### Requirements

- **TeX Live with LuaLaTeX** and a LaTeX kernel from 2021 or later. Only
  LuaLaTeX is supported: documents that need pdfLaTeX or XeLaTeX features
  won't preview. `lualatex` must be on the `PATH` your editor starts language
  servers with, or set `RTEX_TEXLIVE_BIN` to TeX Live's `bin` directory.
  `kpsewhich` must be on the same `PATH`.
- **Thinread built with the realtime-tex submodule** (see [Install](#install)).
  The rtex TeX support files are embedded in the binary; nothing else needs
  installing.
- **An editor that runs a second language server for LaTeX** and offers code
  actions. Setup for Zed and Neovim follows.

Check TeX Live from the terminal you start your editor from:

```sh
lualatex --version
kpsewhich -format=map pdftex.map
```

### Zed

The preview needs Zed's **LaTeX** extension (install it from Zed's Extensions
page); it provides the LaTeX language and texlab.

Then install Thinread's extension, which starts `thinread --lsp` for LaTeX
files. A ready-made copy is committed, so you don't need Rust or a wasm
toolchain: copy two files into Zed's installed-extensions folder.

```sh
mkdir -p ~/.local/share/zed/extensions/installed
cp -r editors/zed/prebuilt/thinread-live ~/.local/share/zed/extensions/installed/
```

Restart Zed. **Thinread Live** appears on the Extensions page
(`zed: extensions`), where you can also uninstall it. With Flatpak Zed or a
custom data folder the destination differs; see
[editors/zed/README.md](editors/zed/README.md). The extension runs `thinread`
from `PATH`, or `/usr/bin/thinread`.

To start the preview, open a `.tex` file, press `Ctrl+.` (code actions) and
choose **Thinread: start live preview**.

### Neovim

Neovim 0.11 or later. Register the server beside texlab (or beside VimTeX
alone, which needs no texlab), for example in your LSP configuration:

```lua
vim.lsp.config('thinread', {
  cmd = { '/usr/bin/thinread', '--lsp' },
  filetypes = { 'tex', 'plaintex' },
})
vim.lsp.enable('thinread')
```

Open a `.tex` file and check that the server is attached with
`:checkhealth vim.lsp`. To start the preview, run the code action
**Thinread: start live preview** with `gra` (Neovim's default mapping) or
`:lua vim.lsp.buf.code_action()`.

### Using it

1. Open any file of the project. Thinread finds the main file through a
   `% !TEX root = …` comment, a `\documentclass` in the file itself, or a
   file in the same folder or one folder up that includes this one.
2. Run the code action **Thinread: start live preview**. The first pass loads
   the preamble and can take a few seconds; then the preview opens in a live
   tab at your cursor, the word highlighted, and follows your typing.
3. While it runs, **Thinread: show live preview** brings the tab back if you
   closed it, again at your cursor, and **Thinread: stop live preview** turns
   it off and closes its tab. Quitting the editor also ends the preview but
   leaves the tab open as an ordinary PDF; forward search then goes to the
   compiled PDF. Nothing is remembered: start the preview again next time.

Forward and inverse search work in the live tab too. A forward search
(VimTeX's `\lv`, or the Zed task in [SyncTeX](#synctex-with-neovim-and-zed))
goes to the live tab while the preview runs, and to the compiled PDF once you
stop it. Ctrl+click in the live tab jumps back to the source. Forward search
never starts the preview: only the code actions turn it on and off.

The preview does not replace your build. Your editor or `latexmk` still writes
the real PDF; the preview writes its own under `~/.cache/thinread/live/`.

### Faster updates

Font shaping costs more than anything else. With fontspec's default OpenType
shaping, a paragraph takes several times longer to retypeset than with basic
shaping. For Latin, Greek and Cyrillic text, basic shaping gives the same
result:

```latex
\usepackage{fontspec}
\setmainfont{TeX Gyre Pagella}[Renderer=Basic]
```

or classic fonts (`\usepackage[T1]{fontenc}` with `\usepackage{lmodern}`). To
make basic shaping the default for every document, add this line to a copy of
`fontspec.cfg` in your TEXMFHOME (`kpsewhich -var-value TEXMFHOME`, then
`tex/latex/fontspec.cfg`):

```latex
\defaultfontfeatures+{Renderer=Basic}
```

Scripts that need complex shaping (Arabic, Indic scripts) need the default
renderer; they still update live, only slower. Edits to the preamble restart
the live engine, and long paragraphs take longer than short ones.

### Limits

These come from realtime-tex ([details](https://github.com/HenryXiaoYang/realtime-tex/blob/main/docs/live-editing.md)):

- When rtex can't prove a live result would be exact (preamble edits, the
  table of contents, margin notes, text that depends on page state), that
  paragraph updates with the next background pass instead.
- Pages with TikZ or other vector drawings are redrawn from the background
  pass, not on each keystroke.
- `\input` and `\include` are followed, but not file names built from macros,
  `\includeonly` or `\import`.
- `biber`, `bibtex` and `makeindex` run automatically; `xindy` and
  `makeglossaries` don't.

### Troubleshooting

- **Nothing happens after the code action.** Read the language server's log:
  `zed: open log` in Zed, `:LspLog` in Neovim (with nvim-lspconfig). "lualatex not found on PATH"
  means the editor was started without TeX Live on its `PATH`: a desktop
  launcher often doesn't read your shell profile. Start the editor from a
  terminal, or set `RTEX_TEXLIVE_BIN`.
- **The code action is missing.** The server isn't attached to the buffer.
  In Zed, check that the LaTeX extension is installed and the file's language
  is LaTeX; in Neovim, check `:checkhealth vim.lsp`.
- **The document fails in the preview but builds with pdfLaTeX.** It needs
  LuaLaTeX; build it once with `lualatex` to see the error.
- **Updates are slow.** See [Faster updates](#faster-updates).

Live builds go to `~/.cache/thinread/live/` and can be deleted at any time.

## SyncTeX with Neovim and Zed

Word-precise navigation between TeX sources and PDFs compiled with `-synctex=1`.
SyncTeX records only lines; Thinread matches words on both sides to find the
exact word.

### Inverse search

Ctrl+click a word to open its source position in your editor. By default
Thinread asks VimTeX to jump in the Neovim instance that has the project open
and puts the cursor on the clicked word, by byte position, so it stays exact on
lines wrapped with `linebreak`. For another editor, set
`inverse_search_command`; `%{file}`, `%{line}`, `%{column}` (character) and
`%{byte_column}` are replaced:

```text
inverse_search_command code --goto %{file}:%{line}:%{column}
```

An editor can also name itself when it opens the PDF, as Zathura's `-x` does:
`--inverse-search COMMAND` (same placeholders) sends Ctrl+clicks in that tab
back to it. A forward search without it goes back to the default editor, so
Neovim and another editor can share one Thinread.

On PDFs without a SyncTeX file, Ctrl+click keeps following references.

### Forward search

`thinread --synctex-forward LINE:COLUMN:FILE paper.pdf` shows the PDF, scrolls
to the source position and highlights the word under the cursor. COLUMN is a
1-based byte column, as Vim's `col('.')` reports it. A running Thinread reuses
the tab that shows the PDF.

Without a PDF, `--synctex-forward` shows the project's: Thinread finds the main
file (`%!TEX root`, `\documentclass`, or the file that `\input`s this one) and
its PDF, or the live tab while the live preview runs.

### Neovim with VimTeX

```lua
vim.g.vimtex_view_method = 'general'
vim.g.vimtex_view_general_viewer = 'thinread'
vim.g.vimtex_view_general_options = '--synctex-forward @line:@col:@tex @pdf'
```

`\lv` then forward-searches, and Ctrl+click returns to Neovim.

### Zed

With Zed's LaTeX extension, set texlab's forward search in Zed's
`settings.json`. Stock texlab passes only the line; the patched texlab in
`packaging/texlab` (`make texlab-package`, pacman package `texlab-wordsync`)
adds `%c`, the cursor's byte column, and follows the cursor as it moves. texlab
drops a lone `%`, so Thinread's placeholders are written `%%{...}`:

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

For a "show here" key that neither saves nor builds, add a task that runs the
forward search without a PDF. `$ZED_COLUMN` is already a byte column. In
`~/.config/zed/tasks.json`:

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

## Ask AI about what you read

Thinread has no chat window. **Ask AI…** in the right-click menu (command
`ask_ai`) sends a question about what you are reading to an AI assistant, and
you read the answer and keep talking in the assistant's own window. It sends
one of these:

- the area you selected with `select_rect`, as a PNG image, with any text inside it;
- otherwise the text you selected;
- otherwise the text of the page you right-clicked. A scanned page with no text layer goes as an image.

It always adds the file's path and the page number. Type the question at the
`Ask AI` prompt; Enter alone asks "Explain this." Each book has one chat, and
Ask AI keeps asking there. **Ask AI in a new chat…** (`ask_ai_new`) starts a
new chat for the book, and **Choose AI chat…** (`ai_chats`) lists the chats
Thinread has used and moves the book to the one you pick. The commands have no
default keys; bind them in `keys_user.config`, for example `ask_ai af`.

Thinread tells the assistant nothing beyond your question unless you write
instructions in `ai_instructions.md` (Settings → Configuration → AI
instructions). They are sent at the start of each chat, and again with a
chat's next question after you change them.

By default the question goes to DeepSeek Harness
running as `dsh web` with the `dsh-acp-server` plugin. The answer shows in its
browser tab. The bundled helper `thinread-dsh-ask` needs Node.js. It reads the
token from `~/.dsh/acp-token` or `DSH_ACP_TOKEN`, and the address from
`DSH_ACP_URL` (default `http://127.0.0.1:3080`).

DeepSeek Harness is the only assistant Thinread supports. To send questions
elsewhere, set `ai_command` in `prefs_user.config` to a program of your own
that handles `send REQUEST.json`, `list BOOK` and `pin BOOK ID`;
[docs/ASK_AI_HELPERS.md](docs/ASK_AI_HELPERS.md) describes the protocol.

## Interface

With several documents open, each tab appears as a coloured mark on the left
edge of the window: hover a mark to see its file's path, click it to switch, and
middle-click it to close the tab. `gt` and `gT` switch to the next and
previous tab, and `3gt` to the third, as in Vim; marks count from the top.
`gl` (`tab_overview`) shows the numbered tab bar over the page, and hides it
again. Turn off **Settings → Appearance → Tab marks** to keep the tab bar along
the top. Hover a tab in the bar to see its file's path.

The toolbar is hidden by default; the page number then stays in the
bottom-right corner. Run `toggle_toolbar` or turn on
**Settings → Appearance → Toolbar** to show it. Press `tc` for the table of
contents or `tt` for page thumbnails: they open in a sidebar that floats over
the page, and the same keys switch between them or close it (so does Escape
after clicking the sidebar). Drag the strip along its top to move it, and its
right edge, bottom edge or corner to resize it. A wide sidebar shows thumbnails
in columns (`thumbnail_width` sets their least width). The sidebar opens with
the keys: the arrows, Page Up, Page Down, Home and End choose a thumbnail or
heading, Enter opens it, Left and Right fold the table of contents, and Escape
closes it; a click on the page gives the keys back to the document. Its
scrollbar shows at its right edge when the pointer comes near or the list
scrolls: drag it, or press the track, to run through the pages.

---

# Part 2: Omapdf's README

Everything below is Omapdf's README, which describes the reader Thinread is
built on. Commands, paths and the binary name are changed to Thinread's so
they work as written; otherwise it follows
[the original](https://github.com/qwlp/omapdf#readme), where you can also find
Omapdf's own releases and AUR package.

## Features

### Reading

- PDF support through the bundled native MuPDF engine.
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

### Desktop and appearance

- Native Wayland windows and GPU rendering through GPUI.
- A built-in dark palette and the bundled Noto Sans interface font.
- Optional document colors that draw pages in the reader's paper and ink colors
  while preserving embedded images and colored figures.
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

Launch Thinread without a file to restore the main window’s tabs and active
document. Launching with file arguments starts with those documents. Tabs
opened in separate windows are outside the saved tab session.

Restoring opens only the active tab at startup. Half a second later the other
tabs are opened one at a time, each with the page you last read drawn ahead;
a tab's search index is built when you first show it. The window opens at the
size it had last time, so a tiling compositor such as niri does not resize it
after the first frame.

## Configuration and library

Thinread uses the XDG directories:

| Contents | Default location |
| --- | --- |
| Configuration | `~/.config/thinread/` |
| Reading history and annotations | `~/.local/share/thinread/library.json` |
| Retained import originals | `~/.local/share/thinread/library.json.imports/` |
| Tab session | `~/.local/share/thinread/library.json.tabs.json` |
| Last window size | `~/.cache/thinread/viewport-v1.json` |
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
highlight_color_a 0.94 0.64 1.0
```

```text
# keys_user.config
next_page J
previous_page K
execute_command <C-p>
```

The right-click menu lists the items in [menu.config](assets/menu.config).
Put your own list in `menu_user.config` (Settings → Right-click menu starts it
from the default): one command per line, as in the command palette, with an
optional label; `-` for a separator; `colors` and `layouts` for those rows.
Items that need a selection hide without one. Link, reference and highlight
items are built in and appear on their own when you right-click one.

```text
# menu_user.config
copy
search_selected_text   Find
add_highlight_with_current_type
colors
-
ask_ai
copy_file_path         Copy path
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
thinread --inspect paper.pdf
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
contents, image-only pages and a 1,220-page indexing workload.

Regenerate them with `python3 scripts/generate_examples.py`. See the
[fixture dedication](examples/LICENSE) and [fixture guide](examples/README.md).
