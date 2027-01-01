# Changelog

## 0.0.18

- Add a note to selected text in one step: choose **Note on selection…** in the
  right-click menu (command `add_annot_to_highlight`), and saving the note
  highlights the text. A selection inside a highlight edits that highlight's note.
- Ask AI sends the chapter and section the question is about (`sections`), and a
  file with the table of contents, the length of each section and your
  highlights and notes (`notes_file`). Copy the lines for both from
  `examples/ask-ai` into your own script to use them.
- On macOS, opening a file while Thinread runs brings it to the front, and no
  longer fails now and then with "failed to fill whole buffer".
- Add `--words` (and the command `show_words`), which selects a passage on the
  page given with `--page` and scrolls to it. Ask AI sends the place of the
  selected text as `words`, so that a chat can lead back to the passage.
- Number the lines in the text Ask AI sends (`context_lines` and the book's text
  file), and take lines in `--words`, as in `L7-12`: an assistant can link its
  answer to the lines it is about.
- The tab marks are at the bottom of the window's left edge.
- `gl` lists the tabs from top to bottom in the window's bottom-left corner
  instead of in a row, so many more names fit. The tab marks are now as tall as
  the list's lines, so each mark sits beside its name.
- Add outline bars (`tt`, or `outline_bars 1`): the table of contents as thin
  bars down the left edge. Pointing at one shows its title at once, a click goes
  there, and a right-click expands a chapter into its sections. Bars with
  sections under them are thicker and amber.
- `T` opens the table of contents at the chapter you are reading, and typing
  selects the first heading that matches, not the chapter it is under. It replaces
  the contents sidebar: `tc` and its command `toggle_contents` are gone, and the
  sidebar shows page thumbnails only, now with `to`.
- Ask AI sends the path of a PDF's LaTeX source (the `.tex` file with the same
  name in the same folder) instead of writing out the whole text layer. Copy
  the `source_file` lines from `examples/ask-ai` into your own script to use it.

## 0.0.17

- Add the macOS port for Apple Silicon to the main source tree: Cmd works for
  Ctrl shortcuts, touchpad pinch zooms, and Finder opens PDF and DjVu files.
  Windows have no title bar unless `show_titlebar` is 1.
  `packaging/macos/build-app.sh` builds the app.
- Show LaTeX's errors in the editor while the live preview runs, underlined
  where they occur and cleared once fixed.
- Replace the Thinread Live extension for Zed with Thinread LaTeX, which also
  provides colours, outline, texlab, LuaLaTeX builds and SyncTeX.

## 0.0.16

- Release unused GPU textures, share library data across tabs, and keep the
  page raster cache near 128 MiB. A 121-page Wayland test on one NVIDIA GPU
  ended at 307 MiB of GPU memory, down from 1,075 MiB with 0.0.15.
- Run searches and saves in the background, cancel obsolete work, and reuse
  page layouts, highlight geometry, and native rendering resources.
- Improve PDF annotation export and legacy library imports. Retained originals
  now live beside the library in `library.json.imports/`. Copy that directory
  with the library when moving it manually, or use `:export` for a single file.
- Limit recent documents to 256 and navigation history to 512 steps. Older
  documents retain their annotations and reading positions.
- Use sans-serif EPUB body text by default, add a serif option, and improve
  code listings on narrow pages with the host monospace font.

## 0.0.15

