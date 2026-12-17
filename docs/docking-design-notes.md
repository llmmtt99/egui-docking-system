# Qt-ADS 与 egui_dock 对照设计笔记

> 面向 RustDockingSystem 的设计输入。对照对象：`Qt-Advanced-Docking-System`（C++/Qt，`CMakeLists.txt:30` 声明 5.1.1）、`egui_dock`（Rust/egui，`Cargo.toml:5` 声明 0.23.0，`CHANGELOG.md:3` 记录升级到 egui 0.38）。
>
> 方法：只读源码逐文件核对，引用格式为 `仓库名/src/文件:行号`，行号只对应当前工作树。两份克隆都与上游发布版存在差异（Qt 侧含 Wayland/native-window 补丁与中文注释，egui 侧为 0.23 发布提交），因此**行号不能跨版本复用**。凡未能从源码直接读出结论的，标「未确认」。

先说三个会直接影响后续设计的「名不对版」发现，避免照抄旧文档：

1. **Qt-ADS 5.1.1 的状态不是二进制 `QDataStream`**，而是 XML，默认再经 `qCompress` 压缩。证据：保存用 `QXmlStreamWriter`（`Qt-Advanced-Docking-System/src/DockManager.cpp:877-878`），读取器直接继承 `QXmlStreamReader`（`Qt-Advanced-Docking-System/src/DockingStateReader.h:21`），恢复时用 `startsWith("<?xml")` 区分明文与压缩（`Qt-Advanced-Docking-System/src/DockManager.cpp:479`）。任务书里「二进制 QByteArray」与这份源码不符；旧版本是否如此，本仓库只有浅提交、无从核实（**未确认**）。
2. **Qt-ADS 没有 `EqualSplitterSizes`，也没有 `findDockAreaWidget` / `dockAreas()`**。对应能力是 `EqualSplitOnInsertion`（`Qt-Advanced-Docking-System/src/DockManager.h:227`）、`dockArea(i)`/`dockAreaCount()`、`openedDockAreas()`（`Qt-Advanced-Docking-System/src/DockContainerWidget.cpp:1876-1893`、`2021-2033`）。
3. **egui_dock 没有 `must_have_parents` / `is_correct` / `normalize` / `remove_empty_leaf`，也没有 `Surface::drop_zone`、`DraggedLeaf`**。0.23.0 的对应物是 `Tree::balance()`（`egui_dock/src/dock_state/tree/mod.rs:871`）、`remove_leaf()`（`egui_dock/src/dock_state/tree/mod.rs:616`），以及用 `TabDestination::Window` 表达「拖出成窗」（`egui_dock/src/widgets/dock_area/drag_and_drop.rs:348-349`）。

## 一、布局树数据结构

### 1.1 Qt-ADS 怎么做

Qt-ADS 里**不存在一棵独立的布局树对象**：树就是 QWidget 的父子层级本身。`CDockManager` 直接继承 `CDockContainerWidget`（`Qt-Advanced-Docking-System/src/DockManager.h:78`），后者是 `QFrame`（`Qt-Advanced-Docking-System/src/DockContainerWidget.h:68`）；每个容器持有一个 `CDockSplitter* RootSplitter`（`Qt-Advanced-Docking-System/src/DockContainerWidget.cpp:149`），splitter 的子节点要么是 `CDockAreaWidget`（叶，tab 组），要么是嵌套的 `CDockSplitter`（内节点）。遍历代码就是 `qobject_cast<QSplitter*>` 后递归子 widget，没有第二种结构来源。

节点层级可以概括为：容器 → splitter → (splitter | area) → area → (title bar | tab bar | 当前页 widget)。插入时的换向规则很直接：区域数 ≤1 时直接改根 splitter 的方向，方向不一致则新建一层 splitter 包住旧根（`Qt-Advanced-Docking-System/src/DockContainerWidget.cpp:1334-1377`）。所有 splitter 统一由工厂函数配置 `setOpaqueResize(testConfigFlag(OpaqueSplitterResize))` 与 `setChildrenCollapsible(false)`（`Qt-Advanced-Docking-System/src/DockContainerWidget.cpp:350-356`）。

**tab 组（叶）不是 splitter，而是一个自定义布局加一个指针列表。** `CDockAreaWidget` 的私有布局 `CDockAreaLayout` 只持有 `QList<QPointer<QWidget>> m_Widgets` 和当前索引（`Qt-Advanced-Docking-System/src/DockAreaWidget.cpp:79-85`），并且**只有当前页真正挂在父 `QBoxLayout` 上**：切换 tab 时把新页 `insertWidget` 进去、旧页仅 `hide()`（`Qt-Advanced-Docking-System/src/DockAreaWidget.cpp:222-264`）。源码注释明确写了这一点（`Qt-Advanced-Docking-System/src/DockAreaWidget.cpp:75-78`）。这意味着一个非激活的 `CDockWidget` 可能 `parent()==nullptr`，是理解其生命周期最容易踩空的地方。

不变式不是靠断言维护的，而是靠删除流程隐式维持：

| 不变式 | 维护方式 |
|---|---|
| 区域非空 | `ContentsLayout` 为空时 `removeDockArea()` 后 `deleteLater()`（`DockAreaWidget.cpp:673-677`） |
| splitter 至少 2 个孩子 | 只剩 1 个孩子时用该孩子替换自己（`DockContainerWidget.cpp:1825-1834`） |
| 根 splitter 不被冗余包裹 | 根的孩子若仍是 splitter，则把根替换成它（`DockContainerWidget.cpp:1799-1823`） |
| 空 splitter 不可见 | 自底向上 `hasVisibleContent()` 为假就 `hide()`（`ads_globals.cpp:399-409`） |
| 子项不可被拖到 0 宽 | `setChildrenCollapsible(false)`（`DockContainerWidget.cpp:354`） |

内存管理是标准 QObject 父子树加显式 `deleteLater()`：`CDockWidget::setDockArea` 里 `setParent(DockArea)`（`Qt-Advanced-Docking-System/src/DockWidget.cpp:848-853`），关闭时 `flagAsUnassigned()` 把它挂回 manager 并保留 tab（`Qt-Advanced-Docking-System/src/DockWidget.cpp:867-874`）；真正删除走 `deleteDockWidget()` 注销再 `deleteLater()`（`Qt-Advanced-Docking-System/src/DockWidget.cpp:1156-1163`）。

### 1.2 egui_dock 怎么做

egui_dock 相反，有显式树，而且是**隐式索引的完全二叉树**。`Tree<Tab>` 的字段只有 `nodes: Vec<Node<Tab>>` 加 `focused_node`、`collapsed`、`collapsed_leaf_count` 三个状态位（`egui_dock/src/dock_state/tree/mod.rs:131-138`）。模块注释规定了索引规则：根恒为 0，节点 *n* 的左子在 `n*2+1`、右子在 `n*2+2`（`egui_dock/src/dock_state/tree/mod.rs:108-124`）。因此**没有子指针、没有 parent 指针**，父子关系靠算术推导（`NodeIndex::parent()` 即 `(i-1)/2`，`egui_dock/src/dock_state/tree/node_index.rs:42-65`）。

