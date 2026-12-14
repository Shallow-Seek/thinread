# Instructions for future agents

Thinread is a fork of Omapdf (https://github.com/qwlp/omapdf). The user-facing
name, binary (`thinread`), Wayland app ID and desktop entry (`io.thinread`) and
data folders (`~/.config/thinread`, `~/.local/share/thinread`,
`~/.cache/thinread`) say Thinread. The Rust library is still named `omapdf`
(`omapdf::…`) so upstream changes merge cleanly; do not rename it. File-format
markers such as the `Omapdf…` annotation keys and the `omapdf` export key are
also kept so existing annotations and exports keep loading.

## Installed application

The user installs Thinread system-wide under `/usr/local`, not in `~/.local`:

```text
/usr/local/bin/thinread
/usr/local/share/applications/io.thinread.desktop
/usr/local/share/icons/hicolor/{scalable,512x512}/apps/io.thinread.{svg,png}
```

After changing application code, runtime assets, dependencies, or packaging:

1. Finish the implementation and run appropriate checks. Normally use:
   ```sh
   cargo fmt --all --check
   cargo clippy --locked --all-targets -- -D warnings
   cargo test --locked
   ```
   Run relevant Wayland smoke scripts in `scripts/` for interaction changes.
   Use isolated settings/library files and restore desktop focus and cursor.
   The desktop is niri, not Hyprland: the bundled smoke scripts call
   `hyprctl` and need adapting before they run here.

2. Build the release reader, then the portable executable, as the user:
   ```sh
   make portable
   ```
   The portable builder embeds the existing release binary, so it must run
   after the release build finishes.

3. Installing needs root: `sudo make install`. Agents cannot type the user's
   password; start the command in the user's terminal for them to
   authenticate, or ask them to run it. `make install` never compiles, so the
   build tree stays owned by the user. Never install `target/debug/thinread`
   or the unpackaged release binary.

4. Verify:
   ```sh
   cmp dist/thinread /usr/local/bin/thinread
   /usr/local/bin/thinread --version
   desktop-file-validate /usr/local/share/applications/io.thinread.desktop
   ```

5. Report the implementation, verification, and whether the installed copy was
   updated. If installation is blocked, say so explicitly.

Documentation-only changes do not require rebuilding or reinstalling unless
the user requests it. Do not kill or restart the user's running reader without
authorization; mention when reopening it is needed to use the new build.

## Desktop integration

The desktop entry's `Exec` and `TryExec` use the absolute, unquoted path
`/usr/local/bin/thinread`: this machine's `xdg-mime` skips quoted executable
names. `scripts/install.py` writes the path and refreshes the desktop database.

As of 2026-12-13 the default PDF handler is Zathura
(`org.pwmt.zathura.desktop`). Do not change MIME defaults or other
applications' associations unless the user asks.

## Portability

Use the Omarchy skill when changing desktop/system configuration. Back up
existing configuration before editing it. Do not modify `/usr/share/omarchy/`.

Keep PDF/EPUB/DjVu processing native through the bundled engines. Do not add
runtime requirements for Poppler commands, Calibre, or repository-local files.
The portable artifact has a static launcher and an embedded runtime; the host
still provides its Wayland compositor and GPU drivers. Preserve required
third-party license notices, including the credit to Omapdf, when changing the
package.
