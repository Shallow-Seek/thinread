//! The errors of a live LaTeX layout, as LSP diagnostics on the editor's text.
//!
//! LuaLaTeX names the file and line of most errors. A run that ends early (a
//! `{` that is never closed, a missing package) names neither; its log then
//! says enough to find the place in the source.
use regex::Regex;
use rtex_core::session::{Diagnostic, parse_log};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::LazyLock,
};

/// The diagnostics of every file that has errors.
pub type Errors = BTreeMap<PathBuf, Vec<Value>>;

/// An error whose place may still have to be found.
struct Found {
    message: String,
    context: Option<String>,
    place: Place,
}

enum Place {
    /// A file as TeX names it, and a 1-based line.
    Line(String, usize),
    /// The start of an argument that never ends, as TeX prints it: `{` first, or
    /// the body of an environment that TeX reads whole, such as a slide.
    Argument(String),
    /// A word that names the culprit, such as a package.
    Word(String),
    LastLine,
    Unknown,
}

/// The errors in a layout's report, or `None` when `items` is not one. Reads
/// the log of a run that failed, so call it before the next run starts.
/// `logs` are the places a finished run may have left its log, and `text` gives
/// a source file's text as the editor has it.
pub fn collect(
    items: &[Diagnostic],
    logs: &[PathBuf],
    main: &Path,
    root: &Path,
    text: impl Fn(&Path) -> Option<String>,
    sources: &[PathBuf],
) -> Option<Errors> {
    // The engine kept ready for the next run reports under the same name.
    if items
        .iter()
        .any(|item| item.message.starts_with("standby engine:"))
    {
        return None;
    }
    let mut errors = Errors::new();
    let mut seen = HashSet::new();
    for item in items.iter().filter(|item| item.severity == "error") {
        let found = match failed_log(item) {
            Some(log) => failed_run(&log),
            None => vec![with_argument(located(item), logs)],
        };
        for found in found {
            let (file, line, column) = find(&found, main, root, &text, sources);
            let content = text(&file).unwrap_or_default();
            let (line, start, end) = underline(
                &content,
                line,
                column,
                found.context.as_deref(),
                found.message.starts_with("Undefined control sequence"),
            );
            let message = match &found.place {
                Place::Line(name, _) if file == main && source(name, main, root).is_none() => {
                    format!("{} (in {name})", found.message)
                }
                _ => found.message,
            };
            // Later errors about the same text only follow from the first.
            if seen.insert((file.clone(), line, start, end)) {
                errors.entry(file).or_default().push(json!({
                    "range": {"start": {"line": line, "character": start},
                              "end": {"line": line, "character": end}},
                    "severity": 1,
                    "source": "Thinread live",
                    "message": message,
                }));
            }
        }
    }
    Some(errors)
}

/// Whether `errors` holds nothing that `shown` lacks. Such a set only removes
/// errors or moves them, so it need not wait for a pause in typing.
pub fn only_fewer(errors: &Errors, shown: &Errors) -> bool {
    errors.iter().all(|(file, list)| {
        let count = |list: &[Value], message: &Value| {
            list.iter()
                .filter(|error| error["message"] == *message)
                .count()
        };
        let shown = shown.get(file).map(Vec::as_slice).unwrap_or_default();
        list.iter()
            .all(|error| count(list, &error["message"]) <= count(shown, &error["message"]))
    })
}

fn located(item: &Diagnostic) -> Found {
    let line = item.line.and_then(|line| usize::try_from(line).ok());
    Found {
        message: first_line(&item.message),
        context: item.context.clone(),
        place: match (&item.file, line) {
            (Some(file), Some(line)) => Place::Line(file.clone(), line),
            _ => Place::Unknown,
        },
    }
}

fn first_line(message: &str) -> String {
    message.lines().next().unwrap_or_default().trim().into()
}

/// The log of the run that `item` says wrote no layout.
fn failed_log(item: &Diagnostic) -> Option<PathBuf> {
    static OUTPUT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"produced no (.+)\.rtex\.json; lualatex exit").expect("valid pattern")
    });
    let output = OUTPUT.captures(&item.message)?;
    Some(PathBuf::from(format!("{}.log", &output[1])))
}