节点四态：`Empty`、`Leaf(LeafNode)`、`Vertical(SplitNode)`、`Horizontal(SplitNode)`（`egui_dock/src/dock_state/tree/node/mod.rs:13-25`）。叶子里直接内联 tab 值：`LeafNode<Tab>` 有 `tabs: Vec<Tab>`、`active: TabIndex`、`scroll: f32`、`collapsed`、`tab_bar_hidden`，以及缓存的 `rect` 与 `viewport`（`egui_dock/src/dock_state/tree/node/leaf.rs:14-35`）。注意几何是每帧写回节点里的，不是只在渲染层临时保存。内节点 `SplitNode` 则只有 `rect`、`fraction: f32`、`fully_collapsed`、`collapsed_leaf_count`（`egui_dock/src/dock_state/tree/node/split.rs:10-22`）。

不变式与清理策略：

- 删叶：`remove_leaf` 把兄弟子树整体上移到父位置，再裁掉尾部多余的 `Empty`（`egui_dock/src/dock_state/tree/mod.rs:646-691`）；父节点与自身先置 `Empty`。
- 批量删：`retain_tabs` 收集被清空的节点后调 `balance()`；双空则父置 `Empty` 并递归，单空则与唯一子交换（`egui_dock/src/dock_state/tree/mod.rs:871-891`）。
- 分裂：`Node::split` 断言 `fraction ∈ 0..=1`（`egui_dock/src/dock_state/tree/node/mod.rs:144`），随后把 `nodes` 扩到 `(1 << (level+1)) - 1` 的完全树长度并搬移子树（`egui_dock/src/dock_state/tree/mod.rs:487-528`）。

`Surface` 是树外面的一层：`Empty | Main(Tree) | Window(Tree, WindowState)`（`egui_dock/src/dock_state/surface.rs:12-21`），`DockState` 持有 `Vec<Surface<Tab>>` 与 `focused_surface`（`egui_dock/src/dock_state/mod.rs:45-52`）。主 surface 恒为 0，窗口 surface 复用空槽（`egui_dock/src/dock_state/mod.rs:420-444`）。

### 1.3 差异与取舍

| 维度 | Qt-ADS | egui_dock | 代价对比 |
|---|---|---|---|
| 表示 | 无显式树，QWidget/QSplitter 层级即树 | 显式 `Vec<Node>` 二叉树 | Qt 省模型但结构不可独立测试；egui 可测但要把几何写回节点 |
| 节点度 | splitter 是 N 叉 | 严格二叉 | N 叉少一层嵌套；二叉让插入/删除变成局部操作，但深树会拉长路径 |
| tab 存放 | `QList<QPointer<QWidget>>`，仅当前页有 parent | `Vec<Tab>` 内联在叶子里 | Qt 的「单页挂载」省内存但引入悬空 parent 语义；egui 简单但树与数据耦合 |
| 空节点 | 不存在（区域自毁、splitter 折叠） | `Node::Empty` 显式占位 | egui 需要额外的清理与裁剪逻辑 |
| 节点标识 | QWidget 指针 / `objectName` | `NodeIndex` = 堆路径位置 | 后者在搬移后失效（`balance` 里的 `nodes.swap`，`tree/mod.rs:881-885`） |
| 生命周期 | QObject 父子 + `deleteLater` | 纯值语义，Drop 即释放 | Rust 侧天然倾斜到值语义 |

取舍的根因在 UI 范式：Qt 的布局是「把 widget 摆进容器，布局系统算几何」，所以树必须等于父子关系；egui 是立即模式，每帧重算，所以必须有一份与帧无关的持久结构，否则状态会丢。

### 1.4 对 Rust 实现的影响

可以照抄的是显式树，必须重设计的是**节点标识**。

- **不要抄堆式索引。** `NodeIndex` 是位置而非身份：`balance()` 用 `nodes.swap(...)` 把子树换位（`egui_dock/src/dock_state/tree/mod.rs:880-885`），换位后任何保存下来的索引都指向别的节点；而且完全二叉树会把 `Vec` 撑到 `2^depth`，深树稀疏。Rust 实现应该用 arena + 稳定 id（带 generation 的槽位），父指针显式存一份。
- **不要把 tab 值内联进节点。** 内联会逼着渲染层在遍历树的同时可变借用某个 tab（`TabViewer` 的签名就是 `&mut Self::Tab`，`egui_dock/src/widgets/tab_viewer.rs:21`），树与数据的借用就耦合在一起。把「结构」和「TabStore」拆成两个 arena，是这一条最直接的解法。
- **空节点的两种策略**：Qt 让空区域立即消失，egui 保留 `Node::Empty` 占位。Rust 侧建议「叶空即折叠」，不留 `Empty`，可以少一个状态分支和一堆清理代码。
- **不变式要有校验函数**：Qt 靠流程隐式维持、egui 靠零散 `assert!`，两边都没有全树校验。Rust 应在每次结构性提交后跑一次 `debug_assert!(tree.validate())`（父指针一致、split 孩子 ≥2、`Σfraction≈1`、叶非空、`active < tabs.len()`）。

## 二、拖拽与停靠判定

### 2.1 Qt-ADS 怎么做

拖拽有明确的四态枚举，而不是布尔量：`DraggingInactive`、`DraggingMousePressed`、`DraggingTab`、`DraggingFloatingWidget`（`Qt-Advanced-Docking-System/src/ads_globals.h:119-125`）。鼠标按下只记账不起浮：记录全局起点并进入 `DraggingMousePressed`（`Qt-Advanced-Docking-System/src/DockWidgetTab.cpp:447-461`）。

起浮阈值是**两条件或**：竖直位移 ≥ `1.5 × QApplication::startDragDistance()`，或者指针横向离开 tab 条（`Qt-Advanced-Docking-System/src/DockWidgetTab.cpp:554-558`）；后者让「横向甩出」立即生效，不需要先竖着拖够距离。阈值定义在 `CDockManager::startDragDistance()`（`Qt-Advanced-Docking-System/src/DockManager.cpp:1361-1364`）。tab 重排是另一套、更低的阈值：同区打开数 >1 且曼哈顿距离 ≥ 1× 系统值时进入 `DraggingTab`（`Qt-Advanced-Docking-System/src/DockWidgetTab.cpp:575-584`）。于是「单 tab 区域永远只能整体浮起」是结构性结果，不是特判。

拖的粒度为：区域里有多个 widget 时只拖当前一个，只有一个时拖整个 area（`Qt-Advanced-Docking-System/src/DockWidgetTab.cpp:343-358`）。

命中测试是**两套 overlay 叠加**，不是一次算术：`CDockOverlay` 有 `ModeDockAreaOverlay` 与 `ModeContainerOverlay` 两种模式（`Qt-Advanced-Docking-System/src/DockOverlay.h:54-58`）。区域级 overlay 给出「该区域的上/右/下/左/中」五区，容器级 overlay 给出外圈停靠；判定顺序是「先问十字，再问容器四周的自动隐藏边条，最后看是否落在标题栏上以判定 center」（`Qt-Advanced-Docking-System/src/DockOverlay.cpp:504-572`）。十字本身不是算出来的，而是 5 个真实指示按钮做几何包含测试（`Qt-Advanced-Docking-System/src/DockOverlay.cpp:1003-1019`），这 5 个按钮摆在一个 5×5 的 `QGridLayout` 里，靠 stretch 因子把中间 3×3 压到中心（`Qt-Advanced-Docking-System/src/DockOverlay.cpp:961-990`）。

预览矩形的尺寸模型与常见实现不同：**区域级取目标矩形的 1/2 边带，容器级取 1/3**，中心区直接用整矩形（`Qt-Advanced-Docking-System/src/DockOverlay.cpp:723-732`）。绘制时用调色板 Highlight 色加 alpha=64 的填充（`Qt-Advanced-Docking-System/src/DockOverlay.cpp:740-752`）。

