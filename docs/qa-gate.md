# QA 门禁（RustDockingSystem）

本文件是**可执行的门禁**，不是建议清单。任何交付（PR、跨 crate 改动）
都必须附上下面四条命令的实际执行结果；缺一条即视为未交付。

适用范围：`crates/docking-core`、`crates/docking-interaction`、`crates/docking-egui`
（workspace 成员全部适用）。本地可选的对照参考仓库 `egui_dock/`、`Qt-Advanced-Docking-System/`
不属于本 workspace 成员，不参与门禁。

---

## 1. 门禁命令

在仓库根目录执行：

| # | 命令 | 通过标准 | 失败意味着 |
|---|------|----------|------------|
| 1 | `cargo fmt --all --check` | 退出码 `0`，**无任何输出** | 有文件未格式化。改用 `cargo fmt --all` 后重跑，不要靠肉眼对齐 |
| 2 | `cargo test --all-targets` 与 `cargo test` | 全部测试目标与 doc-test 均为 `ok`、`0 failed` | 逻辑回归或新增用例失败 |
| 3 | `cargo test -p docking-core --features serde` | 全部测试与快照用例 `ok`、`0 failed` | `serde` 可选特性编译或快照序列化/反序列化回归 |
| 4 | `cargo clippy --all-targets -- -D warnings` | 退出码 `0`，无 `warning:` / `error:` | lint 未清；`-D warnings` 会把 warning 升级成错误，所以退出码非 0 就是不合格 |

补充（推荐，尤其改动 `src/` 或示例后）：

- `cargo build --all-targets` —— 连带 examples / benches 一起编译；改动演示时单独确认 `cargo build -p docking-egui --example demo`。
- `cargo doc --no-deps` —— crate 开了 `#![deny(missing_docs)]`，公共项漏文档会在这里炸。

### 1.1 期望输出（基线样例）

```
$ cargo fmt --all --check
（无输出，退出码 0）

$ cargo test --all-targets
（26 个测试目标全部 ok，累计 228 passed; 0 failed）

$ cargo test
（228 passed + 3 doc-tests = 231 passed; 0 failed）

$ cargo test -p docking-core --features serde
（全部 ok，累计 117 passed; 0 failed）

$ cargo clippy --all-targets -- -D warnings
    Finished `dev` profile [unoptimized + debuginfo] target(s)
（无 warning，退出码 0）
```

用例数量会随 crate 增长而变化，**看的是每个 `test result` 都是 `0 failed` 且退出码为 0**，
不是数字本身。

### 1.2 必须注意的两个坑

1. **cargo 把进度、警告和错误都写到 stderr**。在 Windows PowerShell 里
   `$ErrorActionPreference='SilentlyContinue'` 会把 stderr 一起吞掉，`2>&1 | Out-String`
   也可能只剩 `RemoteException` 噪音。结果是「看不到输出」被误当成「通过」。
   正确做法：用 `cmd /c "cargo clippy --all-targets -- -D warnings 2>&1 & echo EXIT=%errorlevel%"`
   并且**同时看退出码**。

2. **cargo 有缓存，不会重复打印**。如果不带任何改动重跑，clippy 可能只输出
   `Finished` 就返回 0——这仍是真实执行结果；但如果你要一份「从零开始」的记录，
   先 `cargo clean -p docking-core` 再跑，输出里会出现 `Checking docking-core v0.1.0`。

---

## 2. 评审清单（按顺序，六类）

评审必须**真的读代码**并 **真的跑门禁**；只读 diff 不算评审。

### 2.1 正确性

- 位置型索引（`u32` 下标 / `GenerationalIndex`）在删除后是否可能命中新对象？
  每个「先校验、后按下标取可变引用」的地方，中间是否插入了可能改动 arena 的操作？
- 借用在哪些路径上可能 panic？`unwrap` / `expect` / `unreachable!` / 索引切片
  （`children[0]`、`fractions[index]`）分别落在「用户输入」还是「内部不变量」上？
- 可预期的失败（找不到节点 / tab、下标越界、非法比例）是否都返回 `Result`，
  而不是崩溃或静默 `None`？

### 2.2 不变量

- 类型 / 字段注释里写的不变量，`validate()` 是否**确实**检查了？逐条对照，
  找出「只存在于文档里」的检查。
