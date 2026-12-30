<div align="center">
  <img src="assets/icons/logo.png" width="96" alt="Thinread icon">
  <h1>Thinread</h1>
  <p><b>A quiet PDF reader for writing LaTeX: type in your editor, watch the page change.</b></p>
  <p>Reads PDF and DjVu on macOS and Linux, with word-precise SyncTeX for Neovim and Zed and no toolbar in the way.</p>
  <p>
    <a href="https://github.com/Shallow-Seek/thinread/releases/latest"><img src="https://img.shields.io/badge/dynamic/toml?url=https%3A%2F%2Fraw.githubusercontent.com%2FShallow-Seek%2Fthinread%2Fmain%2FCargo.toml&amp;query=%24.package.version&amp;prefix=v&amp;label=version&amp;color=1f6feb" alt="Version"></a>
    <a href="#quick-start"><img src="https://img.shields.io/badge/macOS-Apple%20Silicon-555555?logo=apple&amp;logoColor=white" alt="macOS on Apple Silicon"></a>
    <a href="#quick-start"><img src="https://img.shields.io/badge/Linux-Wayland-ffbc00?logo=wayland&amp;logoColor=white" alt="Linux on Wayland"></a>
    <a href="Cargo.toml"><img src="https://img.shields.io/badge/Rust-2024-dea584" alt="Rust 2024"></a>
    <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--or--later-3da639" alt="GPL-3.0-or-later"></a>
  </p>
  <p>
    <a href="#quick-start">Quick start</a> ·
    <a href="#write-latex-with-it">LaTeX</a> ·
    <a href="#reading">Reading</a> ·
    <a href="#keys">Keys</a> ·
    <a href="docs/guide.md">Guide</a> ·
    <a href="docs/development.md">Development</a>
  </p>
  <img src="docs/images/thinread.webp" width="480" alt="Thinread in dark mode searching the PGF/TikZ manual: matches highlighted on the page and listed with their page numbers above the search box">
  <p><sub>Searching the PGF/TikZ manual: every match is marked on the page and listed with its page number.</sub></p>
</div>

## Quick start

