; Vim mode: `f` is an environment or a displayed equation (vif, daf, ]m), `c` a
; section (vic, ]]), and `gc` a comment.

; \newenvironment has such fields too, but no command inside them.
(_
  begin: (_ command: _)
  .
  _* @function.inside
  .
  end: _) @function.around

(_ . "\\[" . _* @function.inside . "\\]" .) @function.around
(_ . "$$" . _* @function.inside . "$$" .) @function.around

((_
  command: _ @_command
  text: _
  .
  _* @class.inside) @class.around
  (#match? @_command "^\\\\(part|chapter|section|subsection|subsubsection|addpart|addchap|addsec)\\*?$"))

(line_comment)+ @comment.around
[
  (block_comment)
  (comment_environment)
] @comment.around