允许区随场景收敛：可见区域 >1 时容器只允许外圈，等于 1 时容器退化为只允许 center、区域 overlay 直接禁用；若区域 overlay 判 center 而容器也给出了有效区，则作废区域结论（`Qt-Advanced-Docking-System/src/FloatingDragPreview.cpp:206-237`）。

提交时机在鼠标释放：拖拽期间真实 widget 一次都没被移动，只有一个 `CFloatingDragPreview` 子窗口跟随；开启 `DragPreviewIsDynamic` 时，落点有效就隐藏预览、让指示矩形表达结果（`Qt-Advanced-Docking-System/src/FloatingDragPreview.cpp:264-267`）。释放时 `finishDragging()` 重新读一次两个 overlay 的可见投放区，然后三分支：无有效区 → 建真浮窗；有区域区 → `dropWidget`；只有容器区 → `dropWidget`（`Qt-Advanced-Docking-System/src/FloatingDragPreview.cpp:490-521`）。真正改树发生在 `dropWidget`（`Qt-Advanced-Docking-System/src/DockContainerWidget.cpp:1994` 起）。

### 2.2 egui_dock 怎么做

egui_dock 没有独立对象，拖拽数据靠 egui 的临时内存跨帧传递：`DragData { src, rect }` 与 `HoverData { rect, dst, tab }`（`egui_dock/src/widgets/dock_area/drag_and_drop.rs:14-31`）。每帧先把上一帧写入的 `drag_data`/`hover_data` 取出合成状态（`egui_dock/src/widgets/dock_area/show/mod.rs:36-46`）。

起点判定用 egui 的 `Sense::click_and_drag()` 加一条自定义阈值，阈值是**硬编码且不对称的 30px 横向 / 6px 纵向**，不可配置（`egui_dock/src/widgets/dock_area/show/leaf.rs:1016-1027`）。同一个 delta 被用来平移被拖 tab 的绘制，tab 画在 Tooltip 层，所以拖拽期间它浮在所有面板之上。

悬停命中的做法值得注意：用 `rect.contains(pointer)` 而不是 `response.hovered()`，因为被拖的 tab 会遮挡下层响应（`egui_dock/src/widgets/dock_area/show/leaf.rs:1487-1508`）。

区域模型有两套，默认是**实体按钮**：5 个按钮（中心 + 上右下左），边长取 `rect/3` 与 `max_button_size` 的较小值（`egui_dock/src/widgets/dock_area/drag_and_drop.rs:191-235`）；落在 tab 标题栏上时强制回落到几何区域模式。几何模式把指针归一化到 `(-0.5,-0.5)..(0.5,0.5)`，用两个同心正方形判定：中心 25% → `Append`，其外 50% → `Window`（不允许出窗时退化为 `Append`），再往外按 `(x-y, -x-y)` 的符号分到四个对角象限 → `Split`（`egui_dock/src/widgets/dock_area/drag_and_drop.rs:294-342`）。默认覆盖率为 `center_drop_coverage: 0.25`、`window_drop_coverage: 0.5`（`egui_dock/src/style.rs:581-583`）。

「拖出成浮窗」不是几何上的「窗口外」检测，而是目标解析的一种结果：`windows_allowed.then(|| TabDestination::Window(rect))`（`egui_dock/src/widgets/dock_area/drag_and_drop.rs:348-349`）。提交只在释放时发生：`primary_released && Some(destination)` 才调 `move_tab`，无论如何释放后都 `reset_drag()`（`egui_dock/src/widgets/dock_area/show/mod.rs:47-73`）。`move_tab` 按目的地四选一：`Window → detach_tab`、`Node → split/insert/append`、`EmptySurface → 建树`（`egui_dock/src/dock_state/mod.rs:301-325`）。

### 2.3 差异与取舍

| 维度 | Qt-ADS | egui_dock |
|---|---|---|
| 状态载体 | 4 值枚举字段 + 预览对象 | egui 临时内存里的 `DragData`/`HoverData` |
| 阈值 | 1.5×系统值（竖直）或横向离条；重排另用 1×曼哈顿 | 硬编码 30px 横 / 6px 纵 |
| 区域模型 | 两层 overlay；边带 1/2（区域）或 1/3（容器）；十字为 5 个实体按钮 | 同心方 25%/50% + 对角四象限；默认 5 个实体按钮 |
| 预览 | 独立 `CFloatingDragPreview` 顶层窗口 | 无对象，原 tab 平移绘制 + 图层矩形 |
| 提交 | 释放 → `finishDragging` → `dropWidget`（真 reparent） | 释放 → `move_tab`（改树） |
| 可配置性 | 阈值/边带由 flag 与常量固定 | 覆盖率与按钮尺寸进 `Style`，阈值仍是常量 |

Qt 的模型适合「拖拽是一个有生命周期的对象」，代价是预览窗、真窗、目标容器三套坐标要互相对齐；egui 的模型适合「拖拽是每帧重算的纯函数」，代价是每个判定点都得自己拿指针位置和矩形算，且阈值散落在渲染代码里。

### 2.4 对 Rust 实现的影响

- **采用 egui 的纯函数命中测试 + Qt 的显式状态机**：`hit_test(point, &tree, &layout) -> Option<DropTarget>` 不碰任何渲染状态，`DragState` 只管「现在处于哪个阶段」。两者的结合点是一个 `DropTarget` 枚举：`Center { leaf }`、`Edge { leaf, side }`、`SplitOf { split, index }`、`Float { pos }`、`External`。
- **阈值必须进配置**：egui_dock 把 30/6 写死在 `leaf.rs:1019`，Qt 用系统值放大 1.5。Rust 侧应把「起拖阈值」和「出窗阈值」分开，并允许按 DPI 缩放（逻辑点，不是设备像素）。
- **判定顺序要固定**：先判「是否在现有 split 的缝上」（对应 Qt 的容器 overlay），再判「区域四边/中心」（对应区域 overlay），最后才是「出窗」。否则会出现在边缘既想拆分又想出窗的抖动。egui 的 `LockState` + 0.3s 迟滞（`egui_dock/src/widgets/dock_area/drag_and_drop.rs:398-405`）正是为这类抖动准备的，Rust 侧值得保留。
- **预览不要做成对象**：Qt 因为要跟随光标才需要一个顶层窗口；Rust 侧若用 egui 之类立即模式后端，预览就是一个图层里的矩形和文字，`Committing` 状态下统一落地即可。

## 三、分割条交互

### 3.1 Qt-ADS 怎么做

Qt-ADS 没有分割条数据模型，**splitter 就是结构本身**：`CDockSplitter` 只是 `QSplitter` 的薄封装（`Qt-Advanced-Docking-System/src/DockSplitter.h:44`），除了构造时的 `setProperty("ads-splitter", true)` 与 `setChildrenCollapsible(false)`（`Qt-Advanced-Docking-System/src/DockSplitter.cpp:55-56`），只额外提供 `hasVisibleContent` / `firstWidget` / `lastWidget` / `isResizingWithContainer` 四个查询（`Qt-Advanced-Docking-System/src/DockSplitter.h:63-78`）。注意带 `orientation` 的构造函数并没有设这两项，靠工厂函数补齐（`Qt-Advanced-Docking-System/src/DockContainerWidget.cpp:350-356`）。

尺寸是**像素整数**，没有比例字段：保存时把 `QSplitter::sizes()` 逐个写进 `<Sizes>`（`Qt-Advanced-Docking-System/src/DockContainerWidget.cpp:1047-1052`），恢复时只校验个数是否等于子节点数，然后 `setSizes`（`Qt-Advanced-Docking-System/src/DockContainerWidget.cpp:1169-1184`）。总和与当前窗口不一致时，缩放由 `QSplitter::setSizes` 内部完成——这部分在 Qt 源码里，本仓库看不到，标**未确认**。