- Fix startup warnings on systems with newer Fontconfig rules (#3). Portable
  builds scan standard system, user and bundled font directories directly.
  Custom host Fontconfig rules and extra directories are no longer imported.

## 0.0.14

- Add native two-finger touchpad pinch zoom on Wayland, anchored beneath the cursor.
- Add two-finger touchscreen pinch zoom around the moving contact midpoint.
- Keep pinch zoom responsive without easing, preserve the document anchor across
  rapid input, and handle finger lifts, cancellation, extra contacts, and zoom limits.

## 0.0.13

- Fix EPUB monospace code-block layout in MuPDF where percentage widths on table cells
  (such as Pragmatic Programmers' `table.processedcode` and Pygments' `highlighttable`)
  were evaluated against `em` instead of table width, pushing code past the center of
  the page and causing premature line wrapping.
- Ensure `pre code` wraps cleanly inside EPUB pages even when book stylesheets set
  `code { white-space: nowrap }`.

## 0.0.12

- Load host and bundled UI fonts on demand by matching face rather than scanning
  the entire system font database or loading every weight/style variant on startup,
  eliminating cold-cache font stalls and reducing memory usage.
- Compile GPUI Blade render pipelines in parallel, cache them across windows, skip
  redundant opaque/transparent pipeline recompilation on Wayland compositors with
  server-side decorations, and defer Wayland cursor-theme and XKB compose-table
  initialization until needed.
- Pre-rasterize the initial page in parallel with GPU initialization, render MuPDF
  pages directly to 4-channel BGRA pixmaps, share one Condvar-driven rasterizer
  with neighbor prefetching across tabs, and remove the accidental scroll debounce
  on newly visible pages.
- Replace IPC polling loops with zero-polling event wakeups, move routine session
  and library persistence off the UI thread, and cache per-frame page layout and
  config metadata stamps.
- Add optional `--daemon` resident mode to keep the GPU, font, and rasterizer
  runtime warm with zero windows for ~20 ms subsequent document opens.

## 0.0.11

- Add a compact horizontal tab strip and a vertical sidebar option under Appearance.
- Restore the main window’s tab order and active document when launched without a file.
- Add Vim-style tab switching, tab closing, and menu navigation.
- Add display-independent regression tests for session persistence and keyboard routing.

## 0.0.10

- Use a pinned Mesa 25 backport built for Ubuntu 22.04 for the AppImage-only CPU
  renderer; Ubuntu’s stock Mesa 23 submits frames but leaves this UI blank.
- Prefer hardware Vulkan devices, choosing the known-good bundled CPU renderer
  instead of an older software-only host driver.
- Keep glibc 2.35 compatibility and the standalone executable free of CPU-renderer
  dependencies. Validate actual UI pixels before and after X11 window resizing.
- Retain a 60 Hz X11 repaint fallback when RandR timing discovery is unavailable.

The 0.0.9 paint-check gate rejected the older Mesa stack before publication.

## 0.0.9

- Drain XCB events buffered by checked requests so initial X11 map/expose events
  can start the refresh loop without waiting for unrelated pointer input.
- Check actual painted window pixels before and after a catalog-sized resize,
  in addition to offline startup survival, for both rendering modes.
- Keep CPU-rendering dependencies exclusive to the AppImage.

## 0.0.8

- Add a Mesa Lavapipe CPU renderer to AppImages only for machines with no host Vulkan
  device, including the AppImage catalog’s driverless test VM. Keep the normal
  standalone executable lean; desktops with working drivers use their host GPU.
- Restart into an isolated software-renderer library path before acquiring the
  primary-instance lock; keep glibc and GCC libraries on the host in both modes.
- Test offline windows with host ICD discovery disabled on both architectures
  and on an independent Ubuntu 22.04 runtime host.

The 0.0.7 release gate caught the missing host Vulkan driver and prevented its
publication; its XCB keyboard-library fix is included here.

## 0.0.7

- Bundle the XCB keyboard extension required by the X11 keyboard bridge; it is
  absent on the AppImage catalog’s otherwise complete X11 test system.
- Verify that the extracted reader loads both keyboard libraries from its
  bundled runtime, and gate releases on a separate Ubuntu 22.04 startup test
  without development-library packages.

## 0.0.6

- Enable native X11 window support when no Wayland display is available, fixing
  startup on X11 desktops and the AppImage catalog’s Xvfb test environment.
  Wayland remains preferred when both display variables are set.
- Bundle the X11 keyboard bridge while keeping host X11/XCB libraries aligned
  with the host Vulkan driver.
- Test visible portable and AppImage windows under Xvfb with Internet sockets
  blocked, and verify they survive beyond the catalog’s startup timeout.

## 0.0.5

- Build release downloads in Ubuntu 22.04 containers so the reader and bundled
  libraries work with glibc 2.35 while continuing to use the host glibc and GPU
  libraries. Previously, Ubuntu 24.04 builds required newer glibc symbols.
- Normalize absolute loader paths reported by newer `ldd` versions so the
  host ELF loader is always excluded from the package.
- Check every embedded ELF file in portable executables and AppImages against
  the release glibc baseline, rather than only inspecting the static launcher.

## 0.0.4

- Give mouse-wheel scrolling a shorter, crisper animation with brief acceleration
  and immediate direction changes; leave keyboard and touchpad behavior unchanged.
- Add a Classic mouse-wheel glide setting to restore the original animation.
- Add optional page separator lines and a draggable document scrollbar, including
  horizontal navigation for horizontal strip layouts. Both default to off.
- Add Wayland checks for both wheel modes, separator visibility, scrollbar clicks
  and dragging, and saved navigation preferences.

## 0.0.3

- Fix startup with current Mesa/RADV drivers requiring Wayland symbols such as
  `wl_display_create_queue_with_name` and `wl_fixes_interface`.
- Use host Wayland libraries and the host Vulkan loader instead of bundling
  older copies that can shadow driver dependencies.
- Extend extracted-runtime regression checks to reject bundled Wayland and
  Vulkan libraries.

## 0.0.2

- Fix portable startup failures when current host Vulkan drivers require glibc
  symbol versions absent from the bundled runtime, including the reported
  AMD RADV `GLIBC_ABI_GNU2_TLS` failure.
- Use the host ELF loader, glibc (including libm and compatibility libraries)
  and GCC runtime instead of bundling versions that can conflict with GPU
  drivers. Release downloads require glibc-based Ubuntu 24.04 or newer.
- Add portable library-resolution regression coverage to x86-64 and ARM64 CI,
  plus an optional host Vulkan enumeration probe.

The separate Intel GPUI initialization report has not been reproduced; this
release addresses driver ABI conflicts rather than claiming a shader fix.
