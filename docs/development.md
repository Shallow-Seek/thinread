# Building and developing Thinread

Thinread is Rust: GPUI draws the window and MuPDF renders the pages. Most of
the reader comes from [Omapdf](https://github.com/qwlp/omapdf), whose source
layout it keeps. Both builds need the realtime-tex submodule: clone with
`--recurse-submodules`, or run `git submodule update --init` in an existing
checkout.

- [Build and run on Linux](#build-and-run)
- [Build on macOS](#build-on-macos)

## Build and run

You need a Rust toolchain, a C/C++ build toolchain for the bundled native dependencies,
`pkg-config`, and the development libraries needed by GPUI’s Linux Wayland and X11 backends.
The build targets Linux x86-64 and ARM64. Portable packages are built natively
on each architecture.

```sh
cargo build --release --locked
./target/release/thinread paper.pdf
```

Build the portable executable after building the release reader:

```sh
python3 scripts/build_portable.py
./dist/thinread paper.pdf
```

Or use `make portable` to run both steps. Portable packaging uses `ldd` and
`readelf` to collect the local user-space runtime. On first launch, the executable
extracts a private, versioned runtime under `$XDG_CACHE_HOME/thinread/runtime`.
The host supplies glibc and its ELF loader, the GCC runtime, Wayland libraries,
the Vulkan loader, a Wayland compositor or X11 server, GPU drivers and desktop portals. The portable runtime deliberately
excludes glibc (including libm), GCC, Wayland, core X11/XCB and Vulkan loader libraries so
current Mesa/Intel/AMD Vulkan drivers use the same system ABI as other applications. A glibc-based
Linux distribution at least as new as the build baseline (Ubuntu 22.04 / glibc 2.35 for
release downloads) is required; musl-only distributions are unsupported.

Only the AppImage bundles the optional CPU renderer. Its Vulkan libraries are isolated under
`software-vulkan/` and enter the library path only after restarting in CPU mode.
It still uses host glibc and GCC libraries; hardware drivers and the compositor
remain supplied by the host.

Build the separate AppImage payload (requires Mesa Lavapipe 25 or newer on the build host):

```sh
python3 scripts/build_portable.py --with-software-renderer
python3 scripts/build_appimage.py --appimagetool /path/to/appimagetool
```

This creates `dist/thinread-appimage` for packaging and keeps `dist/thinread` lean.

Check portable library resolution with `python3 scripts/portable_runtime_smoke.py`.
Release CI builds inside Ubuntu 22.04 containers on both architectures and uses
`--max-glibc 2.35` to check every embedded ELF file, including bundled libraries.
Add `--gpu` to also exercise Vulkan instance creation and host ICD/layer loading
under the reader's exact library search path (requires a C compiler). A real window smoke test additionally exercises GPUI shader pipelines:
`python3 scripts/wayland_smoke.py --binary ./dist/thinread examples/reading-lab.pdf`.
A shader compilation failure can have a separate cause from ICD loading; capture
`VK_LOADER_DEBUG=all RUST_LOG=info RUST_BACKTRACE=full ./dist/thinread paper.pdf`
when reporting one, together with `vulkaninfo --summary` and the driver version.

To install the portable build, launcher entry and icon, see [Quick start](../README.md#quick-start).

On Wayland, pinch with two fingers on a touchpad to zoom beneath the cursor, or
on a touchscreen to zoom around the midpoint of your fingers.

## Build on macOS

You need a Mac with Apple Silicon, a Rust toolchain and Xcode. GPUI compiles its
shaders with Xcode's Metal compiler; if the build can't find `metal`, recent
versions of Xcode install it with `xcodebuild -downloadComponent MetalToolchain`.

```sh
packaging/macos/build-app.sh
```

This writes `dist/Thinread.app`, signed only for local use. Add `--debug` for a
quicker, unoptimized build. To install it, quit Thinread, drag the app into
Applications in place of the old one, and
[add the `thinread` command](../README.md#macos) if you haven't yet. macOS may
ask again for access to folders such as Desktop after each rebuild.

## Continuous integration

[GitHub Actions](https://github.com/Shallow-Seek/thinread/actions/workflows/build.yml) runs
formatting, Clippy, native tests, release builds and portable CLI checks on Linux
x86-64 and ARM64. Every successful build uploads portable executables, AppImages and checksums as
workflow artifacts. Version tags publish both architectures to GitHub Releases;
tags containing a suffix such as `-alpha` produce prereleases.

CI also opens the portable and AppImage under Xvfb with IPv4/IPv6 sockets denied,
and verifies that a visible X11 window survives startup. Desktop interaction smoke
tests run separately on a real Wayland/Hyprland session.

## Development

Run `cargo test --locked` for display-independent regression tests. Tab
sessions use temporary files and keyboard tests feed synthetic keystrokes into
the reader’s shortcut handling. To run just these tests, use
`cargo test --locked --bin thinread`. The Wayland smoke scripts cover compositor
behavior and pointer interactions that require a real window.

```sh
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

Wayland smoke scripts in `scripts/` exercise real interactions using isolated
settings and libraries. They require Hyprland; screenshot/input checks also use
local desktop tools. For example:

```sh
python3 scripts/memory_smoke.py --binary target/release/thinread
python3 scripts/settings_smoke.py paper.pdf --binary target/release/thinread
python3 scripts/reload_smoke.py --binary dist/thinread --no-tools
```

The memory check visits 121 pages and samples resident memory. It also reports
GPU memory when `nvidia-smi` provides per-process accounting.

Command descriptions live in `assets/command_docs.json`. Run
`python3 scripts/command_inventory.py` after changing the dispatcher or descriptions.
See [implementation notes](PORTING.md), [validation](VALIDATION.md) and
[the roadmap](ROADMAP.md).

## Example documents

The documents in [examples/](../examples/) contain original text and generated
geometric graphics, dedicated to the public domain under **CC0-1.0**. No commercial
books or downloaded publications are bundled. They cover PDF reading, nested
contents, image-only pages and a 1,220-page indexing workload.

Regenerate them with `python3 scripts/generate_examples.py`. See the
[fixture dedication](../examples/LICENSE) and [fixture guide](../examples/README.md).
