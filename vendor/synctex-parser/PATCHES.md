# SyncTeX engine patch

Upstream: crates.io `synctex-parser` 0.1.3, package SHA-256
`4a1e18faaf36fc6a155389d46df9617be99362eb9563a1071ee3bcee39b0b5a3`.
The original MIT license is kept in `LICENSE`.

Forward search drops the word hint and highlights only the line when the
source file is newer than its `.synctex.gz`. Saving without changes makes it
newer while latexmk, seeing identical content, skips the build, so an editor
that syncs on save (texlab in Zed) never got word precision.

`ForwardSource::source_unchanged` lets the caller say that the saved source
still matches what was compiled; the newer-source check is then skipped. Thinread
sets it when latexmk's `.fdb_latexmk` records the source file's current MD5.
The change is in `src/lib.rs`.

`ForwardWord::at` is public: Thinread's live LaTeX preview has no SyncTeX
file and uses it to pick the word under the editor's cursor from its own
source map.

The selector passed to `resolve_forward_with_selector` is called even when
the cursor's line has no prose word (`Option<&ForwardWord>`), so Thinread can
choose among SyncTeX's boxes (the rows of an `align`) by matching a formula.

`formula_glyphs` and `in_formula` (`src/math.rs`) serve glyph-precise forward
search into formulas: the formula under the cursor is turned into the glyphs
it prints, each tied to its source bytes (the atoms inverse search matches),
aligned with the PDF characters near the SyncTeX box, and the glyphs printed
by the cursor's token (`2050`, `\sqrt`, `^{14}`) are returned with a score of
how well the formula still matches the PDF. TeX's cmex big operators, which
PDF text shows as U+FFFD or as the letter at their code, match `∫`, `∑` and
the like.

`formula_source` runs the same alignment the other way, for inverse search:
the formulas near SyncTeX's line are lined up with the characters around a
click, and the token printing the clicked glyph is returned. Both directions
score glyphs with `glyph_score`: U+FFFD, which PDF text gives for cmex glyphs
without Unicode names (big operators, tall radicals, big delimiters), is a
weak wildcard for any glyph but a letter or digit, and a glyph TeX wrote out
of source order (a superscript before its subscript) is recovered nearby.