最小尺寸的传递链是「内容 → 区域 → splitter」：`CDockWidget::minimumSizeHint()` 按模式返回 60×40 或内容 hint（`Qt-Advanced-Docking-System/src/DockWidget.cpp:1117-1132`），区域把各 tab 的 hint 取逐项最大并缓存（`Qt-Advanced-Docking-System/src/DockAreaWidget.cpp:408-417`），`CDockAreaWidget::minimumSizeHint()` 再叠加标题栏与底部 tab 条的高度（`Qt-Advanced-Docking-System/src/DockAreaWidget.cpp:1577-1588`）。夹取本身不在 ADS 里，而是由 `QSplitter` 依据子 widget 的 `minimumSizeHint` 执行；配合 `setChildrenCollapsible(false)`，子项不会被拖到 0。

实时重排由 `OpaqueSplitterResize` 开关控制：为真时几何实时变化，为假时由 Qt 画 rubber band（`Qt-Advanced-Docking-System/src/DockContainerWidget.cpp:352-353`，标志定义 `Qt-Advanced-Docking-System/src/DockManager.h:207`）。插入时的均分只在 `EqualSplitOnInsertion` 打开时发生，算法是「前 n−1 个均分，最后一个拿剩余比例」（`Qt-Advanced-Docking-System/src/DockContainerWidget.cpp:362-374`，调用点 `1459-1462`）。

**双击分割条在 Qt-ADS 里没有行为**：`CDockSplitter` 没有实现 `mouseDoubleClickEvent`。仓库里其余双击处理分布在标题栏（`Qt-Advanced-Docking-System/src/DockAreaTitleBar.cpp:817`）、tab（`Qt-Advanced-Docking-System/src/DockWidgetTab.cpp:770`）、省略标签（`Qt-Advanced-Docking-System/src/ElidingLabel.cpp:144`）与 Linux 浮动标题栏（`Qt-Advanced-Docking-System/src/linux/FloatingWidgetTitleBar.cpp:266`），语义都不是「复位分割比例」。

### 3.2 egui_dock 怎么做

egui_dock 存比例：每个 split 节点只有 `fraction: f32`，语义是「第一个（上/左）孩子所占比例」（`egui_dock/src/dock_state/tree/node/split.rs:10-22`）。程序化分裂时断言 `0..=1`，越界直接 panic（`egui_dock/src/dock_state/tree/node/mod.rs:144`），不做夹取。

几何每帧重算：中点 = `rect.min + dim_size * fraction`，分隔条以中点为中心占用 `separator.width`，两侧子矩形取父矩形与边界的交（`egui_dock/src/widgets/dock_area/show/mod.rs:431-455`）。所以 fraction 不含分隔条宽度，但像素上分隔条是占位的——这决定了「比例之和为 1」与「像素之和等于父宽」不能同时成立，必须二选一。

拖动是**增量式**而不是绝对映射：每帧把 `response.drag_delta()` 除以父方向尺寸累加到 fraction 上，并夹到 `[extra/range, 1 - extra/range]`（`egui_dock/src/widgets/dock_area/show/separator.rs:170-180`）。`extra` 默认 175 逻辑点（`egui_dock/src/style.rs:479`），含义是「每侧至少留 175 点」，**不是**各叶自己的最小尺寸——它不看 tab 栏高度，也不看内容 hint。当父尺寸 `range < 350` 时上下界会交叉并被交换成 `[0,1]`，夹取实际失效（由 `separator.rs:176-178` 的 `min.min(max), max.max(min)` 推出，未运行验证）。

双击复位是有的，且很简单：`if response.double_clicked() { split.fraction = 0.5; }`（`egui_dock/src/widgets/dock_area/show/separator.rs:281-283`）；双击 junction 会对所有成员做同样复位。窗口 resize 时**不重新夹取**：`compute_rect_sizes` 全程没有 clamp，窗口缩小时子区域可以变得极小。

### 3.3 差异与取舍

| 维度 | Qt-ADS | egui_dock |
|---|---|---|
| 尺寸表示 | 像素整数（QSplitter 几何） | `fraction: f32` ∈ [0,1] |
| 持久化 | `<Sizes>` 像素列表 | serde 直接存 fraction（连 `rect` 一起，但每帧重算） |
| 最小尺寸 | 内容 hint → 区域汇总 → QSplitter 强制执行 | 无逐叶最小，只有 `extra` 常数 |
| 夹取时机 | 每次布局与拖动 | 只在拖动/键盘/无障碍操作时 |
| 实时重排 | QSplitter；opaque 可配 | 立即模式，每帧生效 |
| 双击 | 无 | `fraction = 0.5` |
| 退化 | 单子 splitter 被替换、空 splitter 隐藏 | 小尺寸下夹取失效，可拖到接近 0 |

两种存储各有硬伤：像素尺寸在窗口缩放后需要重新分配（Qt 靠 `QSplitter` 的 stretch 处理），且跨 DPI 会失真；比例在「分隔条本身占像素」时永远对不齐，且反复夹取会产生漂移。

### 3.4 对 Rust 实现的影响

- **存比例，但只存 n−1 个自由度**：`fractions[i]` 表示前 i+1 个孩子的累计边界，最后一个由 `1 - Σ` 推出。这样归一化是恒等式，不会漂移。
- **最小尺寸要单独求解**：egui 的 `extra` 是常数近似，Qt 的真 hint 又依赖内容。Rust 侧的可行做法是给 `TabViewer` 一个可选的 `min_size(&Tab) -> Vec2`，然后两遍求解：先自底向上算每个节点的 `min_size`，再自顶向下分配；不可满足时显式选策略（溢出裁剪 / 等比压缩 / 折叠）。
- **分隔条像素要参与分配**：先扣掉 `(n-1) × separator`，再按比例分剩余，否则「比例和=1」与「像素和=父宽」必然冲突。
- **双击语义按需选**：Qt 无、egui 复位 0.5。Rust 侧建议复位 0.5 但可配置为「折叠到 min」，因为对深度嵌套的布局，复位 0.5 会连带把所有祖先的比例打乱。

## 四、浮动窗口

### 4.1 Qt-ADS 怎么做

浮动窗口是一个**真正的顶层 QWidget，内部装着一个与主窗口同构的容器**。`CFloatingDockContainer` 的空构造里创建 `CDockContainerWidget(DockManager, this)` 并把自己注册到管理器（`Qt-Advanced-Docking-System/src/FloatingDockContainer.cpp:635`、`728`）；非 Linux 平台设 `Qt::Window | Qt::WindowMaximizeButtonHint | Qt::WindowCloseButtonHint`（`Qt-Advanced-Docking-System/src/FloatingDockContainer.cpp:699-705`），Linux 自定义标题栏时换成 `Qt::FramelessWindowHint` 组合（`681-695`）。非 Wayland 时父对象是 `CDockManager`，Wayland 下刻意传 `nullptr`（`630-631`），窗口标志让它成为顶层窗口。

所有权不在 QObject 树里，而在管理器的显式列表：`DockManager::FloatingWidgets`，`removeFloatingWidget` 用 `Q_ASSERT(removed == 1)` 强校验（`Qt-Advanced-Docking-System/src/DockManager.cpp:801-814`）；管理器析构时先 `deleteContent()` 再 `delete`（`Qt-Advanced-Docking-System/src/DockManager.cpp:637-642`）。容器自己的析构只做注销，**不删内容**（`Qt-Advanced-Docking-System/src/FloatingDockContainer.cpp:762`）。