/// What went wrong in a run that ended early. TeX stops at its last error, and
/// follows it with messages that only say it stopped.
fn failed_run(log: &Path) -> Vec<Found> {
    let text = read_log(log);
    let mut found: Vec<Found> = parse_log(log)
        .iter()
        .filter(|item| item.severity == "error")
        .map(located)
        .filter(|found| {
            let message = found.message.as_str();
            !message.starts_with("Emergency stop") && !message.contains("Fatal error occurred")
        })
        .map(|found| unplaced(found, &text))
        .collect();
    if found.is_empty() && text.contains("no legal \\end found") {
        found.push(Found {
            message: "The document has no \\end{document}".into(),
            context: None,
            place: Place::LastLine,
        });
    }
    if found.is_empty() {
        found.push(Found {
            message: "LuaLaTeX could not build the document".into(),
            context: None,
            place: Place::Unknown,
        });
    }
    found
}

fn read_log(log: &Path) -> String {
    std::fs::read(log)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default()
}

/// The start of the argument that never ended, when `found` says there is one.
/// TeX gives such an error the line where it gave up, if any.
fn argument(found: &Found, log: &str) -> Option<String> {
    if !found.message.starts_with("File ended while scanning") {
        return None;
    }
    let (before, _) = log.split_once(&found.message)?;
    let (_, argument) = before.rsplit_once("Runaway argument?\n")?;
    argument.lines().next().map(Into::into)
}

fn never_closed(argument: String) -> Found {
    Found {
        message: "This { is never closed".into(),
        context: None,
        place: Place::Argument(argument),
    }
}

fn with_argument(found: Found, logs: &[PathBuf]) -> Found {
    if !found.message.starts_with("File ended while scanning") {
        return found;
    }
    logs.iter()
        .find_map(|log| argument(&found, &read_log(log)))
        .map_or(found, never_closed)
}

/// Gives an error without a line the clue its log has about the place.
fn unplaced(mut found: Found, log: &str) -> Found {
    static MISSING_FILE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"File [`']([^']+)' not found").expect("valid pattern"));
    if let Some(argument) = argument(&found, log) {
        return never_closed(argument);
    }
    if matches!(found.place, Place::Unknown)
        && let Some(name) = MISSING_FILE.captures(&found.message)
    {
        let stem = Path::new(&name[1])
            .file_stem()
            .and_then(|stem| stem.to_str());
        found.place = Place::Word(stem.unwrap_or(&name[1]).into());
    }
    found
}

/// The project's file that TeX calls `name`, unless it lies outside `root`.
fn source(name: &str, main: &Path, root: &Path) -> Option<PathBuf> {
    // The engine runs the preamble from a file of its own, line for line.
    if name.ends_with("rtex-preamble.tex") {
        return Some(main.to_path_buf());
    }
    let path = root.join(name.strip_prefix("./").unwrap_or(name));
    (path.starts_with(root) && path.is_file()).then_some(path)
}

/// The file, 0-based line and, if known, byte column of an error: the main
/// file's first line when nothing better is known.
fn find(
    found: &Found,
    main: &Path,
    root: &Path,
    text: &impl Fn(&Path) -> Option<String>,
    sources: &[PathBuf],
) -> (PathBuf, usize, Option<usize>) {
    let files = || std::iter::once(main).chain(sources.iter().map(PathBuf::as_path));
    let place = match &found.place {
        Place::Line(name, line) => {
            source(name, main, root).map(|file| (file, line.saturating_sub(1), None))
        }
        Place::Argument(argument) => files()
            .filter_map(|file| Some((argument_start(&text(file)?, argument)?, file)))
            .max_by_key(|((length, ..), _)| *length)
            .map(|((_, line, column), file)| (file.to_path_buf(), line, Some(column))),
        Place::Word(word) => files().find_map(|file| {
            let line = text(file)?
                .lines()
                .position(|line| line.split('%').next().unwrap_or_default().contains(word))?;
            Some((file.to_path_buf(), line, None))
        }),
        Place::LastLine => text(main).map(|text| {
            let last = text.lines().count().saturating_sub(1);
            (main.to_path_buf(), last, None)
        }),
        Place::Unknown => None,
    };
    place.unwrap_or_else(|| (main.to_path_buf(), 0, None))
}

