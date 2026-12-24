# Licences

Thinread LaTeX is part of [Thinread](https://github.com/Shallow-Seek/thinread),
GPL-3.0-or-later (`LICENSE`). It includes:

| What | Where it's from | Licence |
| --- | --- | --- |
| `grammars/latex.wasm` | [tree-sitter-latex](https://github.com/497e0bdf29873/tree-sitter-latex) at 858af2c, © 2021 Patrick Förster. Changed: it knows `\verb` (`parser/verb.patch`), and its lexer is a table (`parser/table_lexer.py`) | MIT, `tree-sitter-latex-MIT.txt` |
| `grammars/bibtex.wasm` | [tree-sitter-bibtex](https://github.com/latex-lsp/tree-sitter-bibtex) at ccfd77d, © 2020 Patrick Förster | MIT, `tree-sitter-bibtex-MIT.txt` |
| `languages/*/highlights.scm` and `languages/latex/injections.scm` | Which constructs they tell apart follows [nvim-treesitter](https://github.com/nvim-treesitter/nvim-treesitter)'s LaTeX and BibTeX queries. Changed: rewritten for Zed's colour names and for speed | Apache-2.0, `Apache-2.0.txt` |
| Parts of `extension.wasm` | [zed_extension_api](https://crates.io/crates/zed_extension_api), © 2022–2025 Zed Industries, Inc., Apache-2.0; and the Rust standard library, serde and wit-bindgen, MIT or Apache-2.0 | `Apache-2.0.txt` |

texlab, which the extension may download, is a separate program (GPL-3.0).