- `validate()` 是返回第一个违例还是全部违例？调用方依赖的是哪种语义？
- `revision` 的契约是否被遵守：失败不改状态（含 `revision`）、成功且**实际有变化**时
  恰好 +1、无变化的成功操作不加。

### 2.3 边界

空树、单叶子、单 tab、删到空、只剩两个子节点、最深一层、比例 `0.0` / `1.0` /
`NaN` / `±∞` / 次正规数、节点数上限、`u32` 索引回绕。每个边界至少一个用例。

### 2.4 测试

- 新增行为是否有对应测试？错误分支是否被覆盖（**不只是** `assert!(result.is_err())`，
  要断言错误变体与字段）？
- 失败路径是否断言了「失败后状态未变」（`revision`、`node_count`、`tab_count`、
  节点内容）？
- 随机 / 属性测试是否用手写 LCG、种子是否固定并写进注释？每步之后是否跑 `validate()`？
- `validate()` 自身每个 `ValidationError` 变体是否被构造出来测过？（从 `tests/` 无法
  构造非法状态，只能由 crate 内的 `#[cfg(test)]` 单测覆盖。）

### 2.5 性能陷阱

- 每帧都调用的函数里是否有分配 / `clone` / 线性扫描（`find_tab`、`parent_link`、
  `tab_count` 都是 O(节点数)）？
- 结构变更里是否把 O(n) 扫描放进了循环（例如对 k 个 tab 各调一次 `find_tab`）？
- `Vec` 是否只增不减（arena 无压缩）？是否可接受？

### 2.6 API 一致性

- 命名与返回值形态是否一致（同一种失败用 `Option` 还是 `Result`）？
- 错误变体的 `Display` 文案是否与触发条件一致（文案说谎比缺文案更危险）？
- 公共项是否都有文档注释（`#![deny(missing_docs)]` 会兜住，但语义是否清楚是另一回事）？
- 是否存在「只能构造、无法填充」的公开 API（例如只能 `new()` 出空树却没有插入原语）？

---

## 3. 评审意见格式

固定四段，**结论先行**：

```
结论：通过 / 有条件通过 / 不通过

blocking（必须改，改完重跑门禁）
1. crates/docking-core/src/tree.rs:203 —— 问题一句话。
   改法：<具体到函数与写法>。
2. ...

non-blocking（可延后，不影响本次验收）
1. crates/docking-core/src/error.rs:18 —— ...
   建议：...

门禁重跑
- cargo fmt --all --check   → 0（无输出）
- cargo test                → 全部 ok，0 failed
- cargo clippy ... -D warnings → 0，无 warning
```

规则：

- 每条意见**必须**带 `path:line`（Windows 下仍用仓库相对路径 + 行号，便于点开）；
  定位不到具体行的意见一律降级为讨论，不写进报告。
- blocking 必须给**改法**，不能只写「这里有问题」。
- 禁止「整体不错」「建议优化」这类不可验收的判断。
- 结论判定：
  - **不通过**：门禁任一失败，或存在正确性 / 数据损坏级缺陷；
  - **有条件通过**：门禁全绿，但存在阻塞后续 crate 的 API 缺陷（例如错误语义说谎、
    缺关键原语）——列出条件，改完即可转「通过」；
  - **通过**：门禁全绿，且无阻塞级意见。
- 若实现缺陷导致新用例失败：**保留失败用例**，在报告里标注「预期失败，指向 `path:line`」，
  不要为了让门禁变绿而删测试。

---

## 4. 新增公共 API 的测试最低要求

每新增一个公共 API（函数 / 方法 / 枚举变体 / trait），合入前至少具备：

| 要求 | 说明 |
|------|------|
| 一个正向用例 | 正常输入 → 断言返回值**和**所有可观察的状态变化（`revision`、节点内容、计数） |
| 一个错误路径用例 | 非法输入 → 断言具体错误变体与字段，而不仅是 `is_err()` |
| 失败原子性 | 错误路径必须断言失败后状态未变：`revision`、`node_count`、`tab_count`、相关节点内容 |
| 不变量复查 | 任何结构变更之后调用 `tree.validate()`，并断言 `is_ok()` |
| 边界 | 若 API 接受下标 / 比例 / 集合，至少覆盖空、单项、越界、`NaN`/`±∞` 中适用的几项 |
| 零依赖 | 不得为了测试新增 crate；随机数用手写 LCG（如 `tests/randomized_ops.rs`），种子固定并写进注释 |
| 文档 | 公共项必须有文档注释，且 `# Errors` / `# Panics` 与实现一致 |