/// The `{` that keeps `argument` from ending: how much of the argument matches,
/// the line and the byte column of the brace. TeX prints the argument with its
/// own spacing and with `\par` for empty lines, so compare without spaces and
/// only up to the first paragraph's end.
fn argument_start(text: &str, argument: &str) -> Option<(usize, usize, usize)> {
    const ENOUGH: usize = 40;
    let printed: Vec<char> = argument
        .split("\\par ")
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|character| !character.is_whitespace())
        .take(ENOUGH)
        .collect();
    // A comment or a macro may cut the match short: keep the longest.
    let matched = |index: usize| {
        text[index..]
            .chars()
            .filter(|character| !character.is_whitespace())
            .zip(&printed)
            .take_while(|(source, printed)| source == *printed)
            .count()
    };
    let (length, index) = text
        .match_indices(*printed.first()?)
        .map(|(index, _)| (matched(index), index))
        .max_by_key(|&(length, index)| (length, std::cmp::Reverse(index)))?;
    if length < printed.len().min(6) {
        return None;
    }
    let brace = if printed[0] == '{' {
        index
    } else {
        open_brace(text, index)?
    };
    let before = &text[..brace];
    let column = brace - before.rfind('\n').map_or(0, |newline| newline + 1);
    Some((length, before.matches('\n').count(), column))
}

/// The last `{` still open where the environment whose body starts at `body`
/// should end.
fn open_brace(text: &str, body: usize) -> Option<usize> {
    let name = text[..body].rsplit_once("\\begin{")?.1.split_once('}')?.0;
    let end = format!("\\end{{{name}}}");
    let length = text[body..].find(&end).unwrap_or(text.len() - body);
    let mut open = Vec::new();
    let (mut escaped, mut comment) = (false, false);
    for (index, character) in text[body..body + length].char_indices() {
        match character {
            '\n' => (escaped, comment) = (false, false),
            _ if comment => {}
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '%' => comment = true,
            '{' => open.push(body + index),
            '}' => {
                open.pop();
            }
            _ => {}
        }
    }
    open.pop()
}

/// The line of an undefined `command`, at `line` or above it: TeX reads some
/// environments, such as slides, whole and names the line of their end.
fn command_above(lines: &[&str], line: usize, command: &str) -> Option<usize> {
    const FAR: usize = 300;
    (line.saturating_sub(FAR)..=line).rev().find(|&line| {
        lines
            .get(line)
            .is_some_and(|line| command_in(line, command).is_some())
    })
}

fn command_in(line: &str, command: &str) -> Option<usize> {
    let word = command.ends_with(|last: char| last.is_ascii_alphabetic());
    line.match_indices(command)
        .map(|(start, _)| start)
        .find(|start| {
            let after = &line[start + command.len()..];
            !(word && after.starts_with(|next: char| next.is_ascii_alphabetic()))
        })
}