停靠回主窗口的关键在于「摘而不删」：鼠标释放命中 overlay 后先把浮窗几何改成高亮区大小，再 `dropFloatingWidget`（`Qt-Advanced-Docking-System/src/FloatingDockContainer.cpp:519-549`）；目标容器通过 `QSplitter::insertWidget` 把内容隐式 reparent 过去（`Qt-Advanced-Docking-System/src/DockContainerWidget.cpp:500-519`），随后 `finishDropOperation()` 做收尾：`hide()`、`removeAllDockAreas()`（只摘不删，防止析构连带删掉已迁走的区域）、`deleteLater()`、注销管理器（`Qt-Advanced-Docking-System/src/FloatingDockContainer.cpp:1221-1241`）。

z-order 是自维护的：每个浮窗有单调递增的 `zOrderIndex`，来源是文件级静态计数器（`Qt-Advanced-Docking-System/src/FloatingDockContainer.cpp:366-374`），命中测试用 `isInFrontOf` 比较（`Qt-Advanced-Docking-System/src/DockContainerWidget.cpp:1610-1613`）。Linux 上用 `eventFilter` 模拟 `Qt::Tool` 的置顶语义（`Qt-Advanced-Docking-System/src/DockManager.cpp:696-737`），Windows 侧没有置顶，改为把原生标题栏拖动接入拖放状态机（`FloatingDockContainer.cpp:882-926`）。

最大化/最小化：自定义标题栏按钮在 `showNormal()`/`showMaximized()` 间切换（`Qt-Advanced-Docking-System/src/FloatingDockContainer.cpp:1611-1621`），主窗口最小化会同步到所有浮窗（`Qt-Advanced-Docking-System/src/DockManager.cpp:741-763`），从最小化恢复时若旧状态是最大化则重新 `showMaximized()`（`FloatingDockContainer.cpp:840-856`）。

关闭不等于销毁：`closeEvent` 先 `ignore()`，再对每个打开的 widget 逐个 `toggleView(false)` 或走 `closeDockWidgetInternal()`，最后 `hide()`（`Qt-Advanced-Docking-System/src/FloatingDockContainer.cpp:934-985`）。重新打开该 widget 会复用原来的隐藏浮窗（`Qt-Advanced-Docking-System/src/DockWidget.cpp:203-209`）；只有 `DockWidgetDeleteOnClose` 才真正删内容（`DockWidget.cpp:1203-1225`）。

层边界很清楚：`CFloatingDockContainer` 负责平台窗口（标志、几何、激活、标题），`CDockContainerWidget` 负责 UI 树（splitter、区域、序列化），两者平级注册进管理器、统一参与命中测试（`Qt-Advanced-Docking-System/src/DockContainerWidget.cpp:1488-1521`），`isFloating()` 靠向上找父级浮窗判定（`DockContainerWidget.cpp:2330-2333`）。

### 4.2 egui_dock 怎么做

egui_dock 的浮动窗口**不是系统窗口**，只是主 viewport 里的一个 `egui::Window`：`title_bar(false)`、`constrain_to(bounds)`、空标题（`egui_dock/src/widgets/dock_area/show/window_surface.rs:128-131`），bounds 默认取 `ui.ctx().content_rect()`，可由 `DockArea::window_bounds()` 覆盖（`egui_dock/src/widgets/dock_area/mod.rs:187-192`）。全仓库没有 `show_viewport`/`ViewportId` 的使用，因此不是多视口。

每窗状态在 `WindowState`：`screen_rect`、`dragged`、`next_position`、`next_size`、`expanded_height`、`new`、`minimized`（`egui_dock/src/dock_state/window_state.rs:12-34`）。`set_position`/`set_size` 写的是「下一帧生效」的一次性命令（`window_state.rs:57-66`），窗口 Id 由 surface 索引派生（`window_surface.rs:22`）。值得注意：`screen_rect` 与 `dragged` 在本版本从未被写入，只是残留字段——用户拖动后的真实位置只存在 egui 自己的窗口记忆里，这一点标**未确认**（是否由下游示例回写，本仓库无证据）。

关闭入口不在标题栏：`let open = true;` 是硬编码常量，`!open` 分支是死代码，`show_window_close_buttons()` 也已废弃（`egui_dock/src/widgets/dock_area/show/window_surface.rs:24`、`127-129`；`egui_dock/src/widgets/dock_area/mod.rs:195-202`）。真正的关窗在叶子 tab 栏的「关闭全部」或右键菜单，push `TabRemoval::Window`（`egui_dock/src/widgets/dock_area/show/leaf.rs:757-790`）；执行前对窗口内每个 tab 询问 `is_closeable` + `on_close`，**全部允许**才 `remove_surface`（`egui_dock/src/widgets/dock_area/show/mod.rs:132-146`），这就是它的「救援钩子」。`remove_surface` 禁止删 main，非末尾槽位置为 `Surface::Empty` 作墓碑并复用（`egui_dock/src/dock_state/mod.rs:216-227`）。

z-order 由绘制顺序决定，即 surface 在 `Vec` 里的槽位顺序（`egui_dock/src/dock_state/surface_index.rs:20-28`、`egui_dock/src/dock_state/mod.rs:202-209`）；焦点 `focused_surface` 只影响逻辑焦点，**不改变**绘制顺序（`egui_dock/src/dock_state/mod.rs:289-296`）。所以「点击置顶」这件事它自己没实现，是否由 egui `Window` 内部行为兜底，标**未确认**。

最小化是自绘的：`minimized` 时把窗口压到 tab 条高度并禁用纵向 resize（`egui_dock/src/widgets/dock_area/show/window_surface.rs:85-107`），`window_toggle_minimized()` 记录 `expanded_height` 供还原（`window_surface.rs:276-307`）。没有最大化。

内容「归位」不存在：关窗不会把内容送回主 surface，回主窗只能靠拖拽（`move_tab` 到另一个树，源 surface 空了顺带 `remove_surface`，`egui_dock/src/dock_state/mod.rs:300-339`）。

### 4.3 差异与取舍

| 维度 | Qt-ADS | egui_dock |
|---|---|---|
| 本质 | 顶层 QWidget，内含与主窗同构的容器 | 同 viewport 内的 `egui::Window` |
| 平台层 | 有：窗口标志、`saveGeometry`、原生拖动消息 | 无：位置尺寸是 egui 的点坐标 |
| 每窗状态 | QWidget 状态 + 自维护 `zOrderIndex` | `WindowState` 的 next_position/next_size/minimized |
| 关窗语义 | 隐藏不销毁，重开复用；`DeleteOnClose` 才删 | 逐 tab 同意后 `remove_surface`；内容不回流 |
| 置顶 | 显式 z-order 比较 + Linux 置顶模拟 | 依赖绘制顺序与 egui 内部行为 |
| 最大化 | 原生 `showMaximized` | 无（只有自绘最小化） |

Qt 的模型是「窗口是容器，容器还是那套布局」，所以停靠只是 reparent；代价是跨平台窗口语义（Wayland、焦点、置顶）要用补丁堆出来。egui 的模型是「窗口只是一个矩形」，所以实现极轻；代价是没有真正的系统窗口，溢出到屏幕外、与其它应用交互都做不到。

### 4.4 对 Rust 实现的影响

