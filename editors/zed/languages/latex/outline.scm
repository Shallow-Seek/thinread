; The outline panel, the breadcrumbs and "go to symbol".
;
; These rules name fields but use `_` for most nodes: naming the nodes makes Zed
; take several times as long to load this file, which delays all colours.
;
; Zed follows at most 64 unfinished matches at a time, so a rule mustn't start at
; the document environment and wait for something inside: long files would lose
; entries.

; PARTS, CHAPTERS, SECTIONS

((_
  command: _ @context
  text: _ @name) @item
  (#match? @context "^\\\\(part|chapter|section|subsection|subsubsection|addpart|addchap|addsec)\\*?$"))

; THEOREMS AND THE LIKE

((_
  begin: (_
    name: (_
      text: _ @name)
    options: _ @name)
  .
  (label_definition
    name: (_
      text: _ @context))?) @item
  (#match? @name "^(\\[|(theorem|lemma|proposition|corollary|definition|conjecture|claim|remark|example|exercise|problem|question|assumption|hypothesis|axiom|notation|algorithm)\\*?$)"))

((_
  begin: (_
    name: (_
      text: _ @name)
    !options)
  .
  (label_definition
    name: (_
      text: _ @context))?) @item
  (#match? @name "^(theorem|lemma|proposition|corollary|definition|conjecture|claim|remark|example|exercise|problem|question|assumption|hypothesis|axiom|notation|algorithm)\\*?$"))

; FIGURES AND TABLES

((_
  begin: (_
    name: (_
      text: _ @context))
  (caption
    long: _ @name)) @item
  (#match? @context "^(sub|wrap|long|sideways)?(figure|table)\\*?$"))

; BEAMER SLIDES

((_
  begin: (_
    name: (_
      text: _ @context))
  .
  (curly_group) @name) @item
  (#eq? @context "frame"))

((_
  begin: (_
    name: (_
      text: _ @context))
  (generic_command
    command: _ @_command
    arg: _ @name)) @item
  (#eq? @context "frame")
  (#eq? @_command "\\frametitle"))

; EXAM QUESTIONS
; A question has no node of its own, so show the first few words after it, without
; its points: \question[5] Find ... The second rule is for a question that is the
; last thing in its text node, where those words come after that node.

((_
  command: _ @context) @item
  .
  ("[" . (_) . "]")?
  .
  "("?
  .
  [(word) (text) (inline_formula)] @name
  .
  [(word) (text) (inline_formula)]? @name
  .
  [(word) (text) (inline_formula)]? @name
  .
  [(word) (text) (inline_formula)]? @name
  .
  [(word) (text) (inline_formula)]? @name
  .
  [(word) (text) (inline_formula)]? @name
  (#eq? @context "\\question"))

((_
  (_
    command: _ @context) @item .)
  .
  ("[" . (_) . "]")?
  .
  "("?
  .
  [(word) (text) (inline_formula)] @name
  .
  [(word) (text) (inline_formula)]? @name
  .
  [(word) (text) (inline_formula)]? @name
  .
  [(word) (text) (inline_formula)]? @name
  .
  [(word) (text) (inline_formula)]? @name
  .
  [(word) (text) (inline_formula)]? @name
  (#eq? @context "\\question"))

((_
  command: _ @context
  arg: _ @name) @item
  (#eq? @context "\\titledquestion"))

; The parser takes the exam class's \part for a part of a book, but a book's
; always has its title in {...}. Points in [...] are an error to the parser,
; hence (ERROR).

((_
  !text
  command: _ @context
  .
  (ERROR)?
  .
  [(text) (inline_formula)] @name
  .
  [(text) (inline_formula)]? @name
  .
  [(text) (inline_formula)]? @name) @item
  (#eq? @context "\\part"))