/// The line to mark and its columns in UTF-16 units: from `column` on when it is
/// known, the last thing TeX read when the error names it, otherwise the line's
/// text. TeX often notices an
/// error at the empty line after a paragraph: mark the text before it.
fn underline(
    text: &str,
    line: usize,
    column: Option<usize>,
    context: Option<&str>,
    undefined: bool,
) -> (usize, usize, usize) {
    static COMMAND: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\\(?:[A-Za-z@]+|.)$").expect("valid pattern"));
    static READ: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^l\.\d+ (.*)$").expect("valid pattern"));
    let lines: Vec<&str> = text.lines().collect();
    let line = line.min(lines.len().saturating_sub(1));
    let line = (0..=line)
        .rev()
        .find(|&line| lines.get(line).is_some_and(|line| !line.trim().is_empty()))
        .unwrap_or(line);
    let context = context.unwrap_or_default().trim_end();
    let read = READ.captures(context).and_then(|read| read.get(1));
    let command = COMMAND.find(context).map(|command| command.as_str());
    let line = command
        .filter(|_| undefined)
        .and_then(|command| command_above(&lines, line, command))
        .unwrap_or(line);
    let content = lines.get(line).copied().unwrap_or_default();
    let whole = || {
        let start = column.unwrap_or(content.len() - content.trim_start().len());
        (start, content.trim_end().len().max(start))
    };
    let (start, end) = match (read, command) {
        // `l.12 text up to the error`: it ends where the error is.
        (Some(read), _) if content.starts_with(read.as_str()) && !read.is_empty() => {
            let read = read.as_str();
            let start = match command {
                Some(command) => read.len() - command.len(),
                None => read
                    .char_indices()
                    .next_back()
                    .map_or(0, |(index, _)| index),
            };
            (start, read.len())
        }
        (_, Some(command)) => command_in(content, command)
            .map(|start| (start, start + command.len()))
            .unwrap_or_else(whole),
        _ => whole(),
    };
    let units = |end: usize| content[..end].encode_utf16().count();
    (line, units(start), units(end))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: &str = "\\documentclass{article}\n\
        \\usepackage{nopackage}\n\
        \\begin{document}\n\
        Some é \\fracc{1}{2} text.\n\
        \n\
        \\section{Results and\n  more \\textbf{x}\n\
        \n\
        End} here\n";

    fn item(file: Option<&str>, line: Option<i64>, message: &str, context: &str) -> Diagnostic {
        Diagnostic {
            severity: "error".into(),
            file: file.map(Into::into),
            line,
            message: message.into(),
            context: Some(context.into()),
        }
    }

    /// `MAIN` in a folder of its own, and the errors found for `items`, as
    /// (0-based line, start, end, message).
    fn errors(name: &str, items: &[Diagnostic]) -> Vec<(u64, u64, u64, String)> {
        let root = std::env::temp_dir().join(format!("thinread-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let main = root.join("main.tex");
        std::fs::write(&main, MAIN).unwrap();
        let text = |path: &Path| std::fs::read_to_string(path).ok();
        let errors = collect(items, &[], &main, &root, text, &[]).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(errors.keys().all(|file| *file == main));
        errors
            .into_values()
            .flatten()
            .map(|error| {
                let range = &error["range"];
                assert_eq!(range["start"]["line"], range["end"]["line"]);
                (
                    range["start"]["line"].as_u64().unwrap(),
                    range["start"]["character"].as_u64().unwrap(),
                    range["end"]["character"].as_u64().unwrap(),
                    error["message"].as_str().unwrap().into(),
                )
            })
            .collect()
    }

    /// The errors of a run that ended early with `log`.
    fn failed(name: &str, log: &str) -> Vec<(u64, u64, u64, String)> {
        let output =
            std::env::temp_dir().join(format!("thinread-{name}-log-{}", std::process::id()));
        std::fs::write(output.with_extension("log"), log).unwrap();
        let message = format!(
            "background pass: capture run produced no {}.rtex.json; lualatex exit Some(1)\n...",
            output.display()
        );
        let errors = errors(name, &[item(None, None, &message, "")]);
        std::fs::remove_file(output.with_extension("log")).unwrap();
        errors
    }

    #[test]
    fn marks_the_command_tex_read_last() {
        let message = "Undefined control sequence.";
        let expected = vec![(3, 7, 13, message.to_string())];
        let named = item(
            Some("./main.tex"),
            Some(4),
            message,
            "<recently read> \\fracc ",
        );
        assert_eq!(errors("named", &[named]), expected);
        let read = item(Some("./main.tex"), Some(4), message, "l.4 Some é \\fracc");
        assert_eq!(errors("read", &[read]), expected);
    }

    #[test]
    fn marks_the_text_before_an_empty_line() {
        let item = item(
            Some("main.tex"),
            Some(5),
            "Missing $ inserted.",
            "<inserted text> ",
        );
        assert_eq!(
            errors("empty", &[item]),
            [(3, 0, 25, "Missing $ inserted.".into())]
        );
    }

    #[test]
    fn keeps_errors_of_files_outside_the_project_on_the_main_file() {
        let item = item(Some("/tex/some.sty"), Some(40), "Bad.", "");
        assert_eq!(
            errors("outside", &[item]),
            [(0, 0, 23, "Bad. (in /tex/some.sty)".into())]
        );
    }

    #[test]
    fn finds_an_argument_that_never_ends() {
        let log = "Runaway argument?\n\
            {Results and more \\textbf {x} \\par End} here \n\
            ! File ended while scanning use of \\@xdblarg.\n\
            <inserted text> \n\
            ! Emergency stop.\n\
            !  ==> Fatal error occurred, no output PDF file produced!\n";
        assert_eq!(
            failed("argument", log),
            [(5, 8, 20, "This { is never closed".into())]
        );
    }

    #[test]
    fn finds_an_argument_that_ends_with_its_file() {
        let root = std::env::temp_dir().join(format!("thinread-chapter-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let (main, chapter) = (root.join("main.tex"), root.join("chapter.tex"));
        std::fs::write(&main, "\\input{chapter}\n").unwrap();
        std::fs::write(&chapter, "é \\emph{More of it.\n").unwrap();
        let log = root.join("pass.log");
        let message = "File ended while scanning use of \\emph .";
        std::fs::write(
            &log,
            format!("Runaway argument?\n{{More of it. \n./main.tex:1: {message}\n"),
        )
        .unwrap();
        let errors = collect(
            &[item(Some("./main.tex"), Some(1), message, "")],
            &[root.join("absent.log"), log],
            &main,
            &root,
            |path: &Path| std::fs::read_to_string(path).ok(),
            std::slice::from_ref(&chapter),
        );
        std::fs::remove_dir_all(&root).unwrap();
        let errors = errors.unwrap();
        assert_eq!(errors.keys().collect::<Vec<_>>(), [&chapter]);
        assert_eq!(errors[&chapter][0]["range"]["start"]["character"], 7);
    }

    #[test]
    fn finds_errors_that_tex_names_at_the_end_of_a_slide() {
        let slide =
            "\\begin{frame}\n\\frametitle{A}\nSome \\fracc % {\n\\{ \\emph{x\n\\end{frame}\n}";
        assert_eq!(
            underline(slide, 4, None, Some("x ->Some \\fracc "), true),
            (2, 5, 11)
        );
        let argument = "\\frametitle {A} Some \\fracc \\{ \\emph {x \\end {frame}";
        assert_eq!(
            argument_start(slide, argument).map(|(_, line, column)| (line, column)),
            Some((3, 8))
        );
    }

    #[test]
    fn keeps_the_first_error_about_the_same_text() {
        let missing = |message| item(Some("main.tex"), Some(4), message, "<inserted text> ");
        let errors = errors("same", &[missing("First."), missing("Second.")]);
        assert_eq!(errors, [(3, 0, 25, "First.".into())]);
    }

    #[test]
    fn finds_a_missing_package_and_a_missing_end() {
        let log = "! LaTeX Error: File `nopackage.sty' not found.\n\n! Emergency stop.\n";
        assert_eq!(
            failed("package", log),
            [(
                1,
                0,
                22,
                "LaTeX Error: File `nopackage.sty' not found.".into()
            )]
        );
        let log = "! Emergency stop.\n*** (job aborted, no legal \\end found)\n";
        assert_eq!(
            failed("end", log),
            [(8, 0, 9, "The document has no \\end{document}".into())]
        );
    }

    #[test]
    fn a_run_without_a_reason_marks_the_first_line() {
        assert_eq!(
            failed("reason", "nothing useful\n"),
            [(0, 0, 23, "LuaLaTeX could not build the document".into())]
        );
    }

    #[test]
    fn ignores_warnings_and_the_standby_engine() {
        let mut warning = item(None, None, "Reference `x' undefined", "");
        warning.severity = "warning".into();
        assert!(errors("warning", &[warning.clone()]).is_empty());
        warning.message = "standby engine: gone".into();
        assert!(
            collect(
                &[warning],
                &[],
                Path::new("/m"),
                Path::new("/"),
                |_| None,
                &[]
            )
            .is_none()
        );
    }

    #[test]
    fn tells_new_errors_from_fewer() {
        let set = |messages: &[&str]| {
            let list = messages.iter().map(|message| json!({"message": message}));
            Errors::from([(PathBuf::from("/m.tex"), list.collect())])
        };
        assert!(only_fewer(&Errors::new(), &set(&["a"])));
        assert!(only_fewer(&set(&["a"]), &set(&["b", "a"])));
        assert!(!only_fewer(&set(&["a", "a"]), &set(&["a"])));
        assert!(!only_fewer(&set(&["a"]), &Errors::new()));
    }
}