- **必须显式分出平台层**，这正是 Qt 的 `FloatingDockContainer` 与 `CDockContainerWidget` 的拆分。Rust 侧建议 `docking-core` 里只有 `SurfaceId` 与窗口状态（位置、尺寸、最小化、焦点），真正建窗/销毁交给 `docking-platform`，渲染层只读状态。这样同一套树既能跑单视口（egui），也能跑 egui 多窗口（内置 multi-viewport，独立系统窗口由 winit/eframe 承载）。
- **「关闭」与「销毁」要分开**：Qt 的经验是关窗只隐藏、内容还能回来；egui 的经验是关窗即删 surface。Rust 侧建议由策略枚举决定（Hide / Detach / Delete），默认 Hide——用户误关一个浮窗就丢布局是最差体验。
- **z-order 要用显式序号**：不要依赖绘制顺序，否则焦点变化和层序变化会纠缠在一起。Qt 的 `zOrderIndex` 单调递增 + `isInFrontOf` 是可直接照搬的做法。
- **停靠回来的顺序很关键**：先提交结构（把 tab 迁到目标树），再销毁窗口。Qt 的 `removeAllDockAreas()`「只摘不删」正是为了避免析构函数把已经迁走的内容一起带走——这在 Rust 里等价于「先 `mem::take` 内容，再 drop 容器外壳」。

## 五、布局序列化

### 5.1 Qt-ADS 怎么做

格式是 XML 树，默认再压缩。根元素 `QtAdvancedDockingSystem` 带 `Version`、`UserVersion`、`Containers`、`CentralWidget`、`FocusedDockWidget` 五个属性，随后逐个 `<Container>`（`Qt-Advanced-Docking-System/src/DockManager.cpp:882-897`）；`saveState` 末尾按 `XmlCompressionEnabled` 决定是否 `qCompress(xmldata, 9)`（`Qt-Advanced-Docking-System/src/DockManager.cpp:902-903`），恢复时用首字节判断明文还是压缩（`479`）。

每层的字段如下：

| 元素 | 字段 | 证据 |
|---|---|---|
| `Container` | `Floating`，浮动时先写 `<Geometry>`（`saveGeometry()` 的 hex） | `DockContainerWidget.cpp:2073-2083` |
| `Splitter` | `Orientation`（`\|` 水平 / `-` 垂直）、`Count`，递归子节点后写 `<Sizes>`（像素） | `DockContainerWidget.cpp:1037-1052` |
| `Area` | `Tabs` 数量、`Current` 名字；非默认才写 `AllowedAreas`/`Flags`（十六进制） | `DockAreaWidget.cpp:1064-1078` |
| `Widget` | `Name`、`Closed` | `DockWidget.cpp:859-862` |

版本模型有两层：内部 `eStateFileVersion`（`InitialVersion=0`、`Version1=1`、`CurrentVersion=Version1`，`Qt-Advanced-Docking-System/src/DockManager.cpp:93-98`）与调用者传入并写入 `UserVersion` 的应用版本。读取时先拒绝空数据与错误根名，再拒绝无法解析或**大于** `CurrentVersion` 的版本（`DockManager.cpp:285-301`），`UserVersion` 存在时必须与调用者传入值完全相等（`307-314`）。整个仓库里唯一的迁移是 v0 的分割条方向取反（`Qt-Advanced-Docking-System/src/DockContainerWidget.cpp:1097-1103`）。

恢复有「预检 + 正式」两阶段：`checkFormat` 先做一次 `RestoreTesting` 试运行（`Qt-Advanced-Docking-System/src/DockManager.cpp:273-276`、`479-484`），试运行不创建控件；正式阶段任一容器失败即 `break` 返回 false（`353-357`）。因此**结构类错误会在修改前被拦住，但正式阶段中途失败不会回滚已经替换的根 splitter**（`DockContainerWidget.cpp:2142-2151`），可能留下部分应用的状态——这是从控制流推断，未实测。另有重入保护：恢复期间再次调用直接返回 false（`DockManager.cpp:912-915`）。

保存范围与不保存范围同样重要：存结构、尺寸、当前 tab、`Closed`、浮窗几何、自动隐藏侧栏；**不存**标题、图标、tooltip、features、tab 滚动位置、主窗口几何、DPI。widget 的主键是 `objectName`，而它默认取标题（`Qt-Advanced-Docking-System/src/DockWidget.cpp:386`），所以「改名即失效、重名即冲突」。状态里存在但程序里没有的名字被静默忽略（`DockAreaWidget.cpp:1144-1148`）；程序里有但状态里没有的 widget 会被标 dirty 并隐藏，而不是销毁（`DockManager.cpp:393-402`）。

DPI 完全没有处理：splitter 尺寸是原始像素，浮窗几何交给 Qt 的 `saveGeometry`/`restoreGeometry`，ADS 层没有 `devicePixelRatio` 逻辑。跨屏/换 DPI 的表现依赖 Qt（**未确认**其内部缩放规则）。

### 5.2 egui_dock 怎么做

egui_dock 走 serde，没有自己的格式：`serde` 是可选 feature（`egui_dock/Cargo.toml:15-19`），整个 `DockState` 派生 `Serialize/Deserialize`，字段是 `surfaces: Vec<Surface<Tab>>` 与 `focused_surface`，只有 `translations` 用 `#[serde(skip)]`（`egui_dock/src/dock_state/mod.rs:43-52`）。往下每一层都派生：`Surface` 枚举（`surface.rs:10-21`）、`Tree`（`tree/mod.rs:125-138`）、`Node`（`node/mod.rs:11-25`）、`LeafNode`（`leaf.rs:8-35`）、`SplitNode`（`split.rs:4-22`）、`WindowState`（`window_state.rs:6-34`）。

它的保存内容比 Qt 多，也比 Qt「脏」：叶子的 `rect`、`viewport`、`scroll`、`collapsed`，split 的 `rect`、`fully_collapsed` 都被序列化——但这些几何每帧都会重算（`egui_dock/src/widgets/dock_area/show/mod.rs:345`），存下来只是噪音，还会把上一帧的窗口尺寸带进下一份存档。

后果是没有版本、没有校验、没有迁移。`DockState` 本身没有 struct 级的 `serde(default)`（只有 `Tree`/`LeafNode`/`SplitNode`/`WindowState` 有），所以给 `DockState` 加字段会让旧存档直接反序列化失败；`Surface` 是无标签枚举，增删变体会破坏旧数据。反序列化出的 `active` 越界不会被检查，后续索引可能 panic（`egui_dock/src/dock_state/mod.rs:58-64`）。官方示例的做法是 `serde_json::from_str(...).ok()`，失败就回退默认布局（`egui_dock/examples/save_load_dock_state.rs:48-59`、`65-66`）。

有一个具体的 serde 坑值得记下来：`WindowState::screen_rect` 特意做成 `Option<Rect>` 而不是直接用 `Rect::NOTHING`，因为 `Rect::NOTHING` 含 `f32::INFINITY`，在 JSON 里会变成 `null` 导致反序列化 panic（`egui_dock/src/dock_state/window_state.rs:71-74`）。而 `LeafNode.rect`/`SplitNode.rect` 仍是裸 `Rect`，是否同样会炸，**未确认**（未实测）。

### 5.3 差异与取舍

