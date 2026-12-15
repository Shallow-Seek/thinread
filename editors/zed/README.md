# Thinread Live for Zed

This extension runs `thinread --lsp` beside texlab, so Zed can show a live
preview of a LaTeX document in Thinread while you type. Thinread must be
installed first (`thinread` on `PATH`, or `/usr/bin/thinread`).

## Install the ready-made extension

You don't need Rust. Copy the folder `prebuilt/thinread-live/` with its two
files into Zed's installed-extensions folder:

```text
<Zed data folder>/extensions/installed/thinread-live/
  extension.toml
  extension.wasm
```

Zed's data folder depends on how Zed was installed:

| Zed install | Zed data folder |
| --- | --- |
| Linux (package, tarball, script) | `$XDG_DATA_HOME/zed`, which is `~/.local/share/zed` when `XDG_DATA_HOME` is unset |
| Linux, Flatpak (`dev.zed.Zed`) | `~/.var/app/dev.zed.Zed/data/zed` |
| Started with `zed --user-data-dir <dir>` | `<dir>` |

If you're unsure, find the folder that already holds an `extensions/installed`
directory: every extension installed from Zed's Extensions page is in it.

From a checkout of this repository, on a usual Linux install:

```sh
mkdir -p ~/.local/share/zed/extensions/installed
cp -r editors/zed/prebuilt/thinread-live ~/.local/share/zed/extensions/installed/
```

Then restart Zed. "Thinread Live" appears in the Extensions page
(`zed: extensions`) and can be uninstalled from there.

## Use it

1. Open a `.tex` file. The Thinread Live server starts but compiles nothing.
2. Open code actions (`Ctrl+.`) and choose **Thinread: start live preview**.
   Thinread opens the document in a live tab and redraws it as you type.
3. **Thinread: show live preview** brings the tab back at the cursor if you
   closed it; **Thinread: stop live preview** turns it off and closes its tab. The preview is
   not remembered: start it again after you reopen Zed.

If nothing happens, `zed: open log` shows the server's errors.

## Build it yourself instead

With Rust and the `wasm32-wasip2` target (Arch: `rust-wasm`), run
`zed: install dev extension` in Zed and choose this `editors/zed` folder. Zed
builds it from source.

## Updating the ready-made files

After changing `src/` or `extension.toml`, run `./build-prebuilt.sh` and
commit `prebuilt/thinread-live/` with the change. It builds the wasm without
the build machine's paths in it and adds the `[lib]` section Zed needs to load
an extension that has no `Cargo.toml` beside it.