| Your system | How to install |
| --- | --- |
| **macOS** (Apple Silicon, macOS 11+) | Download the app and drag it into Applications: [steps](#macos) |
| **Arch Linux** | Build a pacman package: [steps](#arch-linux) |
| **Other Linux** | Build it and run `make install`: [steps](#other-linux) |

### macOS

1. Download `Thinread-<version>-macos-arm64.dmg` from the
   [latest release](https://github.com/Shallow-Seek/thinread/releases/latest),
   open it and drag Thinread into Applications.
2. Open Thinread. The app isn't notarized by Apple, so macOS blocks it the first
   time: click **Done** in the warning (not Move to Trash), open **System
   Settings → Privacy & Security**, scroll to the message about Thinread and
   click **Open Anyway**. From then on it opens normally.
3. Add the `thinread` command, which the terminal, Zed and Neovim use. Run this
   once in Terminal; it asks for your password:

   ```sh
   sudo mkdir -p /usr/local/bin
   sudo ln -sf /Applications/Thinread.app/Contents/MacOS/thinread /usr/local/bin/thinread
   ```

To upgrade, replace the app in Applications with the new one; the command keeps
working.

### Arch Linux

Clone with the realtime-tex submodule, which the live preview is built from
(in an existing checkout, run `git submodule update --init` first):

```sh
git clone --recurse-submodules https://github.com/Shallow-Seek/thinread.git
cd thinread
make package
sudo pacman -U dist/thinread-*.pkg.tar.zst
```

This installs `/usr/bin/thinread`, its launcher entry and icon. To upgrade, run
`git pull --recurse-submodules` and the last two commands again; to remove it,
`sudo pacman -R thinread`. Thinread is not in the AUR, so `paru -Syu` won't
update it.

### Other Linux

With [what the build needs](docs/development.md#build-and-run) installed:

```sh
git clone --recurse-submodules https://github.com/Shallow-Seek/thinread.git
cd thinread
make portable
sudo make install
```

This installs `/usr/local/bin/thinread`, its launcher entry and icon.
`sudo make uninstall` removes them.

### First read

Open a PDF or DjVu file with `thinread paper.pdf`, from Finder or your Linux
launcher, or by dropping it on the window. Scroll with <kbd>j</kbd> and
<kbd>k</kbd>, search with <kbd>/</kbd>, and press <kbd>?</kbd> for help.
Thinread reopens your tabs and reading positions next time.

**On a Mac, press Cmd where this page says Ctrl**, and Cmd+click where it says
Ctrl+click.

## Write LaTeX with it

| What you want | What Thinread does |
| --- | --- |
| See each keystroke on the page | The live preview redraws the paragraph you type in about 0.1 s, before you save, exactly as LuaLaTeX sets it. LaTeX's errors are underlined in the editor |
| Jump from the source to the PDF | Shows the word under your cursor, or the symbol inside a formula, not just the line |
| Jump from the PDF to the source | <kbd>Ctrl</kbd>+click a word or a symbol in a formula. Neovim and Zed can share one reader |

### In Zed

One extension sets up everything: colours and outline, completion and errors
from texlab, LuaLaTeX builds, both jumps and the live preview. You need TeX Live
and the `thinread` command; on a Mac, that is [step 3](#macos) of the
installation. Jumping back to Zed also needs the `zed` command, which on a Mac
you add by running `cli: install cli binary` from Zed's command palette.
Close Zed and run:

```sh
curl -fsSL https://raw.githubusercontent.com/Shallow-Seek/thinread/main/editors/zed/install.sh | sh
```

Then open a `.tex` file:

- **Save** builds the PDF and shows your place in Thinread.
- <kbd>Ctrl</kbd>+<kbd>.</kbd> → **Thinread: start live preview** shows your
  typing on the page as you go.

It replaces the [LaTeX extension](https://github.com/rzukic/zed-latex) from Zed's
Extensions page. What changes:

| | LaTeX 0.2.3 | Thinread LaTeX |
| --- | --- | --- |
| Colours appear after starting Zed | 0.88 s | **0.42 s** |
| Outline | Sections | Also theorems, figures and tables, Beamer slides, exam questions and their parts |
| Indentation | Same as the line above | Follows environments and `\[ \]`, but not `verbatim` or code |
| Typing `\left(` | Adds `)` | Adds `\right)` |
| Brackets close by themselves before `)` `,` `.` | No | Yes |
| texlab settings | The ones it knows | All of them |
| Live preview with live error messages | No | Yes, with Thinread |

<sub>Time from launch to colours in a short file: the median of 7 launches of Zed
1.34.0 on an Intel i7-12700K under Linux. [Why it's faster](editors/zed/README.md#loading-time)</sub>

Jumping to the exact word, not just the line, also needs a
[patched texlab](docs/guide.md#synctex-in-zed).
[Shortcuts, settings and how to undo it](editors/zed/README.md)

### In Neovim

Three VimTeX settings make `\lv` and <kbd>Ctrl</kbd>+click work, and a few lines
of LSP configuration add the live preview:
[jumps](docs/guide.md#synctex-in-neovim-with-vimtex) ·
[live preview](docs/guide.md#live-preview-in-neovim)

### About the live preview

The live preview is built on [realtime-tex](https://github.com/HenryXiaoYang/realtime-tex)
by Henry Yang, which retypesets only the paragraph you edit with an unmodified
LuaTeX; without it there would be no live preview. It needs TeX Live with
LuaLaTeX, and it never compiles a project until you start it yourself:
documents can run Lua.
[Requirements, limits and troubleshooting](docs/guide.md#requirements)

## Reading

| What you want | How |
| --- | --- |
| Fill the screen with text | <kbd>W</kbd> fits the width with the page's empty margins cropped; <kbd>w</kbd> and <kbd>f</kbd> fit the width or the whole page |
| Keep several books open | Tabs show as thin marks at the bottom of the left edge. <kbd>3</kbd><kbd>g</kbd><kbd>t</kbd> goes to the third, <kbd>g</kbd><kbd>l</kbd> lists them by name |
| Find your way around | <kbd>T</kbd> opens the table of contents at the chapter you are reading, <kbd>t</kbd><kbd>t</kbd> shows it as thin bars at the window's edge, and <kbd>t</kbd><kbd>o</kbd> opens page thumbnails in a sidebar you can move and resize |
| Mark what matters | <kbd>h</kbd> highlights in one of 26 colours, <kbd>b</kbd> adds a bookmark, and both can carry comments. Export them into a copy of the PDF |
| Read scans | DjVu books open with their OCR text layer for search and selection, and their bookmarks as the table of contents |
| Ask about a passage | **Ask AI…** in the right-click menu sends the selection, an area or the page to your AI assistant, along with the book's text so it can search it. It needs a script, which you add once: [set it up](#set-up-ask-ai) |

The toolbar is hidden; the page number sits in the bottom-right corner. Turn
it back on in **Settings → Appearance**, along with page separators and a
scrollbar. [The interface in detail](docs/guide.md#interface)

### Set up Ask AI

Thinread talks to no AI service itself: Ask AI runs a script named `ask-ai` in
your configuration folder, and does nothing until you put one there. The
template [`examples/ask-ai`](examples/ask-ai) sends questions to
DeepSeek Harness (`dsh web` with the `dsh-acp-server` plugin) and needs
Node.js 22.7 or newer. Download it on Linux with:

```sh
curl -fL --create-dirs -o ~/.config/thinread/ask-ai https://raw.githubusercontent.com/Shallow-Seek/thinread/main/examples/ask-ai
chmod +x ~/.config/thinread/ask-ai
```

or on macOS with:

```sh
curl -fL --create-dirs -o ~/Library/Application\ Support/thinread/ask-ai https://raw.githubusercontent.com/Shallow-Seek/thinread/main/examples/ask-ai
chmod +x ~/Library/Application\ Support/thinread/ask-ai
```

This replaces any `ask-ai` already there. The script is yours to edit: change
the wording of the prompt in `promptText`, or replace it with a
[script of your own](docs/ASK_AI_HELPERS.md) for another assistant.
[How Ask AI works](docs/guide.md#ask-ai-about-what-you-read)

## Keys

| Key | Action |
| --- | --- |
| <kbd>j</kbd> <kbd>k</kbd> · <kbd>Space</kbd> | Scroll · half a screen |
| <kbd>g</kbd><kbd>g</kbd> · <kbd>G</kbd> | First · last page |
| <kbd>+</kbd> <kbd>-</kbd> · <kbd>L</kbd> | Zoom · cycle layouts |
| <kbd>/</kbd> · <kbd>n</kbd> <kbd>N</kbd> | Search · next and previous match |
| <kbd>Backspace</kbd> | Back to the previous location |
| <kbd>o</kbd> · <kbd>O</kbd> | Open a path · recent documents |
| <kbd>g</kbd><kbd>t</kbd> <kbd>g</kbd><kbd>T</kbd> · <kbd>g</kbd><kbd>q</kbd> | Next and previous tab · close it |
| <kbd>:</kbd> · <kbd>Ctrl</kbd>+<kbd>p</kbd> | Command prompt · palette |
| <kbd>Ctrl</kbd>+<kbd>,</kbd> · <kbd>F8</kbd> | Settings · dark mode |

Rebind any key in `keys_user.config`, and set preferences in
`prefs_user.config` beside it; edits apply while Thinread runs. Both are in
`~/.config/thinread/` on Linux and `~/Library/Application Support/thinread/` on
macOS.
[All keys](docs/guide.md#keys) · [Configuration](docs/guide.md#configuration-and-library) ·
[Command line](docs/guide.md#command-line) · [Commands](docs/COMMANDS.md)

## Contributing

Thinread is Rust, with GPUI for the window and MuPDF for the pages. Run
`cargo test --locked` before sending a change.
[Building, packaging and tests](docs/development.md)

Thinread is a fork of [Omapdf](https://github.com/qwlp/omapdf), which wrote
almost all of the reader. The live preview runs on
[realtime-tex](https://github.com/HenryXiaoYang/realtime-tex), DjVu books open
through [djvu-rs](https://github.com/matyushkin/djvu-rs) by Lev Matyushkin, and
SyncTeX builds on [synctex-parser](https://github.com/DavidLapous/synctex-parser).
Thanks to all of them.

Report problems in
[Issues](https://github.com/Shallow-Seek/thinread/issues) with
`thinread --version`, your system and the steps to reproduce. For a sync or
preview problem, add the relevant lines of the [log](docs/guide.md#log); it
contains file paths, so look it over first.

[GPL-3.0-or-later](LICENSE) · [Third-party notices](THIRD_PARTY.md) ·
[Releases](https://github.com/Shallow-Seek/thinread/releases)
