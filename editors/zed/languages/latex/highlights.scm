; Colours for LaTeX.
;
; Which constructs are told apart follows nvim-treesitter's LaTeX highlights
; (https://github.com/nvim-treesitter/nvim-treesitter, Apache-2.0, see
; licenses/); the rules are rewritten for Zed's colour names and for speed.
;
; Zed shows no colours until every .scm file is loaded. A rule that names both a
; node and its children can take tree-sitter several milliseconds to load, one
; that names only the field (`text:`, `command:`) and uses `_` for the nodes
; takes almost none, so that's the form used wherever it matches the same.
;
; Where two rules colour the same text, the one whose text starts later wins; if
; both start at the same place, the later rule. So rules for a whole {...} group
; stand before the ones for brackets.

; COMMANDS

(command_name) @function

(_ command: _ @function)

"\\item" @punctuation.list_marker
"\\item*" @punctuation.list_marker

; Loading files, headings, and environments
[
  "\\documentclass"
  "\\usepackage" "\\RequirePackage"
  "\\include" "\\subfileinclude" "\\input" "\\subfile"
  "\\import" "\\subimport" "\\inputfrom" "\\subimportfrom" "\\includefrom" "\\subincludefrom"
  "\\verbatiminput" "\\VerbatimInput"
  "\\bibliography" "\\bibliographystyle" "\\addbibresource"
  "\\includegraphics" "\\includesvg" "\\includeinkscape"
  "\\usetikzlibrary" "\\usepgflibrary"
  "\\title" "\\author"
  "\\part" "\\part*" "\\addpart" "\\addpart*"
  "\\chapter" "\\chapter*" "\\addchap" "\\addchap*"
  "\\section" "\\section*" "\\addsec" "\\addsec*"
  "\\subsection" "\\subsection*"
  "\\subsubsection" "\\subsubsection*"
  "\\paragraph" "\\paragraph*"
  "\\subparagraph" "\\subparagraph*"
  "\\begin" "\\end"
] @keyword

((command_name) @keyword
  (#match? @keyword "^\\\\(if[a-zA-Z@]*|else|fi)$"))

; ENVIRONMENT NAMES

(begin name: (_ text: _ @type))
(end name: (_ text: _ @type))

; TITLES

; Every heading; \textcolor{red}{...} has such a field as well.
((_ command: _ @_command text: (curly_group) @title)
  (#not-match? @_command "color"))
(_ toc: _ @title)
(title_declaration options: _ @title)
(author_declaration authors: (_ (author) @title))
(theorem_definition title: _ @title)

((_ command: _ @_command . arg: _ @title)
  (#any-of? @_command "\\frametitle" "\\framesubtitle" "\\titledquestion"))

((_
  begin: (_ name: (_ text: _ @_name))
  .
  (curly_group) @title)
  (#eq? @_name "frame"))

; EMPHASIS

((_ command: _ @_command . arg: _ @emphasis)
  (#any-of? @_command "\\emph" "\\textit" "\\textsl" "\\mathit"))

((_ command: _ @_command . arg: _ @emphasis.strong)
  (#any-of? @_command "\\textbf" "\\mathbf" "\\boldsymbol" "\\bm" "\\alert"))

; NOTES TO ONESELF

(todo options: _ @comment)
(todo arg: _ @comment)

; EXAM QUESTIONS
; The exam class numbers its questions with these commands. \part is one of them
; too, but the parser takes it for a part of a book, which always has its title
; in {...}.

((command_name) @punctuation.list_marker
  (#any-of? @punctuation.list_marker
    "\\question" "\\titledquestion" "\\subpart" "\\subsubpart"))

((_ !text command: _ @punctuation.list_marker)
  (#eq? @punctuation.list_marker "\\part"))

; NAMES, KEYS AND PATHS

(label_definition name: (_ text: _ @constant))
(label_reference names: (_ text: _ @constant))
(label_reference_range from: (_ text: _ @constant))
(label_reference_range to: (_ text: _ @constant))
(label_number name: (_ text: _ @constant))
(citation keys: (_ text: _ @constant))
(environment_definition name: (_ text: _ @constant))
(theorem_definition name: (_ text: _ @constant))
(theorem_definition counter: (_ text: _ @constant))
(glossary_entry_definition name: (_ text: _ @constant))
(glossary_entry_reference name: (_ text: _ @constant))
(acronym_definition name: (_ text: _ @constant))
(acronym_reference name: (_ text: _ @constant))
(color_definition name: (_ text: _ @constant))
(color_reference name: (_ text: _ @constant))

(path) @string.special
(class_include path: (_ path: _ @string))
(package_include paths: (_ path: _ @string))
(tikz_library_import paths: (_ path: _ @string))
(bibstyle_include path: (_ path: _ @string))
(glob_pattern) @string.special
(uri) @link_uri

(key_value_pair key: _ @variable)
(placeholder) @variable.special
(argc) @attribute

; MATH

[
  (inline_formula)
  (displayed_equation)
] @number

(math_environment (_) @number)
(math_environment begin: _ @embedded)
(math_environment end: _ @embedded)

(text_mode content: _ @embedded)

; PUNCTUATION

[
  (operator)
  "="
  "_"
  "^"
] @operator

(delimiter) @punctuation.delimiter

[
  "{"
  "}"
  "["
  "]"
] @punctuation.bracket

(_ left_command: _ @punctuation.bracket)
(_ left_delimiter: _ @punctuation.bracket)
(_ right_command: _ @punctuation.bracket)
(_ right_delimiter: _ @punctuation.bracket)

; A name is one piece, also with - or _ in it: \label{sec:my-long_name}
(label_definition name: (_ text: (_ [(operator) @constant (subscript "_" @constant)])))
(label_reference names: (_ text: (_ [(operator) @constant (subscript "_" @constant)])))
(label_reference_range from: (_ text: (_ [(operator) @constant (subscript "_" @constant)])))
(label_reference_range to: (_ text: (_ [(operator) @constant (subscript "_" @constant)])))
(citation keys: (_ text: (_ [(operator) @constant (subscript "_" @constant)])))

; TEXT TAKEN AS IT IS
; \verb|...| is source_code too: parser/verb.patch adds it to the parser.

(verbatim_environment verbatim: _ @text.literal)
(source_code) @text.literal

; COMMENTS

[
  (line_comment)
  (block_comment)
] @comment

(comment_environment comment: _ @comment)

; % !TeX root = ..., % !TeX program = ...
((line_comment) @attribute
  (#match? @attribute "^%\\s*![Tt][Ee][Xx]\\s"))
