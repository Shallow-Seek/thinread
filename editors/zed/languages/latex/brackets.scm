; Pairs that Zed marks at the cursor, and that % jumps between in vim mode.

(_ . "{" @open "}" @close .)
(_ . "[" @open "]" @close .)

((_ . "$" @open "$" @close .) (#set! rainbow.exclude))
((_ . "$$" @open "$$" @close .) (#set! rainbow.exclude))
((_ . "\\(" @open "\\)" @close .) (#set! rainbow.exclude))
((_ . "\\[" @open "\\]" @close .) (#set! rainbow.exclude))

(_
  left_delimiter: _ @open
  right_delimiter: _ @close)

; \newenvironment has such fields too, but no command inside them.
((_
  begin: (_ command: _) @open
  end: _ @close)
  (#set! rainbow.exclude))
