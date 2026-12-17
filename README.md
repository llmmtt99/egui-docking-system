# RustDockingSystem

[English](README.md) | [简体中文](README.zh-CN.md)

A docking layout system for [egui](https://github.com/emilk/egui), written in Rust from scratch. It provides a validated layout tree, pointer-driven drag-and-drop docking with a dock compass, and floating windows rendered through egui — either as independent system windows (egui multi-viewport) or embedded inside a single window.

The project is an early `0.1.0` work in progress. See [Status and limitations](#status-and-limitations).

## Workspace layout

| Crate | Responsibility |
|-------|----------------|
| `docking-core` | Pure data structures and algorithms: generational ids, arena, layout tree with atomic split/move/dock/float operations, full-tree validation, layout projection, minimum-size propagation, leaf policies, and optional snapshot serialization via the `serde` feature. Zero dependencies by default and no UI code. |
| `docking-interaction` | Pointer-to-command interaction layer: drag state machine, hit testing, dock compass, separator math, and command execution. No rendering and no egui dependency. |
| `docking-egui` | egui render adapter: read-only layout rendering, drag overlay, floating-window hosts (`NativeViewportHost` / `InViewportWindowHost`), bilingual UI texts, and automatic system CJK font fallback. The only crate in the workspace that depends on `egui`. |

Dependency direction is strictly one-way: `docking-core` ← `docking-interaction` ← `docking-egui`.

## Features

- **Layout tree with validation**: generational ids (`NodeId`, `TabId`, `SurfaceId`), an explicit parent table, atomic structural operations that either succeed (incrementing `revision`) or leave the tree unchanged, and `validate()` for checking all internal invariants.
- **Drag-and-drop docking**: dragging tabs or whole leaves between leaves, splitting, merging, and re-docking with a configurable dock compass / edge-band overlay.
- **Floating windows**: two backends — `NativeViewportHost` (egui's built-in multi-viewport support, real OS windows via eframe) and `InViewportWindowHost` (floating panels embedded in the main window).
- **Multi-monitor and mixed-DPI handling**: viewport positions and sizes are kept in logical points and converted with the viewport's `pixels_per_point`; floating windows are clamped to the available work area.
- **Snapshots**: optional `serde` feature in `docking-core` provides versioned, validated snapshots of the layout structure and multiple surfaces, with a migration hook.
- **Internationalization and fonts**: built-in English / Simplified Chinese UI texts (`Locale`, `DockTexts`) and zero-dependency detection of system CJK fonts as egui fallbacks.

## Quick start

Requires a stable Rust toolchain (developed against Rust 2021 edition with `egui` 0.38).

```sh
cargo build
cargo test
cargo run -p docking-egui --example demo
```

The `demo` example shows the main surface and multiple floating surfaces, tab/leaf dragging, the dock compass, switching between the two floating-window backends, live parameter tuning, close policies, snapshot save/restore, and runtime switching between Simplified Chinese and English.

## Testing

```sh
cargo fmt --all --check
cargo test --all-targets
cargo test -p docking-core --features serde
cargo clippy --all-targets -- -D warnings
cargo build -p docking-egui --example demo
cargo doc --no-deps
```

An independent QA test package lives in `tests/` as its own workspace:

```sh
cd tests
cargo test --no-fail-fast
```

See [`docs/qa-gate.md`](docs/qa-gate.md) for the full QA gate commands and review checklist, and [`docs/docking-design-notes.md`](docs/docking-design-notes.md) for design notes comparing this implementation with `Qt-Advanced-Docking-System` and `egui_dock`.

## Repository structure

```text
.
├── Cargo.toml                 # workspace manifest
├── crates/
│   ├── docking-core/          # layout tree, layout projection, validation, snapshots
│   ├── docking-interaction/   # drag state machine, hit testing, compass, commands
│   └── docking-egui/          # egui adapter, rendering, overlays, window hosts, demo
├── tests/                     # independent QA workspace (cross-crate tests)
├── docs/                      # QA gate and design notes
└── .github/workflows/ci.yml   # CI on windows-latest
```

## Status and limitations

- Version `0.1.0`: the API is still early and may change between releases.
- All crates have `publish = false`; they are not published to crates.io yet.
- The project has been tested on a multi-monitor Windows environment; CI runs on `windows-latest`.
- egui is currently pinned to `0.38` in this workspace.

## Built with

This project was generated with Multica + Gemini Neon + DeepSeek V4.1 Flash.

## License

Licensed under either of

- [MIT License](LICENSE-MIT)
- [Apache License, Version 2.0](LICENSE-APACHE)

at your option.

© 2026 llmmtt99

## Contributing

Issues and pull requests are welcome. Before submitting, please run the formatting, test, and clippy commands listed under [Testing](#testing).
