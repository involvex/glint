# Glint — agent notes

Glint is a Windows file explorer written in Rust on [GPUI](https://www.gpui.rs/) (Zed's UI framework), with no WebView2, HTML, or JavaScript engine. Builds target Windows 10 or 11, 64-bit, MSVC.

## Useful commands

Run from the repo root (D:/repos/glint), in PowerShell. The project uses **Bun** only where the global instructions require it; this repo's scripts run on Node.js 22+ with no `npm install`.

| Task | Command |
| :--- | :--- |
| Run the app (debug) | `cargo run -p glint` |
| Download bundled `rg` and `fd` (once after clone) | `node scripts/fetch-tools.mjs` |
| Build release `Glint.exe` + index service | `cargo build --release --locked -p glint -p glint-index` |
| Pack the installer | `npm run installer` |
| Format check (CI's `fmt` job) | `cargo fmt --all -- --check` |
| Clippy, all targets, warnings denied | `cargo clippy --workspace --all-targets -- -D warnings` |
| Clippy on the shipped build | `cargo clippy --workspace -- -D warnings` |
| Run all workspace tests | `cargo test --workspace` |
| Tests for the non-window crates | `cargo test -p glint-model -p glint-query -p glint-num -p glint-win -p glint-core -p glint-index --locked --no-fail-fast` |
| Tests for the window crates | `cargo test -p glint-kit -p glint-explorer -p glint-views -p glint-ui --locked --no-fail-fast` |
| Index as fuzz targets build it | `cargo rustc -p glint-index --lib --profile check --locked -- --cfg fuzzing -D warnings` |
| Docs with warnings denied | `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --document-private-items --locked` |
| MSRV check (Cargo.toml `rust-version` is 1.95) | `cargo check --workspace --locked` |
| Check an exe's imports against Windows 10 1809 | `npm run check-imports -- crates/glint/binaries/<tool>-x86_64-pc-windows-msvc.exe` |
| End-to-end tests (drive real `Glint.exe`) | `powershell -STA -File tests/e2e/run.ps1` |
| Benchmark folders, search, copies, start-up | `npm run bench` |
| Translation status | `node scripts/i18n.mjs status` |

All builds go to `target/ui` (set in `.cargo/config.toml`); do not create a second target dir inside `crates/`.

## Technologies

**Core**
- Rust, edition 2024, MSRV 1.95 (`Cargo.toml`), stable MSVC toolchain with Visual C++ build tools
- GPUI (vendored and patched in `vendor/`; see `docs/gpui/VENDOR.md`), with `gpui-component` for styled controls
- `windows` / `windows-registry` 0.101 crates for Win32 calls
- Workspace crates: `glint`, `glint-ui`, `glint-views`, `glint-explorer`, `glint-kit`, `glint-core`, `glint-model`, `glint-query`, `glint-num`, `glint-win`, `glint-index`, `glint-plugin`, `glint-studio`, `glint-data-peek`, `glint-font-desk`, `glint-git`, `glint-media-desk`, `glint-models`, `glint-programs`, `glint-servers`
- Bundled sidecar tools: ripgrep 15.2.0, fd 10.5.2, pdu 0.24.0 engine (versions + SHA-256 in `crates/glint/binaries/pinned.json`)

**Build / release tooling**
- Node.js 22+ for scripts in `scripts/` (they use Node's built-ins; no `npm install`)
- NSIS 3 only to pack the installer (`Glint-setup.exe`)
- cargo-deny + cargo-about for dependency/license checks (pinned releases, verified by SHA-256 in CI)

**Platform constraint**
- `Glint.exe` imports only what Windows 10 1809 has in every edition. Functions newer than that (e.g. Windows 11) are looked up at run time with `GetProcAddress` (`crates/glint-win/src/files/ring.rs` is the example). New imports that Windows 10 does have go into `scripts/windows10-imports.json` via `npm run check-imports -- --update`.

## Best practices

- **Speed is the feature.** Measure before and after a change on a hot path (listing, scrolling, typing, search, start-up); keep the status-bar timings honest.
- **Never panic on input.** No `unwrap()`, `expect()`, out-of-bounds indexing, or truncating `as` casts on anything from outside (typed text, file names, file contents, settings, the index service). Return `Option`/`Result` or clamp. `expect("…")` is for a local, obvious invariant with a message saying why it holds. `unwrap()` is denied outside tests.
- **`unsafe` is for Win32 calls.** Every `unsafe` block gets a `// SAFETY:` note saying why it is sound (what it relies on), not what the code does. Every `unsafe fn` gets a `# Safety` section saying what the caller owes it.
- **Clippy is clean with `-D warnings`.** Where a lint is wrong for a case, use `#[expect(clippy::…, reason = "…")]`, never `#[allow]` — the reason stays next to the code.
- **Format with rustfmt:** `max_width = 120`, edition 2024 (see `rustfmt.toml`).
- **Keep the crate boundaries:** `glint-model` is pure logic (no GPUI, no window, no I/O beyond what it's given); `glint-core` is the engine with no window; `glint-kit` → `glint-explorer` → `glint-views` → `glint-ui` each name only those below. `glint-query` has no Windows code or I/O; `glint-win` depends only on `glint-num`.
- **Strings:** every user-visible string goes through `t!` with English as the key (English catalogs in `locales/`). Never build sentences from translated pieces, never compare translated text with English.
- **Accessibility and RTL:** every interactive element needs a role and a name; layouts use start/end helpers, never left/right assumptions; check new views with `GLINT_LANGUAGE=ar` and `GLINT_LANGUAGE=qps-ploc`.
- **The UI thread never waits:** file system, index service, process work, and hashing go to `cx.background_spawn`; modal Win32 loops and immediate Win32 window messages (`ShowWindow`, `SetForegroundWindow`, etc.) go through `core_bridge::post_to_ui`, never inside a GPUI callback.
- **Views build from `crate::kit`** and never import `gpui_component`; colors and sizes come from `crate::theme`, never literals.
- **Tests:** `#[cfg(test)] mod tests` at the bottom of the file (or `tests.rs` beside a big module), plain `#[test]` functions named for what they check. Headless view tests render via `testing::init`, `testing::open_window`, `testing::lock`, and `window.render_frame` before querying; models inject a replaceable `Source`. No test touches the real engine.
- **No `todo!()`, `unimplemented!()`, or placeholder logic** in anything sent for review.
- **Commits:** word commit subjects for Glint's users — `feat(area): …`, `perf(area): …`, `fix(area): …` (areas listed in `cliff.toml`). Other kinds (`refactor`, `docs`, `test`, `build`, `ci`, `chore`) stay out of release notes. The message body says why, what was measured, and what couldn't be tried.

## Guidelines

**Before you start**
- Bugs: open an issue with the bug template; the app version is in **Settings → About**.
- Features bigger than a small fix: open an issue first to agree on the approach.
- Questions and loose ideas: use [Discussions](https://github.com/shadijhade/glint/discussions).
- Translations: each language is a gettext file in `locales/`; see `docs/translating.md`.

**Set up**
- Windows 10 or 11, Rust stable (MSVC + Visual C++ build tools), Node.js 22+, NSIS 3 only for the installer.
- `git clone https://github.com/shadijhade/glint.git` then `cargo run -p glint`. The first build takes several minutes; later ones take seconds.

**Before you commit or open a PR**
1. `cargo fmt --all -- --check`
2. `cargo test --workspace`
3. `cargo clippy --workspace --all-targets -- -D warnings`
4. `cargo clippy --workspace -- -D warnings`
5. `cargo rustc -p glint-index --lib --profile check --locked -- --cfg fuzzing -D warnings`
6. `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --document-private-items --locked`
7. If you touched locales: `node scripts/i18n.mjs status`
8. If you touched the real app flow: `powershell -STA -File tests/e2e/run.ps1` (leave the mouse and keyboard alone while it runs)

Try UI changes with `cargo run -p glint` and add a screenshot or GIF to the pull request.

**Adding or updating a crate:** prefer light, pure-Rust crates and note what one adds to `Glint.exe`'s size. After changing crates, run `npm run licenses` and commit `THIRD_PARTY_CRATES.md`, then `cargo deny check` (`cargo install --locked cargo-deny cargo-about`). A crate under a license `deny.toml` doesn't list, or a new workspace crate, needs an issue first.

**Updating a bundled tool:** set `version`, `url`, `archiveSha256`, and `member` in `crates/glint/binaries/pinned.json`, run `node scripts/fetch-tools.mjs --pin`, update the version in `README.md` and `THIRD_PARTY_LICENSES.md`, then `npm run check-imports -- <exe>`.

**Releases** are built and signed on GitHub by the maintainer only: bump the version in `Cargo.toml`, write the news in `README.md`, commit as `Release vX.Y.Z`, run the Release workflow, then edit the draft notes, try the installer, and publish. The workflow has a dry-run option that builds and signs without making a release.
