//! LaTeX in Zed with Thinread: starts texlab, set up to build with LuaLaTeX on
//! save and to show the place in Thinread, and `thinread --lsp`, which offers
//! the live preview.
use zed_extension_api::{self as zed, serde_json::Value, settings::LspSettings};

mod config;
mod texlab;

const THINREAD: &str = "thinread-live";

#[derive(Default)]
struct ThinreadLatex {
    /// The texlab downloaded or found in this session.
    downloaded_texlab: Option<String>,
}

impl zed::Extension for ThinreadLatex {
    fn new() -> Self {
        Self::default()
    }

    // Zed doesn't call this for a server whose `binary.path` is in the settings,
    // so nothing the other functions need may be prepared here.
    fn language_server_command(
        &mut self,
        server: &zed::LanguageServerId,
        worktree: &zed::Worktree,
    ) -> zed::Result<zed::Command> {
        if server.as_ref() == THINREAD {
            return Ok(zed::Command {
                command: worktree
                    .which("thinread")
                    .unwrap_or_else(|| "/usr/bin/thinread".into()),
                args: vec!["--lsp".into()],
                env: worktree.shell_env(),
            });
        }
        texlab::command(server, worktree, &mut self.downloaded_texlab)
    }

    fn language_server_initialization_options(
        &mut self,
        server: &zed::LanguageServerId,
        worktree: &zed::Worktree,
    ) -> zed::Result<Option<Value>> {
        Ok(LspSettings::for_worktree(server.as_ref(), worktree)?.initialization_options)
    }

    fn language_server_workspace_configuration(
        &mut self,
        server: &zed::LanguageServerId,
        worktree: &zed::Worktree,
    ) -> zed::Result<Option<Value>> {
        // What follows is for texlab; Thinread's server has no settings.
        if server.as_ref() == THINREAD {
            return Ok(None);
        }
        let user = LspSettings::for_worktree(server.as_ref(), worktree)?.settings;
        Ok(Some(config::texlab(user, &config::Found::on(worktree))))
    }
}

zed::register_extension!(ThinreadLatex);
