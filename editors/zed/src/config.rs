//! texlab's settings: the user's own, passed on whole, with what they leave out
//! filled in for LuaLaTeX and Thinread.
use zed_extension_api::{
    self as zed,
    serde_json::{json, Map, Value},
};

/// What the machine and the project have.
#[derive(Default)]
pub struct Found {
    pub thinread: Option<String>,
    /// Zed's command, which opens `file:line:column`.
    pub zed: Option<String>,
    /// A script of the user's that inverse search runs in place of that command.
    pub select_word: Option<String>,
    /// The project's latexmkrc chooses the TeX engine.
    pub engine_chosen: bool,
}

impl Found {
    pub fn on(worktree: &zed::Worktree) -> Self {
        let home = worktree
            .shell_env()
            .into_iter()
            .find_map(|(name, value)| (name == "HOME").then_some(value));
        Self {
            thinread: worktree.which("thinread"),
            // Many Linux packages call it zeditor, since ZFS has a `zed` too.
            zed: ["zeditor", "zedit", "zed"]
                .into_iter()
                .find_map(|name| worktree.which(name)),
            select_word: home.and_then(|home| {
                worktree.which(&format!("{home}/.config/zed/thinread-select-word"))
            }),
            engine_chosen: ["latexmkrc", ".latexmkrc"].into_iter().any(|name| {
                worktree
                    .read_text_file(name)
                    .is_ok_and(|text| chooses_engine(&text))
            }),
        }
    }
}

/// Whether a latexmkrc sets `$pdf_mode`; -lualatex on the command line would
/// overrule it.
fn chooses_engine(latexmkrc: &str) -> bool {
    latexmkrc
        .lines()
        .any(|line| line.trim_start().starts_with("$pdf_mode"))
}

/// The answer to texlab's request for its settings.
pub fn texlab(user: Option<Value>, found: &Found) -> Value {
    let mut all = match user {
        Some(Value::Object(all)) => all,
        _ => Map::new(),
    };
    let mut texlab = take(&mut all, "texlab");

    let mut search = take(&mut texlab, "forwardSearch");
    if let (Some(thinread), false) = (&found.thinread, search.contains_key("executable")) {
        search.insert("executable".into(), json!(thinread));
        fill(&mut search, "args", json!(forward_search(found)));
    }

    let mut build = take(&mut texlab, "build");
    // Another program's arguments are the user's to give.
    if build
        .get("executable")
        .and_then(Value::as_str)
        .is_none_or(is_latexmk)
    {
        fill(&mut build, "executable", json!("latexmk"));
        fill(&mut build, "args", json!(latexmk(found)));
    }
    fill(&mut build, "onSave", json!(true));
    if search.contains_key("executable") {
        fill(&mut build, "forwardSearchAfter", json!(true));
    }

    // Zed's hover shows text, not texlab's pictures of symbols.
    let mut hover = take(&mut texlab, "hover");
    fill(&mut hover, "symbols", json!("glyph"));

    texlab.insert("build".into(), build.into());
    texlab.insert("hover".into(), hover.into());
    if !search.is_empty() {
        texlab.insert("forwardSearch".into(), search.into());
    }
    all.insert("texlab".into(), texlab.into());
    all.into()
}

