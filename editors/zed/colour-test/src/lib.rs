//! Checks the colours that the extension gives to the files in samples/, with
//! the parsers it ships. samples/<file>.colours shows each coloured piece as
//! ‹colour:text›. After changing the rules on purpose, run
//!
//! ```sh
//! UPDATE=1 cargo test
//! ```
//!
//! and look at what `git diff` says has changed.
#![cfg(test)]

use std::{env, fs, path::Path};
use streaming_iterator::StreamingIterator;
use tree_sitter::{wasmtime::Engine, Language, Parser, Query, QueryCursor, WasmStore};

/// The colour names that Zed's own themes have (docs/src/extensions/languages.md).
const COLOURS: &[&str] = &[
    "attribute",
    "boolean",
    "comment",
    "constant",
    "embedded",
    "emphasis",
    "emphasis.strong",
    "function",
    "keyword",
    "label",
    "link_text",
    "link_uri",
    "number",
    "operator",
    "property",
    "punctuation.bracket",
    "punctuation.delimiter",
    "punctuation.list_marker",
    "string",
    "string.special",
    "text.literal",
    "title",
    "type",
    "variable",
    "variable.special",
];

fn parser(grammar: &str) -> (Parser, Language) {
    let wasm = fs::read(format!("../grammars/{grammar}.wasm")).unwrap();
    let mut store = WasmStore::new(&Engine::default()).unwrap();
    let language = store.load_language(grammar, &wasm).unwrap();
    let mut parser = Parser::new();
    parser.set_wasm_store(store).unwrap();
    parser.set_language(&language).unwrap();
    (parser, language)
}

/// The text with its colours, chosen as Zed does: of the rules that cover a
/// character, the one that starts last wins, then the later one in the file.
fn coloured(parser: &mut Parser, query: &Query, text: &str) -> String {
    let tree = parser.parse(text, None).unwrap();
    let mut colour_at = vec![""; text.len()];
    let mut cursor = QueryCursor::new();
    cursor.set_match_limit(64); // Zed's
    let mut captures = cursor.captures(query, tree.root_node(), text.as_bytes());
    while let Some((found, index)) = captures.next() {
        let capture = found.captures()[*index];
        let name = query.capture_names()[capture.index as usize];
        if !name.starts_with('_') {
            colour_at[capture.node.byte_range()].fill(name);
        }
    }

    let mut out = String::new();
    let mut start = 0;
    while start < text.len() {
        let colour = colour_at[start];
        let length = colour_at[start..]
            .iter()
            .take_while(|c| **c == colour)
            .count();
        let piece = &text[start..start + length];
        if colour.is_empty() || piece.trim().is_empty() {
            out += piece;
        } else {
            out += &format!("‹{colour}:{piece}›");
        }
        start += length;
    }
    out
}

fn check(grammar: &str, sample: &str) {
    let (mut parser, language) = parser(grammar);
    let rules = fs::read_to_string(format!("../languages/{grammar}/highlights.scm")).unwrap();
    let query = Query::new(&language, &rules).unwrap();
    for name in query.capture_names() {
        assert!(
            name.starts_with('_') || COLOURS.contains(name),
            "Zed has no colour {name}"
        );
    }

    let text = fs::read_to_string(format!("samples/{sample}")).unwrap();
    let now = coloured(&mut parser, &query, &text);
    let path = format!("samples/{sample}.colours");
    if env::var_os("UPDATE").is_some() {
        fs::write(&path, &now).unwrap();
    }
    let expected = fs::read_to_string(&path).unwrap();
    for (number, (now, expected)) in now.lines().zip(expected.lines()).enumerate() {
        assert_eq!(now, expected, "{sample}, line {}", number + 1);
    }
    assert_eq!(now, expected);
}

#[test]
fn latex_colours() {
    check("latex", "article.tex");
}

#[test]
fn exam_colours() {
    check("latex", "exam.tex");
}

#[test]
fn bibtex_colours() {
    check("bibtex", "books.bib");
}

/// One broken file and Zed shows no colours at all.
#[test]
fn every_rules_file_loads() {
    for grammar in ["latex", "bibtex"] {
        let (_parser, language) = parser(grammar);
        for file in fs::read_dir(Path::new("../languages").join(grammar)).unwrap() {
            let path = file.unwrap().path();
            if path.extension().is_some_and(|extension| extension == "scm") {
                let rules = fs::read_to_string(&path).unwrap();
                if let Err(error) = Query::new(&language, &rules) {
                    panic!("{}: {error}", path.display());
                }
            }
        }
    }
}
