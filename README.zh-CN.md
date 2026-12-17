# RustDockingSystem

[English](README.md) | [简体中文](README.zh-CN.md)

用 Rust 从零实现的 [egui](https://github.com/emilk/egui) 停靠（docking）布局系统。它提供带校验的布局树、带停靠罗盘的指针驱动拖拽停靠，以及通过 egui 渲染的浮动窗口——既支持独立系统窗口（egui 内置 multi-viewport），也支持单窗口内嵌。

项目目前是 `0.1.0` 早期版本，详见[当前状态与限制](#当前状态与限制)。

## 工作区组成

| crate | 职责 |
|-------|------|
| `docking-core` | 纯数据结构与算法：代际 id、arena、支持原子拆分 / 移动 / 停靠 / 浮出操作的布局树、全树校验、布局投影、最小尺寸传播、叶子策略，以及通过可选 `serde` feature 提供的快照序列化。默认零依赖，不含任何 UI 代码。 |
| `docking-interaction` | 指针到命令的交互层：拖拽状态机、命中测试、停靠罗盘、分隔条数学与命令执行。不负责渲染，也不依赖 egui。 |
| `docking-egui` | egui 渲染适配层：只读布局渲染、拖拽预览覆盖层、浮窗后端（`NativeViewportHost` / `InViewportWindowHost`）、中英文文案与系统 CJK 字体自动回退。工作区中唯一依赖 `egui` 的库。 |

依赖方向严格单向：`docking-core` ← `docking-interaction` ← `docking-egui`。

## 主要特性

- **带校验的布局树**：代际 id（`NodeId`、`TabId`、`SurfaceId`）、显式父表、原子的结构修改（成功则 `revision` 递增，失败则树保持不变），以及检查全部内部不变式的 `validate()`。
- **拖拽停靠**：在叶子之间拖动单个 tab 或整片叶子，支持拆分、合并与回停，并提供可配置的停靠罗盘 / 边缘带预览。
- **浮动窗口**：两种后端——`NativeViewportHost`（基于 egui 内置 multi-viewport，由 eframe 承载为独立系统窗口）与 `InViewportWindowHost`（单窗口内嵌浮窗）。
- **多屏与混合 DPI**：视口位置与尺寸以逻辑点保存，并按视口的 `pixels_per_point` 换算；浮窗位置会夹取到可用工作区内。
- **快照**：`docking-core` 的可选 `serde` feature 提供带版本、带校验的多 Surface 布局结构快照与迁移钩子。
- **国际化与字体**：内置简体中文 / English 文案（`Locale`、`DockTexts`），并零依赖自动探测系统 CJK 字体作为 egui fallback。

## 快速开始

需要 stable Rust 工具链（本工作区为 Rust 2021 edition，`egui` 0.38）。

```sh
cargo build
cargo test
cargo run -p docking-egui --example demo
```

`demo` 示例展示了主 surface 与多个浮动 surface、tab / 整叶拖动、停靠罗盘、双浮窗后端切换、实时参数调节、关闭策略、快照保存与恢复，以及简体中文 / English 运行时切换。

## 测试

```sh
cargo fmt --all --check
cargo test --all-targets
cargo test -p docking-core --features serde
cargo clippy --all-targets -- -D warnings
cargo build -p docking-egui --example demo
cargo doc --no-deps
```

`tests/` 目录是一个独立的 QA 测试工作区：

```sh
cd tests
cargo test --no-fail-fast
```

完整的门禁命令与评审清单见 [`docs/qa-gate.md`](docs/qa-gate.md)，与 `Qt-Advanced-Docking-System`、`egui_dock` 的对照设计笔记见 [`docs/docking-design-notes.md`](docs/docking-design-notes.md)。

## 仓库结构

```text
.
├── Cargo.toml                 # workspace 清单
├── crates/
│   ├── docking-core/          # 布局树、布局投影、校验、快照
│   ├── docking-interaction/   # 拖拽状态机、命中测试、罗盘、命令
│   └── docking-egui/          # egui 适配、渲染、覆盖层、浮窗后端、demo
├── tests/                     # 独立 QA 工作区（跨 crate 测试）
├── docs/                      # QA 门禁与设计笔记
└── .github/workflows/ci.yml   # windows-latest CI
```

## 当前状态与限制

- 版本 `0.1.0`：API 仍处于早期阶段，后续版本可能调整。
- 各 crate 均为 `publish = false`，暂未发布到 crates.io。
- 目前已在 Windows 多屏环境实测；CI 运行在 `windows-latest`。
- 本工作区当前固定使用 `egui` `0.38`。

## 生成方式

本项目由 Multica + Gemini Neon + DeepSeek V4.1 Flash 生成。

## 许可证

采用以下任一许可证授权：

- [MIT License](LICENSE-MIT)
- [Apache License, Version 2.0](LICENSE-APACHE)

© 2026 llmmtt99

## 参与贡献

欢迎提交 issue 与 PR。提交前请运行[测试](#测试)中列出的格式化、测试与 clippy 命令。
