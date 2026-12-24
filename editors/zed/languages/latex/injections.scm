; Code in another language, coloured as that language.

((minted_environment
  begin: (_ language: (_ text: _ @injection.language))
  code: _ @injection.content))

((luacode_environment code: _ @injection.content)
  (#set! injection.language "lua"))

((pycode_environment code: _ @injection.content)
  (#set! injection.language "python"))

((sagesilent_environment code: _ @injection.content)
  (#set! injection.language "python"))

((sageblock_environment code: _ @injection.content)
  (#set! injection.language "python"))

((asy_environment code: _ @injection.content)
  (#set! injection.language "c++"))

((asydef_environment code: _ @injection.content)
  (#set! injection.language "c++"))
