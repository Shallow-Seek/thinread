# Thinread LaTeX for Zed

One extension for writing LaTeX in Zed with Thinread. It replaces the
LaTeX extension from Zed's Extensions page and the earlier "Thinread Live", and needs no LaTeX settings.

- **Colours, outline, indentation and bracket pairs** for LaTeX and BibTeX. The
  outline lists sections, theorems, figures and tables, Beamer slides, and the
  questions and parts of the `exam` class.
- **Save to build** with LuaLaTeX (`latexmk -lualatex`). Thinread then shows the
  place you are editing, and Ctrl+click there returns to Zed.
- **[texlab](https://github.com/latex-lsp/texlab)** for completion, references
  and errors: the one on your `PATH`, or else one the extension downloads.
- **Live preview** in Thinread as you type, once you start it.

## Install

You need Zed, Thinread, and TeX Live with `latexmk` and LuaLaTeX. You don't
need Rust. Close Zed and run:

```sh
curl -fsSL https://raw.githubusercontent.com/Shallow-Seek/thinread/main/editors/zed/install.sh | sh
```

Start Zed and open a `.tex` file. To update, run the same command again. To
remove it, uninstall "Thinread LaTeX" on the Extensions page (`zed: extensions`).

The script moves the extensions this one replaces to
`<Zed data folder>/replaced-extensions` and changes no settings. To undo it,
close Zed and move them back to `<Zed data folder>/extensions/installed`, in
place of `thinread-latex`. It knows the
data folder of Zed on Linux (also Flatpak) and macOS; for another, put
`ZED_DATA=<folder>` before `sh`. From a clone of this repository,
`editors/zed/install.sh` installs the clone's copy.

By hand: unpack [`prebuilt/thinread-latex.tar.gz`](prebuilt/thinread-latex.tar.gz)
into `<Zed data folder>/extensions/installed/` (`~/.local/share/zed` on Linux,
`~/Library/Application Support/Zed` on macOS), and remove the folders `latex`
and `thinread-live` there.

## Use

- **Save** builds the PDF and shows the place in Thinread.
- **Live preview**: open code actions (`Ctrl+.`) and choose **Thinread: start
  live preview**. **Thinread: show live preview** brings back its tab, and
  **Thinread: stop live preview** ends it. It isn't remembered: start it again
  after you reopen Zed.
- **Show the place without building**: run the task **Thinread: show here**
  (`task: spawn`). An extension can't add a shortcut; for VimTeX's `\lv` in vim
  mode, add this to `keymap.json`:

  ```json
  { "context": "Editor && vim_mode == normal && extension == tex",
    "bindings": { "\\ l v": ["task::Spawn", { "task_name": "Thinread: show here" }] } }
  ```

  If your own `tasks.json` has a task of that name, delete it: Zed would run both.

If nothing happens, `zed: open log` shows the servers' errors.

## Change the defaults

Everything under `lsp.texlab.settings.texlab` in Zed's `settings.json` goes to
texlab ([all its settings](https://github.com/latex-lsp/texlab/wiki/Configuration)),
and what you set wins over the extension's defaults. For example, to build with
pdfLaTeX, and only when asked:

```json
"lsp": { "texlab": { "settings": { "texlab": {
  "build": {
    "args": ["-pdf", "-interaction=nonstopmode", "-synctex=1", "%f"],
    "onSave": false
  }
} } } }
```

- A `latexmkrc` or `.latexmkrc` in the project's folder that sets `$pdf_mode`
  chooses the engine for that project.
- `"forwardSearchAfter": false` in `build` builds on save without showing the PDF.
- `lsp.texlab.binary.path` names another texlab. Stock texlab passes on only the
  line, so Thinread shows the line; with the patched one in
  [`packaging/texlab`](../../packaging/texlab) it finds the word.

## Develop

| File | What it is |
| --- | --- |
| `languages/` | Rules for colours, outline, indentation and so on, and the task |
| `src/` | Starts texlab and `thinread --lsp`; texlab's default settings |
| `grammars/` | The parsers, built by `parser/build.sh` |
| `parser/verb.patch` | Teaches the LaTeX parser `\verb` |
| `parser/table_lexer.py` | Makes the LaTeX parser quick to load |
| `colour-test/` | Checks the colours of sample files |
| `prebuilt/` | The archive that `install.sh` installs |

After any change, run `cargo test` here and in `colour-test/`, then `./build.sh`
(Rust with the `wasm32-wasip2` target; Arch: `rust-wasm`), and commit the archive
with the change. `UPDATE=1 cargo test` in `colour-test/` accepts new colours:
look at what `git diff` shows first. `./install.sh` then installs it.

### Loading time

Zed shows no colours until the parser and all `.scm` files are loaded. Zed
translates the parser to machine code at every start, and nearly all of that
went into one function, the lexer. `table_lexer.py` turns it into data, checked
against the original for every state and character. Measured in Zed 1.34.0, the
median of 7 launches with each extension (Intel i7-12700K, Linux, short file):

| | LaTeX 0.2.3 | Thinread LaTeX |
| --- | --- | --- |
| Parser ready, after Zed asks for it | 367 ms | 45 ms |
| Colours, after launch | 875 ms | 416 ms |

`zed: install dev extension` works too, but builds the parser without this and
without `\verb`. In
the `.scm` files, rules that name fields and use `_` for the nodes load fastest.

### Licences

GPL-3.0-or-later, like Thinread. The parsers are MIT, and the
highlight rules follow nvim-treesitter's (Apache-2.0):
[`licenses/README.md`](licenses/README.md).
