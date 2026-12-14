//! Registers `thinread --lsp` as a second LaTeX language server, beside the
//! LaTeX extension's texlab. It only listens to buffer changes and offers the
//! "Thinread: start/stop live preview" code actions.
use zed_extension_api as zed;

struct ThinreadLive;

impl zed::Extension for ThinreadLive {
    fn new() -> Self {
        ThinreadLive
    }

    fn language_server_command(
        &mut self,
        _language_server_id: &zed::LanguageServerId,
        worktree: &zed::Worktree,
    ) -> zed::Result<zed::Command> {
        let command = worktree
            .which("thinread")
            .unwrap_or_else(|| "/usr/bin/thinread".into());
        Ok(zed::Command {
            command,
            args: vec!["--lsp".into()],
            env: worktree.shell_env(),
        })
    }
}

zed::register_extension!(ThinreadLive);