| 维度 | Qt-ADS | egui_dock |
|---|---|---|
| 格式 | XML + 默认 zlib 压缩；浮窗几何是 Qt 二进制 hex | serde 数据模型，格式由调用者选（示例用 JSON） |
| 版本 | 内部版本 0/1 + 应用 `UserVersion` 精确匹配 | 无版本字段 |
| 迁移 | 仅 v0 分割条方向一处 | 无 |
| 保存范围 | 结构、尺寸、当前 tab、`Closed`、浮窗几何、自动隐藏；不含标题/图标/DPI | 整个 `DockState`，含缓存几何与窗口状态 |
| 失败模式 | 返回 bool；先试运行，正式阶段可能部分应用 | `Result`；无校验，示例回退默认布局 |
| 跨 DPI | 原始像素，交给 Qt | 逻辑点，几何每帧重算 |

Qt 的取舍是「用应用对象名做主键」，好处是不用序列化内容，坏处是改名即断；egui 的取舍是「零成本派生」，好处是几行代码，坏处是格式即内存布局，任何字段改动都破坏兼容。

### 5.4 对 Rust 实现的影响

- **一定要版本信封 + 显式迁移**：顶层 `{ schema: u32, ... }`，每个版本一个 `from_prev`。serde 的 `#[serde(default)]` 只能容忍「新增可选字段」，挡不住枚举变体和必填字段的变化。
- **只存结构，不存缓存几何**：`rect`/`viewport` 属于渲染结果，存了既增加体积又引入跨分辨率错误。真正要存的是树、fraction、active tab、collapsed、窗口位置尺寸、焦点。
- **tab 身份用应用提供的稳定 key**，不要用运行时 id，也不要用标题（Qt 用 `objectName` 即标题，改名就断——这是可复制的教训而不是可复制的设计）。内容由应用在恢复后按 key 重新绑定。
- **校验与降级要写在恢复路径里**：解析成功不等于结构合法。恢复后应跑 `validate()`，并把越界 `active`、未知 tab key、断裂的 fraction 修掉；无法修复时整体回退默认布局，而不是留半棵坏树。
- **DPI 明确约定单位**：存逻辑点，恢复时按当前 `pixels_per_point` 换算，并对超出工作区的位置做夹取。Qt 把这件事交给了 Qt 自己，Rust 没有这层兜底，必须自己定。

## 六、Rust 实现模块划分建议

前五节的结论可以压成一句话：**Qt-ADS 的复杂度在「很多个 QWidget 互相 reparent」，egui_dock 的复杂度在「用一个显式树对抗即时模式的每帧重建」。Rust 实现应该取 egui_dock 的显式树，但把树从「节点里直接装 tab」改成「结构树 + tab 存储分离」，并把所有跨节点操作收敛到 arena + 索引上。**

### 6.1 crate / module 树

```text
docking/                      # workspace
├── docking-core/             # 纯数据与算法，无 UI 依赖，可单元测试、可 serde
│   ├── id.rs                 # NodeId / TabId / SurfaceId（generational index 包装）
│   ├── arena.rs              # 带 generation 的槽位表、空闲链表、稳定 id
│   ├── tree.rs               # Node 枚举、父子索引、结构不变式与变更原语
│   ├── tabs.rs               # TabStore：tab 负载与节点结构的分离存储
│   ├── layout.rs             # 矩形分配：fractions → Rect，分隔条占位
│   ├── min_size.rs           # 自底向上最小尺寸传播 + 自顶向下夹取求解
│   ├── ops/                  # 高层语义操作（全部走事务 + 校验）
│   │   ├── split.rs          # split_leaf / insert_sibling / merge_leaf
│   │   ├── remove.rs         # remove_tab / collapse_empty / reselect
│   │   └── float.rs          # tear_out / dock_back / surface 迁移
│   └── persist.rs            # 带版本信封的 serde 快照与迁移
├── docking-interaction/      # 纯状态机：输入事件进，命令出，不画像素
│   ├── state.rs              # DragState / HoverState / PendingCommit
│   ├── hit_test.rs           # 点位 → DropTarget（中心 / 边缘 / 浮动 / 外部）
│   ├── splitter.rs           # 分割条拖动、像素增量 → 分数、夹取
│   └── commands.rs           # 状态机产出 LayoutCommand，由 core 执行
├── docking-egui/             # egui 适配层：渲染 + 输入翻译 + 窗口
│   ├── adapter.rs            # DockArea 式入口、TabViewer trait、Style
│   ├── render.rs             # 遍历 layout 结果画 tab / 内容 / 分割条
│   ├── overlay.rs            # 拖拽预览指示器（中心 / 四边 / 五宫格）
│   └── window.rs             # 浮动窗口：egui::Window 或 egui 多窗口（独立 viewport 子窗）
└── docking-platform/         # 可选：多 OS 窗口、DPI、z-order（无 egui 依赖）
    ├── viewport.rs           # 平台窗口句柄、屏幕工作区、DPI 比例
    └── focus.rs              # 焦点与 z-order 策略
```

依赖方向严格单向：`core ← interaction ← egui`；`platform` 只被 `egui`/`interaction` 引用；`core` 不认识任何 UI 类型。收益是布局与状态机能脱离窗口做属性测试（随机 split/merge 一万次，断言不变式与尺寸守恒）。

### 6.2 核心数据结构签名草案

```rust
// id.rs —— 全部用 generational index，删除后 id 失效而不是悬垂
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeId { pub(crate) idx: u32, pub(crate) gen: u32 }

// arena.rs —— 纯 owned，没有 Rc<RefCell<>>，没有 unsafe
pub struct Arena<T> { slots: Vec<Slot<T>>, free: Vec<u32>, len: usize }

// tree.rs —— 父指针显式存在节点旁边，而不是藏在子节点里
pub enum Orientation { Horizontal, Vertical }

pub enum Node {
    Split {
        orientation: Orientation,
        children: Vec<NodeId>,      // 不变量：len >= 2
        fractions: Vec<f32>,        // 不变量：len == children.len()，和 == 1.0 ± ε
    },
    Leaf {
        tabs: Vec<TabId>,           // 不变量：非空（空叶子立刻 collapse）
        active: usize,              // 不变量：active < tabs.len()
    },
}

pub struct Tree {
    nodes: Arena<Node>,
    parent: Arena<Option<NodeId>>,  // 与 nodes 同 id 空间，删除时同步
    root: NodeId,
}
```

```rust
// tabs.rs —— 关键差异：Tab 负载不放在 Node 里
pub struct TabStore<T> { tabs: Arena<T>, meta: Arena<TabMeta> }
pub struct TabMeta { pub title: WidgetText, pub closable: bool, pub min_size: Vec2 }

// layout.rs —— 一次自顶向下分配，产出扁平结果供渲染层消费
pub struct LayoutResult { pub rects: Vec<(NodeId, Rect)>, pub separators: Vec<SeparatorRect> }
pub struct SeparatorRect { pub split: NodeId, pub index: usize, pub rect: Rect }

pub fn compute(tree: &Tree, root_rect: Rect, sep: f32) -> LayoutResult;

// interaction/state.rs —— 拖拽状态机与 UI 帧解耦
pub enum DragState {
    Idle,
    Pending { tab: TabId, origin: NodeId, start: Pos2 },   // 未过阈值
    DraggingTab { tab: TabId, from: NodeId, cursor: Pos2, target: Option<DropTarget> },
    DraggingSplit { split: NodeId, index: usize, start: Pos2, base: Vec<f32> },
    DraggingWindow { surface: SurfaceId, grab: Vec2 },
    Committing { target: DropTarget },                      // 本帧末统一执行
}

pub enum DropTarget {
    Center { leaf: NodeId },
    Edge { leaf: NodeId, side: Side },         // 四边，切出 1/2 或 1/3
    SplitOf { split: NodeId, index: usize },   // 插到已有分割的某条缝
    Float { screen_pos: Pos2 },
    External,                                   // 拖出到 OS 桌面/其它进程
}

// persist.rs —— 版本信封 + 快照与运行时类型解耦
#[derive(Serialize, Deserialize)]
pub struct SnapshotV1 {
    pub schema: u32,                 // 当前 = 1
    pub tree: TreeSnapshot,          // 节点用数组 + 索引，不递归序列化
    pub surfaces: Vec<SurfaceSnap>,
    pub windows: Vec<WindowSnap>,    // 位置/尺寸存逻辑点，恢复时按 DPI 缩放
}
```

