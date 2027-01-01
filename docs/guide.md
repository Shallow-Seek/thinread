# Thinread guide

Everything the [README](../README.md) leaves out: the live LaTeX preview,
SyncTeX, Ask AI, the interface, keys, configuration and the command line.
On macOS, press Cmd where this guide says Ctrl, and Cmd+click where it says
Ctrl+click. The editor setup below runs the `thinread` command, which on macOS
you add in [step 3 of the installation](../README.md#macos).

- [Live LaTeX preview](#live-latex-preview)
- [SyncTeX with Neovim and Zed](#synctex-with-neovim-and-zed)
- [Ask AI about what you read](#ask-ai-about-what-you-read)
- [Interface](#interface)
- [Keys](#keys)
- [Configuration and library](#configuration-and-library)
- [Command line](#command-line)
- [Log](#log)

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
- **Thinread built with the realtime-tex submodule** (see [Quick start](../README.md#quick-start)).
  The rtex TeX support files are embedded in the binary; nothing else needs
  installing.
- **An editor that runs a second language server for LaTeX** and offers code
  actions. Setup for Zed and Neovim follows.

Check TeX Live from the terminal you start your editor from:

```sh
lualatex --version
kpsewhich -format=map pdftex.map
```

### Live preview in Zed

Install **Thinread LaTeX**, Thinread's extension for Zed. It provides the LaTeX
language, texlab, builds, SyncTeX and the live preview, needs no Rust, and
replaces the LaTeX extension from Zed's Extensions page. Close Zed and run:

```sh
curl -fsSL https://raw.githubusercontent.com/Shallow-Seek/thinread/main/editors/zed/install.sh | sh
```

[editors/zed/README.md](../editors/zed/README.md) has the details, other ways to
install it, and how to change its defaults. The extension runs `thinread` from
`PATH`, or `/usr/bin/thinread` if it isn't there. On macOS there is no
`/usr/bin/thinread`, so [add the command](../README.md#macos) first.

To start the preview, open a `.tex` file, press `Ctrl+.` (code actions) and
choose **Thinread: start live preview**.

### Live preview in Neovim

Neovim 0.11 or later. Register the server beside texlab (or beside VimTeX
alone, which needs no texlab), for example in your LSP configuration:

```lua
vim.lsp.config('thinread', {
  cmd = { 'thinread', '--lsp' },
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

LaTeX's errors appear in the editor while the preview runs, without saving:
the text is underlined about a second after you stop typing, with LaTeX's
message, and cleared once it is fixed. A `{` that is never closed is marked
where it opens. They are labelled "Thinread live", to tell them from the
errors texlab reports after a build. Warnings are left to texlab.

The preview does not replace your build. Your editor or `latexmk` still writes
the real PDF; the preview writes its own under `~/.cache/thinread/live/`
(`~/Library/Caches/thinread/live/` on macOS).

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
  In Zed, check that Thinread LaTeX is installed and the file's language
  is LaTeX; in Neovim, check `:checkhealth vim.lsp`.
- **The document fails in the preview but builds with pdfLaTeX.** It needs
  LuaLaTeX; the editor shows the error, and the preview keeps the last good
  pages.
- **Updates are slow.** See [Faster updates](#faster-updates).

Live builds go to `~/.cache/thinread/live/` (`~/Library/Caches/thinread/live/`
on macOS) and can be deleted at any time.

## SyncTeX with Neovim and Zed

Word-precise navigation between TeX sources and PDFs compiled with `-synctex=1`.
SyncTeX records only lines; Thinread matches words on both sides to find the
exact word, and inside a formula the exact symbol.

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

### SyncTeX in Neovim with VimTeX

```lua
vim.g.vimtex_view_method = 'general'
vim.g.vimtex_view_general_viewer = 'thinread'
vim.g.vimtex_view_general_options = '--synctex-forward @line:@col:@tex @pdf'
```

`\lv` then forward-searches, and Ctrl+click returns to Neovim.

### SyncTeX in Zed

With [Thinread LaTeX](../editors/zed/README.md) nothing needs setting up: saving
builds with LuaLaTeX and shows the place in Thinread, and Ctrl+click returns to
Zed. Stock texlab passes on only the line; the patched texlab in
`packaging/texlab` (`make texlab-package`, pacman package `texlab-wordsync`)
adds `%c`, the cursor's byte column, so Thinread finds the word, and follows the
cursor as it moves.

The extension's task **Thinread: show here** neither saves nor builds. To run it
with VimTeX's `\lv` in vim mode, add to `~/.config/zed/keymap.json`:

```json
{ "context": "Editor && vim_mode == normal && extension == tex",
  "bindings": { "\\ l v": ["task::Spawn", { "task_name": "Thinread: show here" }] } }
```

With another LaTeX extension, give texlab the forward search yourself. texlab
drops a lone `%`, so Thinread's placeholders are written `%%{...}`. On macOS,
write `/usr/local/bin/thinread` for `/usr/bin/thinread` and `zed` for `zeditor`:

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

## Ask AI about what you read

Thinread has no chat window. **Ask AI…** in the right-click menu (command
`ask_ai`) sends a question about what you are reading to an AI assistant, and
you read the answer and keep talking in the assistant's own window. It sends
one of these:

- the area you selected with `select_rect`, as a PNG image, with any text inside it;
- otherwise the text you selected;
- otherwise the text of the page you right-clicked. A scanned page with no text layer goes as an image.

It always adds the file's path and the page number. If a PDF has its LaTeX
source beside it under the same name (`paper.tex` for `paper.pdf`), it adds the
source's path. Otherwise, if the book has a text layer, it adds the path of a file with the whole book's text, so the
assistant can search beyond the page. Thinread writes that file to
`~/.cache/thinread/ask/` (`~/Library/Caches/thinread/ask/` on macOS) with the
first question about a book, and removes it after a week without use. Type the question at the
`Ask AI` prompt; Enter alone asks "Explain this." If your script opens a program
that asks for the question itself, turn the prompt off with
`ask_ai_question_box 0`. Each book has one chat, and
Ask AI keeps asking there. **Ask AI in a new chat…** (`ask_ai_new`) starts a
new chat for the book, and **Choose AI chat…** (`ai_chats`) lists the chats
Thinread has used and moves the book to the one you pick. The commands have no
default keys; bind them in `keys_user.config`, for example `ask_ai af`.

Thinread tells the assistant nothing beyond your question unless you write
instructions in `ai_instructions.md` (Settings → Configuration → AI
instructions). They are sent at the start of each chat, and again with a
chat's next question after you change them.

Thinread hands the question to the script `ask-ai` in its configuration
folder (`~/.config/thinread/ask-ai` on Linux, `~/Library/Application
Support/thinread/ask-ai` on macOS). Thinread does not install one: until you
put a script there, Ask AI only says that it is missing. If you don't use
Ask AI, remove its items from the right-click menu in `menu_user.config`.

To start from the template, [`examples/ask-ai`](../examples/ask-ai), download
it and make it executable. This replaces any `ask-ai` already there. On Linux:

```sh
curl -fL --create-dirs -o ~/.config/thinread/ask-ai https://raw.githubusercontent.com/Shallow-Seek/thinread/main/examples/ask-ai
chmod +x ~/.config/thinread/ask-ai
```

On macOS:

```sh
curl -fL --create-dirs -o ~/Library/Application\ Support/thinread/ask-ai https://raw.githubusercontent.com/Shallow-Seek/thinread/main/examples/ask-ai
chmod +x ~/Library/Application\ Support/thinread/ask-ai
```

The template sends the question to DeepSeek Harness running as `dsh web` with
the `dsh-acp-server` plugin, and the answer shows in its browser tab. It needs
Node.js 22.7 or newer. It reads the token from `~/.dsh/acp-token` or
`DSH_ACP_TOKEN`, and the address from `DSH_ACP_URL` (default
`http://127.0.0.1:3080`). Edit it as you like; its `promptText` function
writes the prompt. Thinread never changes the script, so download the template
again if you want a newer version of it.

DeepSeek Harness is the only assistant with a ready-made script. To send
questions elsewhere, make `ask-ai` a program of your own, in any language, that
handles `send REQUEST.json`, `list BOOK` and `pin BOOK ID`;
[ASK_AI_HELPERS.md](ASK_AI_HELPERS.md) describes the protocol.

## Interface

With several documents open, each tab appears as a coloured mark at the bottom
of the window's left edge: hover a mark to see its file's path, click it to
switch, and middle-click it to close the tab. `gt` and `gT` switch to the next and
previous tab, and `3gt` to the third, as in Vim; marks count from the top.
`gl` (`tab_overview`) lists the tabs by number and name, one per line, over the
page's bottom-left corner, and hides the list again; switching tabs hides it too.

The toolbar is hidden by default; the page number then stays in the
bottom-right corner. Run `toggle_toolbar` or turn on
**Settings → Appearance → Toolbar** to show it. Press `T` for the
table of contents: it opens at the chapter you are reading, and you can type to
filter it. Press `to` for page thumbnails: they open in a sidebar that floats
over the page, and the same keys close it (so does Escape after clicking the
sidebar). Drag the strip along its top to move it, and its right edge, bottom
edge or corner to resize it. A wide sidebar shows thumbnails in columns
(`thumbnail_width` sets their least width). The sidebar opens with the keys:
the arrows, Page Up, Page Down, Home and End choose a thumbnail, Enter opens it
and Escape closes it; a click on the page gives the keys back to the document. Its
scrollbar shows at its right edge when the pointer comes near or the list
scrolls: drag it, or press the track, to run through the pages.

Press `tt` (or use **Settings → Navigation → Outline bars**) to draw the table of
contents as thin bars down the left edge: long for chapters, short for
sections, with the one you are reading in the accent colour. Press it again to
hide them; Thinread remembers the choice. Point at a bar to see its title and
page at once. Click it to go there, and press `Backspace` to come back. A
thicker amber bar has sections under it: right-click it to show them without
leaving the page, and again to hide them.

## Keys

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
| `T` | Searchable table of contents |
| `tt` | Outline bars on / off |
| `to` | Page thumbnails in the sidebar |
| `/` or `Ctrl+f` | Search |
| `n` / `N` | Next / previous match |
| `b` / `B` | Add / list bookmarks |
| `h` / `H` | Add / list highlights |
| `p` / `gp` | Set portal endpoints / follow portal |
| `Backspace` | Previous location |
| `Ctrl+o` / `o` | File chooser / enter a path |
| `O` | Recent documents |
| `gt` / `gT` | Next / previous document tab (`3gt`: the third) |
| `gl` | List the tabs |
| `gq` / `Ctrl+w` | Close the current tab |
| `j` / `k` | Move down / up in context and page layout menus |
| `Ctrl+j` / `Ctrl+k` | Move down / up in filtered lists, search results, and command completions |
| `Ctrl+h` / `Ctrl+l` | Collapse / expand the selected table of contents branch |
| `:` / `Ctrl+p` | Command prompt / palette |
| `Ctrl+,` | Settings |
| `F7` / `F8` / `F11` | Visual scrolling / dark mode / fullscreen |
| `?` | Help |

Right-click a highlight and pick a colour to recolour all of it. To give part
of it another colour, select that part first.

To note a passage, select it, right-click and choose **Note on selection…**:
`Enter` saves the note and highlights the passage in the last colour used,
`Shift+Enter` starts a new line, `Esc` adds nothing. For a key, bind
`add_annot_to_highlight` in `keys_user.config`. To change a note, right-click
the highlight and choose **Edit highlight note**.
Rest the pointer on the highlight to read the note in a tooltip.
The highlight list (`H`) shows each note under its text; rest the pointer on
a row to read a long note in full. The filter searches notes too.

See [default keybindings](../assets/keys.config) and the
[command reference](COMMANDS.md) for more actions.

Launch Thinread without a file to restore the main window’s tabs and active
document. Launching with file arguments starts with those documents. Tabs
opened in separate windows are outside the saved tab session.

Restoring opens only the active tab at startup. Half a second later the other
tabs are opened one at a time, each with the page you last read drawn ahead;
a tab's search index is built when you first show it. The window opens at the
size it had last time, so a tiling compositor such as niri does not resize it
after the first frame.

## Configuration and library

Thinread uses the XDG directories on Linux and your Library folder on macOS:

| Contents | Linux | macOS |
| --- | --- | --- |
| Configuration | `~/.config/thinread/` | `~/Library/Application Support/thinread/` |
| Reading history and annotations | `~/.local/share/thinread/library.json` | `~/Library/Application Support/thinread/library.json` |
| Retained import originals | `~/.local/share/thinread/library.json.imports/` | `~/Library/Application Support/thinread/library.json.imports/` |
| Tab session | `~/.local/share/thinread/library.json.tabs.json` | `~/Library/Application Support/thinread/library.json.tabs.json` |
| Last window size | `~/.cache/thinread/viewport-v1.json` | `~/Library/Caches/thinread/viewport-v1.json` |
| Portable runtime | `~/.cache/thinread/runtime/` | Not used |
| Log | `~/.local/state/thinread/thinread.log` | `~/Library/Caches/thinread/thinread.log` |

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

On macOS, windows have no title bar and square corners. For the system title
bar with the close, minimize and zoom buttons, and rounded corners, put
`show_titlebar 1` in `prefs_user.config` and reopen Thinread.

The right-click menu lists the items in [menu.config](../assets/menu.config).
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

See [default preferences](../assets/prefs.config), and
[those only for macOS](../assets/prefs-macos.config), for supported names and values.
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
thinread paper.pdf --page 12 --words 120-240
thinread first.pdf second.pdf
thinread paper.pdf --execute-command 'search compiler'
thinread --inspect paper.pdf
thinread --config /path/to/settings --library /path/to/library.json paper.pdf
```

With `--page`, a document that is already open is shown at that page in its
tab. Without it, the document opens in a new tab.

`--words` also selects a passage on that page and scrolls to it: words 120 to
240, `120-13.15` to end on word 15 of page 13, or `L7-12` for lines 7 to 12. An
Ask AI script gets the numbers of the selected text and of the page's lines, so
that a chat can lead back to a passage.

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

## Log

Thinread, its language server and the forward searches your editor starts all
write to one log: `~/.local/state/thinread/thinread.log` on Linux,
`~/Library/Caches/thinread/thinread.log` on macOS. It records each SyncTeX
search with its result, live preview events, status bar messages, warnings and
crashes. Set `THINREAD_LOG=debug` for more detail, or `off` to write nothing.
Past 1 MiB the log is moved to `thinread.log.1` at the next start.

The log contains the paths of your files; check it before you post it.