fn take(from: &mut Map<String, Value>, key: &str) -> Map<String, Value> {
    match from.remove(key) {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

fn fill(map: &mut Map<String, Value>, key: &str, value: Value) {
    map.entry(key).or_insert(value);
}

fn is_latexmk(program: &str) -> bool {
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    name.strip_suffix(".exe").unwrap_or(name) == "latexmk"
}

fn latexmk(found: &Found) -> Vec<&'static str> {
    let engine = (!found.engine_chosen).then_some("-lualatex");
    engine
        .into_iter()
        .chain(["-interaction=nonstopmode", "-synctex=1", "%f"])
        .collect()
}

fn forward_search(found: &Found) -> Vec<String> {
    // texlab replaces %l, %c, %f and %p, and drops a lone %, so Thinread's own
    // %{...} is written %%{...}. Only a patched texlab (packaging/texlab) knows
    // %c, the column: from the others Thinread gets a `c` and uses the line.
    let inverse_search = match &found.select_word {
        Some(script) => format!("{script} %%{{file}} %%{{line}} %%{{column}}"),
        None => format!(
            "{} %%{{file}}:%%{{line}}:%%{{column}}",
            found.zed.as_deref().unwrap_or("zeditor")
        ),
    };
    vec![
        "--synctex-forward".into(),
        "%l:%c:%f".into(),
        "--inverse-search".into(),
        inverse_search,
        "%p".into(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found() -> Found {
        Found {
            thinread: Some("/usr/bin/thinread".into()),
            zed: Some("/usr/bin/zeditor".into()),
            ..Found::default()
        }
    }

    #[test]
    fn works_without_settings() {
        assert_eq!(
            texlab(None, &found()),
            json!({ "texlab": {
                "build": {
                    "executable": "latexmk",
                    "args": ["-lualatex", "-interaction=nonstopmode", "-synctex=1", "%f"],
                    "onSave": true,
                    "forwardSearchAfter": true,
                },
                "forwardSearch": {
                    "executable": "/usr/bin/thinread",
                    "args": [
                        "--synctex-forward", "%l:%c:%f", "--inverse-search",
                        "/usr/bin/zeditor %%{file}:%%{line}:%%{column}", "%p",
                    ],
                },
                "hover": { "symbols": "glyph" },
            } })
        );
    }

    #[test]
    fn keeps_every_setting_of_the_user() {
        let user = json!({
            "other": 1,
            "texlab": {
                "build": {
                    "args": ["-pdf", "%f"],
                    "onSave": false,
                    "auxDirectory": "out",
                    "useFileList": true,
                },
                "chktex": { "onEdit": true, "additionalArgs": ["-n1"] },
                "experimental": { "mathEnvironments": ["dmath"] },
                "hover": { "symbols": "image" },
                "someFutureSetting": [1, { "a": null }],
                "forwardSearch": { "executable": "zathura", "args": ["%p"] },
            },
        });
        let mut expected = user.clone();
        expected["texlab"]["build"]["executable"] = json!("latexmk");
        expected["texlab"]["build"]["forwardSearchAfter"] = json!(true);
        assert_eq!(texlab(Some(user), &found()), expected);
    }

    #[test]
    fn leaves_other_build_programs_alone() {
        let user = json!({ "texlab": { "build": { "executable": "tectonic" } } });
        let settings = texlab(Some(user), &found());
        assert_eq!(settings["texlab"]["build"].get("args"), None);

        let user = json!({ "texlab": { "build": { "executable": "/opt/bin/latexmk" } } });
        let settings = texlab(Some(user), &found());
        assert_eq!(settings["texlab"]["build"]["args"][0], "-lualatex");
    }

    #[test]
    fn needs_no_thinread() {
        let settings = texlab(None, &Found::default());
        assert_eq!(settings["texlab"].get("forwardSearch"), None);
        assert_eq!(settings["texlab"]["build"].get("forwardSearchAfter"), None);
        assert_eq!(settings["texlab"]["build"]["onSave"], true);
    }

    #[test]
    fn follows_the_projects_latexmkrc() {
        assert!(chooses_engine(
            "@default_files = ('a.tex');\n $pdf_mode = 1;"
        ));
        assert!(!chooses_engine("# $pdf_mode = 1;\n$out_dir = 'out';"));
        let found = Found {
            engine_chosen: true,
            ..found()
        };
        let settings = texlab(None, &found);
        assert_eq!(
            settings["texlab"]["build"]["args"],
            json!(["-interaction=nonstopmode", "-synctex=1", "%f"])
        );
    }

    #[test]
    fn runs_the_users_script_for_inverse_search() {
        let found = Found {
            select_word: Some("/home/me/.config/zed/thinread-select-word".into()),
            ..found()
        };
        assert_eq!(
            forward_search(&found)[3],
            "/home/me/.config/zed/thinread-select-word %%{file} %%{line} %%{column}"
        );
    }
}
