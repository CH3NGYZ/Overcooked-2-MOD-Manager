# Native desktop UI

OC2ModHub opens a GPUI window by default. The same executable runs the existing manager services in a Tauri host.

The [Cargo workspace](../Cargo.toml) has two desktop crates. Both use the root `Cargo.lock` and write build output to `target/`.

| Directory | Responsibility |
| --- | --- |
| [src-gpui](Cargo.toml) | The `oc2-native` crate owns the window, interactions, dialogs, previews and keyboard shortcuts. Its [example](examples/visual-check.rs) runs with an in-memory host. |
| [src-tauri](../src-tauri/Cargo.toml) | The `app` crate starts the desktop processes. Its [host adapter](../src-tauri/src/gpui_host.rs) connects the renderer to the manager services. |

The renderer has no Tauri dependency. Its [build script](build.rs) reads language and tutorial data from [src](../src/) through [locales.mjs](locales.mjs). You can build and test the renderer on its own without initializing the manager's resource submodule.

## Window previews

These Windows screenshots show OC2ModHub 2.6.9 with public data from the built-in sources. The MOD catalog uses the global region and the map catalog uses mainland China. Dependency checks are pending because no game directory was configured. See the [English screenshots](../README.md#screenshots) for the same catalogs in English.

| MOD catalog | MODs by source and category |
| --- | --- |
| ![](<../assets/readme/mods-zh-CN.webp>) | ![](<../assets/readme/groups-zh-CN.webp>) |
| [查看原图](<../assets/readme/mods-zh-CN.webp>) | [查看原图](<../assets/readme/groups-zh-CN.webp>) |

| Version selection | MOD dependencies and conflicts |
| --- | --- |
| ![](<../assets/readme/versions-zh-CN.webp>) | ![](<../assets/readme/dependencies-zh-CN.webp>) |
| [查看原图](<../assets/readme/versions-zh-CN.webp>) | [查看原图](<../assets/readme/dependencies-zh-CN.webp>) |

| Custom maps in light mode | Map requirements and release notes |
| --- | --- |
| ![](<../assets/readme/maps-zh-CN.webp>) | ![](<../assets/readme/map-release-zh-CN.webp>) |
| [查看原图](<../assets/readme/maps-zh-CN.webp>) | [查看原图](<../assets/readme/map-release-zh-CN.webp>) |

| Framework controls | Repository sources |
| --- | --- |
| ![](<../assets/readme/framework-zh-CN.webp>) | ![](<../assets/readme/sources-zh-CN.webp>) |
| [查看原图](<../assets/readme/framework-zh-CN.webp>) | [查看原图](<../assets/readme/sources-zh-CN.webp>) |

### Using the native window

- Scroll continuously through MODs, maps and chefs. The chef editor loads visible portraits first and preloads the adjacent rows. Zoom changes the content size without resizing the window.
- Hover over a title bar tool to inspect it. Click to keep its panel open. The panel and its dropdowns follow their controls when you resize the window. Click outside or press Esc to return to the same search, filters and list position.
- Filter by a status count, source or category. Choose the same filter again to clear it. The mouse wheel scrolls a long row of source filters horizontally. When sorting by name, click the source or category heading to collapse that branch.
- Open a catalog card to read its full description. The install tab keeps the file selector and install action below the independently scrollable dependency table and release notes. A wrench in the status column opens a review of the proposed changes for that item. The host checks the selected version or installed owner again before planning.
- Click an installed item's header to expand or collapse its files. Switches, menus and action buttons within a row work independently. To install a local file, drop it on the installation area.
- In Settings, the HTTP proxy address is visible as you edit it. Save the address with Enter or the Save button. Enabling the proxy is a separate switch.
- To revisit the tutorial, open **Tools → Advanced → Replay tutorial**. It uses an isolated example. Each hint follows the highlighted control and scrolls it into view.

## Run from a checkout

Use current stable Rust and Node.js 24. The locked dependencies require at least Rust 1.91. Node reads the shared locale tables, Markdown language names and tutorial steps at build time. The native debug window can run without a JavaScript package install or a Vite server.

- On Windows x64 use the MSVC Rust toolchain, Visual Studio C++ build tools, the Windows SDK with `fxc.exe`, and WebView2 for verification and compatibility windows. Set `GPUI_FXC_PATH` to the SDK compiler if automatic detection fails.
- On macOS use Xcode and its command line tools, and the Rust target matching the Mac. The CI matrix builds Apple silicon and Intel separately.

### Preview the interface

From the repository root, run the GPUI example to explore the interface with an in-memory catalog and sample files. Installation and publishing actions are simulated. Close the window to discard the session.

```sh
cargo run --locked --manifest-path src-gpui/Cargo.toml --features visual-check --example visual-check
```

#### Iterate on native UI

- **Edit styles live:** In the preview, press Ctrl+Shift+I (Windows) or Command+Option+I (macOS), pick an element, and edit its **JSON Styles** or **Rust Styles**. Valid edits redraw the selected element without compiling. These overrides are temporary and do not change source files. This is a style editor, not an animation timeline or a Rust code editor.
- **Rebuild on save:** With [Watchexec](https://watchexec.github.io/watchexec/watchexec.1.html) installed, run the following from the repository root. Cargo reuses the debug build cache, but each restart resets the preview's window state. This only runs the offline preview, not the manager host.

```sh
watchexec --restart --debounce 400ms --shell=none --watch src-gpui --watch src -- cargo run --locked --manifest-path src-gpui/Cargo.toml --features visual-check --example visual-check
```

The shared timings and distances are in [motion.rs](src/manager/motion.rs). Dialogs and catalog drawers keep their 200 ms entrance and 130 ms exit. Menus use a shorter 100/90 ms transition; changing tabs or installation steps fades the body without replaying the surrounding controls. With reduced motion enabled, these transitions snap and the connecting indicator stays still. Changing the timings currently requires a rebuild. GPUI Kit supports experimental Rust hot patching through its optional `hot-reload` feature, but the manager and preview do not enable it. Vite only reloads the Vue compatibility UI.

### Start the full manager

Initialize the resource submodule from the repository root and start the host.

```sh
git submodule update --init --recursive
cargo run --locked -p app --bin app
```

This is a real manager session. It uses the configured game and manager data directories. The debug executable is written to `target/debug/`. Set `CARGO_TARGET_DIR` to use a different build directory.

Only debug builds accept `--web-ui` for side-by-side development with the Vite server running. Release builds always start GPUI. The host retains the compatibility assets for automatic recovery if the renderer fails.

In the native window, open Developer Tools from Tools to inspect the GPUI element tree. Use Ctrl+Shift+I on Windows or Command+Option+I on macOS to toggle the inspector. The compatibility window retains its WebView developer console.

| Action | Windows | macOS |
| --- | --- | --- |
| Find in catalogs, chef lists or level previews | Ctrl+F | Command+F |
| Refresh | F5 or Ctrl+R | F5 or Command+R |
| Save the open configuration or chef changes | Ctrl+S | Command+S |
| Zoom in, zoom out, reset zoom | Ctrl+plus, Ctrl+minus, Ctrl+0 | Command+plus, Command+minus, Command+0 |
| Dismiss a dialog or clear a chef selection | Esc | Esc |
| Advance or rewind the tutorial | Right or Left arrow, mouse wheel | Right or Left arrow, mouse wheel |
| Close with the unsaved changes check | Ctrl+W | Command+W or Command+Q |

## How it works

GPUI and the host each need their platform's main event loop. The host starts a renderer process from its own executable. They exchange requests, replies, progress and notifications through inherited pipes. Standard output in the renderer is reserved for this protocol. Closing the host pipe closes the renderer. If the renderer fails, the host tries to restore the compatibility window.

The host owns single-instance activation, verification windows, downloads, update checks and all filesystem mutations. The dispatcher in [gpui_host/dispatch.rs](../src-tauri/src/gpui_host/dispatch.rs) uses the existing command implementations and update guard. MOD and map installs use one dialog through inspection, planning, downloading, and preparation. Native review shows the prepared plan, including bundled DLLs, files, and overwrite evidence, before **Confirm Install** sends its ID. Canceling the review revokes its controls immediately; the host still releases the previous request and any temporary staging it owns. An unfinished transaction opens explicit recovery actions; Retry or Pause uses that recovery record's ID and revision. Recovery never installs the original package: the renderer obtains a fresh plan and waits for confirmation again.

Native appearance, locale, reading history, sort order, publishing provider and colorful names are stored in `native-ui.json` in the manager data directory. On a packaged upgrade, the first native session can read those preferences from the old local origin using a hidden local page. This reads a fixed list of keys and leaves the original profile intact. The main configuration, manifests and caches remain shared.

The native Markdown reader uses [mermaid-rs-renderer](https://docs.rs/mermaid-rs-renderer/0.3.1/mermaid_rs_renderer/) to draw Mermaid diagrams offline. Unsupported diagrams stay visible as code. **Load external images** shows how many images it will fetch and lists their source domains. It requests up to 16 images per document, one at a time, over direct public HTTP or HTTPS connections. Each image is limited to 6 MiB and displayed as a static preview. The reader checks redirect destinations, ignores local file references and stops requesting more images when you close the document.

## Verification

Run these commands from the repository root. The Rust interaction tests use an in-memory host and deterministic GPUI windows. They check hit areas, scrollbar dragging, popup focus, release selection, dependency reviews and tutorial placement. The full tutorial runs at both 100% and 200% zoom.

```sh
node --test tests/native-ui-contract.test.mjs
cargo fmt --all -- --check
cargo clippy --locked --manifest-path src-gpui/Cargo.toml --features visual-check --all-targets -- -D warnings
cargo test --locked --manifest-path src-gpui/Cargo.toml --features visual-check --lib -- --test-threads=1
cargo test --locked -p app --lib --jobs 1 -- --test-threads=1
```

Run the host tests serially to keep unrelated disk activity outside the loopback download tests' short time limits. Each transfer still exercises its own concurrent requests.

On a machine with a graphics session, the following commands exercise the actual desktop renderer using fixtures. They do not start the manager services, access a game installation or download releases. Pass an executable path to the smoke script for a custom build directory or release build.

```sh
cargo build --locked -p app --bin app
node scripts/native-ui-smoke.mjs
cargo run --locked --manifest-path src-gpui/Cargo.toml --features visual-check --example visual-check -- .tmp/native-captures
```

Append `--catalog-groups-only` after the screenshot directory to capture the MOD Install and Map Install group views at the default, window minimum, and compact sizes. The compact captures include the end of each list.

Append `--changes-only` after the screenshot directory to capture only the transaction dialog. The in-memory short and long map plans cover a same-version replacement, a bundled DLL, grouped resource paths, and an untracked overwrite with its backup path. The example captures the window minimum and a compact logical display, then dispatches a wheel event inside the dialog. No installation is performed.

The [Native desktop workflow](../.github/workflows/native-ui.yml) runs on pull requests and manual dispatches. It checks the command and translation contracts, runs interaction tests, links the application and runs the manager tests on each OS. On Mac runners with an active Metal display it also starts the real GPUI renderer with fixture data and saves the sample windows in the `native-captures-<target>` artifact. A runner without a display records the skipped window checks in its summary. The normal release workflow handles signing and packaging separately.
