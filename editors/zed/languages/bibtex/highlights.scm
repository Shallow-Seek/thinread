; Colours for BibTeX.
; After nvim-treesitter's BibTeX highlights (Apache-2.0, see licenses/), which
; credit https://github.com/latex-lsp/tree-sitter-bibtex; with Zed's colour names.

[
  (string_type)
  (preamble_type)
  (entry_type)
] @keyword

[
  (key_brace)
  (key_paren)
] @constant

(field name: (identifier) @property)
(string name: (identifier) @constant)
(token (identifier) @variable)

[
  (brace_word)
  (quote_word)
] @string

(number) @number
(command) @function

((field
  name: (identifier) @_name
  value: (value (token (brace_word) @link_uri)))
  (#any-of? @_name "url" "doi" "URL" "DOI"))

[
  "="
  "#"
] @operator

"," @punctuation.delimiter

[
  "{"
  "}"
  "("
  ")"
] @punctuation.bracket

[
  (junk)
  (comment)
] @comment
