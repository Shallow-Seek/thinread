//! Finds texlab: the one in the settings, then the one on PATH, else downloads it.
use std::fs;
use zed_extension_api::{
    self as zed, settings::LspSettings, Architecture, DownloadedFileType, GithubReleaseOptions,
    LanguageServerInstallationStatus as Status, Os, Result,
};

/// Downloads go to folders named with this and the version.
const FOLDER: &str = "texlab-";

pub fn command(
    server: &zed::LanguageServerId,
    worktree: &zed::Worktree,
    downloaded: &mut Option<String>,
) -> Result<zed::Command> {
    let settings = LspSettings::for_worktree(server.as_ref(), worktree)
        .ok()
        .and_then(|settings| settings.binary);
    let (path, args, extra_env) = match settings {
        Some(binary) => (binary.path, binary.arguments, binary.env),
        None => (None, None, None),
    };
    let command = match path.or_else(|| worktree.which("texlab")) {
        Some(path) => path,
        None => match downloaded {
            Some(path) if is_file(path) => path.clone(),
            _ => downloaded.insert(newest(server)?).clone(),
        },
    };
    let mut env = worktree.shell_env();
    env.extend(extra_env.into_iter().flatten());
    Ok(zed::Command {
        command,
        args: args.unwrap_or_default(),
        env,
    })
}

/// The newest release, or the last one downloaded when GitHub can't be reached.
fn newest(server: &zed::LanguageServerId) -> Result<String> {
    zed::set_language_server_installation_status(server, &Status::CheckingForUpdate);
    let (os, arch) = zed::current_platform();
    let path = download(server, os, arch).or_else(|error| previous(os).ok_or(error));
    let status = match &path {
        Ok(_) => Status::None,
        Err(error) => Status::Failed(error.clone()),
    };
    zed::set_language_server_installation_status(server, &status);
    path
}

fn download(server: &zed::LanguageServerId, os: Os, arch: Architecture) -> Result<String> {
    let asset_name = asset_name(os, arch).ok_or("texlab has no release for this computer")?;
    let release = zed::latest_github_release(
        "latex-lsp/texlab",
        GithubReleaseOptions {
            require_assets: true,
            pre_release: false,
        },
    )?;
    let folder = format!("{FOLDER}{}", release.version);
    let path = format!("{folder}/{}", program(os));
    if is_file(&path) {
        return Ok(path);
    }
    let asset = release
        .assets
        .iter()
        .find(|asset| asset.name == asset_name)
        .ok_or_else(|| format!("texlab {} has no {asset_name}", release.version))?;
    zed::set_language_server_installation_status(server, &Status::Downloading);
    let kind = match os {
        Os::Windows => DownloadedFileType::Zip,
        Os::Mac | Os::Linux => DownloadedFileType::GzipTar,
    };
    zed::download_file(&asset.download_url, &folder, kind)?;
    zed::make_file_executable(&path)?;
    for old in folders().filter(|old| *old != folder) {
        fs::remove_dir_all(old).ok();
    }
    Ok(path)
}

fn previous(os: Os) -> Option<String> {
    folders()
        .map(|folder| format!("{folder}/{}", program(os)))
        .find(|path| is_file(path))
}

/// The extension runs in a folder of its own, where Zed also downloads to.
fn folders() -> impl Iterator<Item = String> {
    fs::read_dir(".")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.starts_with(FOLDER))
}

fn is_file(path: &str) -> bool {
    fs::metadata(path).is_ok_and(|file| file.is_file())
}

fn program(os: Os) -> &'static str {
    match os {
        Os::Windows => "texlab.exe",
        Os::Mac | Os::Linux => "texlab",
    }
}

fn asset_name(os: Os, arch: Architecture) -> Option<&'static str> {
    Some(match (os, arch) {
        (Os::Linux, Architecture::X8664) => "texlab-x86_64-linux.tar.gz",
        (Os::Linux, Architecture::Aarch64) => "texlab-aarch64-linux.tar.gz",
        (Os::Mac, Architecture::X8664) => "texlab-x86_64-macos.tar.gz",
        (Os::Mac, Architecture::Aarch64) => "texlab-aarch64-macos.tar.gz",
        (Os::Windows, Architecture::X8664) => "texlab-x86_64-windows.zip",
        (Os::Windows, Architecture::Aarch64) => "texlab-aarch64-windows.zip",
        (Os::Windows, Architecture::X86) => "texlab-i686-windows.zip",
        (Os::Linux | Os::Mac, Architecture::X86) => return None,
    })
}