三种借用策略的取舍，直接对应前面各节的风险：

| 策略 | 能否向上查找 | 删除成本 | 序列化 | 结论 |
|---|---|---|---|---|
| 纯 owned 树（`Box<Node>`） | 不能，除非每层传 parent 引用 | O(n) 搬移 | 递归结构，版本迁移难 | 仅适合一次性布局 |
| `Rc<RefCell<>>` 双向指针 | 能（`Weak` 回指） | O(1) | 需自定义，易循环引用泄漏 | 运行时可变但难测 |
| **arena + index（推荐）** | 能（显式 parent 表） | O(1) + 空洞复用 | 天然是数组，最适合版本化 | 采用 |

`Rc<RefCell<>>` 在 Rust 里最像 QObject 父子树，但它把借用检查推迟到运行时，且与「每帧 `&mut` 借用整棵树」天然冲突：渲染时既要遍历树，又要把 `&mut Tab` 交给用户回调（对应 `egui_dock` 的 `TabViewer::ui(&mut self, ui, tab: &mut Self::Tab)`，`egui_dock/src/widgets/tab_viewer.rs:21`），`RefCell` 会在同一帧内二次借用 panic。arena + index 让「遍历结构」与「可变借用某个 tab」分别落在两张表上，这是整个设计里最重要的一个决定。

### 6.3 一次拖拽的状态机

```text
            PointerDown(tab)                move > DRAG_THRESHOLD
  Idle ───────────────────────► Pending ──────────────────────────► DraggingTab
    ▲                              │                                   │
    │                              │ PointerUp                         │ PointerMove
    │                              ▼                                   ▼
    │                          Idle(激活)                        hit_test → target
    │                                                                  │
    │        Escape / FocusLost                                        │ PointerUp
    └──────────────────────────────────────────────────────────────────┤
                                                                       ▼
                                                                 Committing
                                                                       │ end_of_frame
                                                                       ▼
                                                    core::ops 执行 → validate → Idle
```

| 状态 | 关注事件 | 转移条件 | 副作用 |
|---|---|---|---|
| `Idle` | `PointerDown` on tab | 命中 tab 矩形 | 记录 `Pending`，不改变布局 |
| `Pending` | `PointerMove` / `PointerUp` | 位移 > 阈值（建议 4~6 逻辑点）→ `DraggingTab`；先抬起 → 激活 tab | 过阈值才创建拖拽预览，避免误触 |
| `DraggingTab` | `PointerMove` / `PointerUp` / `Escape` | 每帧重算 `DropTarget`；抬起 → `Committing`；Esc → 取消 | 只更新预览，不动树 |
| `Committing` | 帧末 | 执行一次 `LayoutCommand` | 唯一修改树的位置，便于撤销/日志 |
| `DraggingSplit` | `PointerMove` / `PointerUp` | 增量 → 分数，夹取最小尺寸 | 每帧改 `fractions`，实时重排 |
| `DraggingWindow` | 窗口移动事件 | 落在主窗口客户区内且命中 dock 区域 → `Committing{dock}` | 窗口销毁与内容归位同属一个命令 |

两条纪律来自前五节的两个坑：**（1）预览与提交分离**——Qt 用 `CFloatingDragPreview` 承担「跟随光标但不改树」，egui 则每帧重算、释放才 `move_tab`；Rust 里把「这一帧算出的 target」冻结成 `Committing`，可以避免同一帧内既读又写树。**（2）所有结构修改只发生在 `Committing`**，撤销栈、序列化、`validate()` 都只需挂在一个点上。

### 6.4 建议的实现顺序

1. **静态布局跑起来**：arena + `Tree` + `compute()`，fractions 全等分，只画色块和分隔条。验收：任意手工构造的树都能算出无缝矩形且不越界。
2. **tab 条与激活/关闭**：`TabStore` + `TabViewer` trait + 命中测试。验收：点击切换、关闭后空叶子自动 collapse。
3. **分割条拖动**：像素增量 → 相邻两个 fraction，实时重排 + 最小尺寸夹取。这里会立刻暴露 6.5 的第 1 条风险，越早越好。
4. **主窗口内拖放**：`Pending → DraggingTab → Committing`，中心/四边 `DropTarget`，overlay 绘制。此步完成后产品已可用。
5. **拖出成浮动窗口**：`Surface` 概念 + `DraggingWindow` + dock back；跨窗口命中测试是这一步的全部难度。
6. **持久化**：`SnapshotV1` + 校验 + 失败降级到默认布局。放在结构稳定之后，否则每加一个字段就要改一次 schema。
7. **后置**：最大化/还原、auto-hide、egui 内置 multi-viewport 多窗口、主题系统。这些不影响核心数据结构，可以最后补。

### 6.5 已知风险清单

| 风险 | 具体表现 | 缓解 |
|---|---|---|
| 最小尺寸跨层传播 | 局部夹取后，父层再按比例缩放又把子节点压到最小尺寸以下；嵌套越深越明显 | 两遍求解：先自底向上算 `min_size(node)`，再自顶向下分配；不可满足时显式选策略（溢出裁剪 / 等比压缩 / 折叠） |
| 分数漂移 | 反复 `clamp + renormalize` 后 `fractions` 之和偏离 1，分割条逐帧「爬行」 | 只存 n−1 个自由度（最后一个 = `1 − Σ`），每次编辑后强制归一 |
| 分隔条像素与比例冲突 | 「比例和 = 1」与「像素和 = 父宽」不能同时成立 | 先扣 `(n−1) × sep` 再按比例分配；分隔条宽度进 Style 并按 DPI 缩放 |
| 浮动窗口焦点 | 点浮窗再点主窗，z-order 与键盘焦点分属两个系统（OS 窗口 vs 内部窗口） | 焦点状态集中在 `docking-platform/focus.rs`；dock back 时先提交结构再销毁窗口 |
| 序列化兼容 | 枚举加变体、字段改名后旧存档无法反序列化；tab 负载是应用类型，不能整体写入 | `schema` 版本信封 + 每版一个 `from_prev`；只存稳定 key 与结构；未知字段 `#[serde(default)]` |
| TabId 跨会话不稳定 | arena 的 index 每次启动不同，存档里的 tab 引用失效 | 持久化用应用提供的稳定 key（字符串/Uuid），`TabId` 只在运行时有效 |
| egui Id 冲突 | 用节点索引派生 `Id` 时，删除+复用同一索引会让控件状态串味 | `Id` 用 `(NodeId.idx, NodeId.gen)` 派生，或叠加 surface 前缀 |
| 即时模式下的二次借用 | 遍历树时把 `&mut Tab` 交给用户回调，回调里又想查树 | 结构树与 `TabStore` 分离；回调只拿 `&mut Tab` 与只读 `&Tree` |
| 深树退化 | 二叉树在深度大时递归/遍历开销上升，极端嵌套布局变慢 | 限制最大深度；`compute()` 用显式栈而非递归 |