测试放在 `crates/<crate>/tests/*.rs`（集成测试，只用公共 API）。需要构造非法内部状态
才能测的分支（例如 `validate()` 的各个 `ValidationError`）写在 crate 内的
`#[cfg(test)] mod tests`，由实现方维护。

---

## 5. 当前基线（Phase 2 收口记录，2026-12-15 18:20）

| 项目 | 结果 |
|------|------|
| `cargo fmt --all --check` | 通过（无输出，退出码 0） |
| `cargo test --all-targets` | 通过：26 个测试目标共 **228 passed / 0 failed** |
| `cargo test` | 通过：**228 passed + 3 doc-tests = 231 passed / 0 failed** |
| `cargo test -p docking-core --features serde` | 通过：**117 passed / 0 failed**（含快照序列化/反序列化与 doc-test） |
| `cargo clippy --all-targets -- -D warnings` | 通过（退出码 0，无 warning） |
| `cargo build -p docking-egui --example demo` | 通过（退出码 0） |
| `cargo doc --no-deps` | 通过（退出码 0；默认 feature 尚余 5 条 `serde` cfg 外文档链接 warning，见 §6） |

集成测试清单（3 个 crate 共 22 个集成测试文件，另加各 crate 单测与 doc-test）：

- `crates/docking-core/tests/`：`tree_ops.rs`、`move_ops.rs`、`surface.rs`、`layout.rs`、`layout_random.rs`、`randomized_ops.rs`、`snapshot.rs`（`serde`）、独立 QA `qa_invariants.rs`（10 例）与 `qa_surface_and_move.rs`（12 例）
- `crates/docking-interaction/tests/`：`state_machine.rs`、`hit_test.rs`、`splitter.rs`、`apply.rs`、`floating.rs`、`randomized.rs`、独立 QA `qa_apply_and_floating.rs`（7 例）
- `crates/docking-egui/tests/`：`render_headless.rs`、`e2e_interaction.rs`、`floating_headless.rs`、`floating_regressions.rs`（7 例，覆盖浮窗回归缺陷修复）、`e2e_floating.rs`、独立 QA `qa_render_and_platform.rs`（7 例）

> 历史基线参考：2026-12-14 21:35（Phase 1 `docking-core` 阶段）为 49 passed / 0 failed。

## 6. 已知缺口（后续迭代清理）

- `ValidationError` 共 13 个变体，尚有部分非法内部状态分支未在 `src/validate.rs` 的 `#[cfg(test)]` 模块逐一构造覆盖；公开 API 造不出 arity > 2 的 `Split`，多孩子 `normalize_fractions` / `rescale_others` 分支待引入 `insert_child` / `merge` 后补测。
- CI 已配置在 `.github/workflows/ci.yml`（`windows-latest`），覆盖 §1 的门禁命令。
- Phase 2 QA 复评（0 blocking）延后到后续迭代的 non-blocking 项：
  - `docking-core`：surface 回滚 `revision` 语义、`bring_to_front` / `frontmost_visible_floating` 对隐藏与最小化窗口的焦点语义、`TreeError::NotALeaf` 在 `set_fraction` 的 Display 文案、快照结构错误与 `DroppedEmptyFloatingSurface` 诊断区分、默认 feature 下 `crates/docking-core/src/lib.rs:7-9` 的 5 条 unresolved doc link warning；
  - `docking-interaction`：`hit_test_surfaces_excluding` 热路径避免每帧重复排序分配；
  - `docking-egui`：`WorkArea` 非有限值与越界首帧命中边界、`platform.rs:500-507` `embed_viewports=false` 极端自定义后端定位偏差、`platform.rs:576-604` egui 独立 viewport 子窗失焦时补发 `FocusLost`、`floating_title` 每帧字符串分配优化，以及真实桌面环境下的多窗口手工视觉冒烟。
