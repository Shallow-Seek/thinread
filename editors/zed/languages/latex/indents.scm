; Lines \end up with its \begin. This needs a finished environment, so the
; patterns in config.toml handle the ones still being typed. Both leave out the
; document, whose contents aren't indented by convention, and environments that
; print their contents as they are, where added spaces would show.
; Naming fields but not nodes keeps this file quick to load.
((_
  begin: _ @start
  end: _ @end) @indent
  (#match? @start "^\\\\begin")
  (#not-match? @start "^\\\\begin\\s*\\{(doc|[vV]erb|lst|mint|filec)"))

(_
  .
  "\\["
  "\\]" @end) @indent
