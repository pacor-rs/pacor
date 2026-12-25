<p align='center'>
<a href="PROJECT_SOURCES.md">English</a> | <span>中文</span>
</p>

# 项目来源：架构与实施计划

本文是把项目类型变成 pacor 独立维度的实施计划，下一步将加入 Cargo 构建的桌面应用来源。
它描述的是待做工作；不声称当前代码已经具备这些能力。

## 范围

目标是在不复制平台安装包逻辑的前提下，同时打包 Flutter 项目和 Cargo 桌面项目。iced 是
第二类项目的动机示例，而不是这次集成的形状。

**Cargo 来源**覆盖这样的应用：完整构建就是一个普通的 `cargo build`，产物是一个原生可执行
文件加上可选的外部资源。iced、egui/eframe、Slint 和 gpui 都是例子。这个 kind 叫 `cargo`，
不叫 `iced`：没有哪个类型、配置键或报错信息会带框架名。Tauri（`tauri build`）、Dioxus CLI
等自带构建和打包流程的框架不符合这一契约，它们需要自己的来源适配器。

范围内：

- Flutter：Linux、macOS、Windows 和 Android，现有行为不变。
- Cargo：Linux、macOS 和 Windows。Android 在查找任何工具之前就被拒绝。
- 只支持宿主架构，和现在一样；不做交叉编译。
- 为 Cargo 项目配置的可选资源。

范围外：iOS、交叉编译、插件或动态适配器系统、任意命令模板、框架自带的打包器。需要自己 CLI
的框架应当增加新的来源适配器，而不是给这一来源加开关。

## 架构

现在的 `BundleBuilder` 把两件事揉在一起：用框架工具链产生应用，以及把应用变成平台安装包。
它的方法签名直接叫 `use_existing_flutter_build` 和 `flutter_build_path`，四个平台后端都会
从 `pubspec.yaml` 加载 `FlutterProject`，CLI 在构建后还会直接运行 `flutter clean`。沿这些缝隙
加第二种项目类型，会牵动每一层。

新架构拆开两个独立变化的方向：

```text
              pacor-cli
                  │
                  ▼
          pacor-packaging: load → plan → build → package → clean
        ┌─────────┴──────────────┐
        ▼                        ▼
   ProjectSource           TargetPackager
FlutterSource | CargoSource   Linux | macOS | Windows | Android
        │                        │
        └─────── BuiltApp ───────┘
```

- **ProjectSource** 了解项目类型：元数据从哪里来、支持哪些目标、怎样构建一个目标，以及怎样
  恢复或清理来源自己产生的构建状态。
- **TargetPackager** 了解一个平台：格式、校验、签名、打包、产物命名和校验和。它从不执行
  框架的构建命令，也不自己读取 manifest 路径。
- `pacor-packaging` 组合二者。只有这个 crate 同时知道两个注册表。

### 契约

下面的名称是要实现的契约。命名可以在工作包 1 中调整；方向与所有权不能改。

```rust
pub enum ProjectKind { Flutter, Cargo }

pub enum BuildGoal {
    Linux(LinuxPackageFormat),
    MacOS,
    Windows,
    Android(AndroidPackageFormat),
}

pub trait ProjectSource {
    fn kind(&self) -> ProjectKind;
    fn info(&self) -> &ProjectInfo;
    fn targets(&self) -> &'static [Platform];

    fn validate(&self, target: Platform) -> Result<()>;
    fn build(&self, goal: BuildGoal, request: &BuildRequest) -> Result<BuiltApp>;
    fn after_build(&self, target: Platform) -> Result<()>;
    fn clean(&self, target: Option<Platform>) -> Result<()>;
}

pub trait TargetPackager {
    fn plan(&self, source: &dyn ProjectSource, request: &BuildRequest)
        -> Result<Vec<BuildGoal>>;
    fn package(&self, app: &BuiltApp, request: &BuildRequest)
        -> Result<Vec<BuildArtifact>>;
    fn artifact_suffixes(&self) -> &'static [&'static str];
}
```

`BuildGoal` 故意带上安装格式：Flutter 的 Linux 来源会按 AppImage 和 deb 替换路径不同的模板，
所以每种格式都要构建一次。不需要按格式构建的来源可以复用一次构建，但管线不能对此作假设。

`plan` 是纯的：它校验目标配置，并在第一个工具运行前返回全部目标。只有 `package` 会写产物。
`after_build` 和 `clean` 取代目前写死在 CLI 里的框架清理逻辑。

`BuiltApp` 携带 `ProjectInfo`（名称、版本、描述）、目标、主可执行文件的路径、已校验的资源
列表，以及平台相关的 payload：

- Flutter 返回自己准备好的 payload：Linux bundle 目录、macOS 已完成的 `.app`、Windows runner
  目录，或 Android 构建产物。
- Cargo 返回一个可执行文件加资源。它不会被整形成一个像 Flutter 的 bundle，也不会凭空造出
  `lib/` 或 `data/` 目录。

macOS packager 负责把裸可执行文件规范化为 `.app`：它从项目与平台元数据生成 `Info.plist`，
并要求 Cargo 项目配置 `platforms.macos.bundle_identifier`。

## 资源

资源是 Cargo 契约的一部分，不是每种格式事后补做的事。它放在 `[project.cargo]` 下，避免给
Flutter 自己的资源处理赋予第二种含义：

```toml
[project.cargo]
resources = [
  "assets",                                      # assets/... under the resource root
  { source = "data/defaults.json", destination = "config/defaults.json" },
]
```

- `resources` 可选；省略就是空列表。
- `source` 相对项目根目录，可以是文件或目录，目录递归包含。`destination` 可选；省略时使用
  规范化后的 `source` 路径。
- `destination` 是目标平台资源根下的路径，不能是绝对路径，也不能包含 `..`。

| 目标 | 资源根 |
| --- | --- |
| Linux deb 与 AppImage | 包内 `/usr/share/<project-name>/`（AppDir 内为 `usr/share/<project-name>/`） |
| macOS | `<name>.app/Contents/Resources/` |
| Windows | 安装目录，与可执行文件同级 |

同一个 destination 在每个目标下的相对路径相同。每种格式都必须带上全部资源：AppImage、deb、
NSIS、MSI、portable ZIP、DMG 和 `.app.tar.gz` updater archive。哪个格式漏了资源就是 bug。

校验在第一条构建命令前完成：source 必须存在且解析后位于项目根内；逃出项目根的符号链接被
拒绝；destination 必须规范化并保持相对；destination 重复或仅大小写不同都会被拒绝；一个条目
不能与另一个构成父子覆盖；不能覆盖 packager 生成的文件（可执行文件、desktop entry、图标、
`Info.plist`）。复制按 destination 排序，保证归档内容可复现。

## 生命周期与不变量

1. 加载配置并解析出唯一的项目 kind。通过 `pacor-packaging` 里的注册表创建一个来源和一个
   目标 packager。
2. 运行 `source.validate(target)` 和 `packager.plan(source, request)`。二者都要在任何构建
   命令或文件写入之前成功。
3. 对每个目标调用 `source.build(goal, request)`，再调用 `packager.package(&app, request)`。
4. 构建成功后，除非设置了 `--skip-cleanup`，否则运行 `source.after_build`。
5. 来源自己的临时修改（Linux 模板替换）使用 RAII guard，在所有出口（包括出错）都恢复。

其他规则：

- 目标 packager 从不依赖来源 crate，也不对 `ProjectKind` 分支。
- 来源从不写入 `output_dir`，也不决定产物名。
- `BuiltApp` 构造后的所有路径都是绝对路径；可执行文件必须位于来源自己的 payload 根内，来源
  也可以把该根作为带所有权的临时目录返回。
- `pacor clean` 也是委托的。来源只清理自己的构建状态（Flutter 保留现在的 `flutter clean`；
  Cargo 来源不能删除共享的 Cargo `target/` 目录），packager 按声明的后缀清理产物。
- 不支持的 `(kind, target)` 组合在校验阶段失败，早于探测工具或写文件。

## 配置与兼容性

```toml
[project]
kind = "auto"           # auto | flutter | cargo

[build]
mode = "release"        # release | debug | profile
output_dir = "dist"

[project.cargo]
package = "my-app"      # optional; selects a workspace member
binary = "my-app"       # optional; selects a [[bin]] target
features = ["wayland"]  # optional
resources = ["assets"]  # optional
```

- `kind = "auto"` 时，只有项目根目录下的 `pubspec.yaml` 或 `Cargo.toml` 可以决定来源。
  两者同时存在或都不存在都会报错，要求显式 `kind`；不通过依赖检查去猜框架。
- 项目根就是 `pacor.toml` 所在的目录。没有 `--config` 时，pacor 向上寻找 `pacor.toml`，不再
  寻找 `pubspec.yaml`。配置和 pubspec 放在一起的 Flutter 项目不受影响。
- `[build].flutter_build_mode` 保留为 `build.mode` 的 serde alias；
  `--use-existing-flutter-build` 保留为 `--use-existing-build` 的隐藏 alias；
  `PACOR_BUILD_MODE` 名字不变。旧名称会标为弃用，不会删除。
- `BuildMode` 变成通用类型。profile 和 obfuscation 的 Flutter 专属语义移入 Flutter 来源；
  Cargo 来源在校验阶段拒绝 `profile`。
- 针对 `build/` 和 `tmp/` 的 Flutter 专用 `output_dir` 保护规则移入 Flutter 来源。通用规则仍
  然是：路径相对项目根且不能逃出项目。
- `Platform` 仍是四个值，不会出现 `Platform::Cargo`。能力由来源的 `targets()` 表示。
- `pacor check` 和 `pacor clean` 不再出现 Flutter，而是委托给来源和 packager。`pacor android`
  仍是只对 Flutter 有效的便捷命令。
- `pacor init` 能识别两种 manifest；配置模板记录 `[project]` 和 `[project.cargo]` 字段。

## 工作包

每个工作包是一个或几个可评审的 PR，完成后仓库都必须保持绿色。前一个工作包没有达到退出条件
之前，不开始下一个。

### W1 — 固化契约（不改变行为）

- 在 `pacor-core` 添加项目来源契约类型：`ProjectKind`、`ProjectInfo`、`BuildGoal`、
  `BuildRequest`、`Resource`、`BuiltApp`、`ProjectSource` 和 `TargetPackager`。旧的路径仍
  使用 `BundleBuilder` 时先保留它。
- 在 trait 上写明所有权、校验顺序和“来源 crate 不进入 packager”的规则。
- 测承载逻辑的数据类型（goal/format 往返、路径规范化），现有测试保持通过。
- 退出条件：crate 在所有宿主上编译，测试不变，运行时路径没有变化。

### W2 — 抽出 `pacor-source-flutter`

- 新增 workspace crate，并为 Flutter 实现 `ProjectSource`。
- 把 Flutter 专属代码移出通用 crate：`core/project.rs` 中的 `FlutterProject` 与路径计算；
  `core/utils/command` 和 `core/packaging.rs` 中的 `execute_flutter_*` 与 Flutter 构建辅助；
  每个 backend 的 Flutter 模块；Linux `project_templates.rs`；macOS 默认 entitlements；
  Windows runner/CMake/Runner.rc 元数据辅助。
- `FlutterSource::build(goal)` 自己负责按格式修改 Linux 模板并重新构建；`LinuxPackager::plan`
  只为每个启用的格式产出 `BuildGoal::Linux(format)`。
- 平台 packager 迁移期间，用薄适配器把新来源输出转回旧的 `BundleBuilder` 入口；公开 CLI 和
  产物都不变。
- 随代码移动的交互测试断言保持不变。退出条件：完整 Flutter 测试通过，产物逐字节兼容。

### W3 — 把目标 packager 改为消费 `BuiltApp`

- 在 `pacor-core` 定义各目标 payload 类型；Flutter 已准备好的 payload 与通用的可执行文件、
  资源字段保持分离。
- 为每个目标的全部格式增加同一个资源安装步骤，使用上面的资源根和冲突规则。
- 逐个迁移 packager：先 Windows（产物面最小），再 macOS，再 Linux（按格式重建的模板最
  危险），最后 Android（只对 Flutter）。每次迁移都去掉该 backend 中的 Flutter 名称。
- 用新管线的契约替换旧的 `BundleBuilder` 分发以及清理/产物后缀方法。添加不 import 任何来源
  crate 的 payload 级测试。
- 退出条件：所有平台测试用手工构造的 `BuiltApp` 夹具和 Flutter 来源都能通过；
  每个 `pacor-packaging-*` crate 的依赖图里都不包含来源 crate。

### W4 — 项目 kind、配置与 CLI

- 添加 `ProjectKind` 解析和 `[project]` 一节，包括 `auto` 规则和两个 manifest 同时存在的
  报错。
- 添加 `build.mode` 及 `flutter_build_mode` alias；把 Flutter 专用的 `build/` 与 `tmp/`
  输出目录校验移动到 Flutter 来源。
- 添加 `[project.cargo]` 字段和资源规格。所有新键都应在 `deny_unknown_fields` 下，避免拼错
  键后静默变成默认值。
- 默认根目录发现从 `pubspec.yaml` 改为 `pacor.toml`；更新 `init`、`check`、`clean` 和 CLI
  帮助。两个兼容 alias 都保留并有测试。
- 退出条件：旧的 Flutter 配置和命令行原样可用；Cargo 项目加 `--target android` 会在接触
  工具前报出支持的目标；自动识别有歧义时同时指出两个 manifest。

### W5 — 加入 `pacor-source-cargo`

- 接受根 `Cargo.toml`，用 `cargo metadata --no-deps --format-version 1` 解析 package 和
  binary；workspace 或 package 有歧义时使用 `[project.cargo].package` / `.binary`。还没
  消除歧义就列出可选值，不自行选择。
- 为选中 binary 和启用的 feature 运行 `cargo build`。从 Cargo 的 JSON artifact 消息读取
  可执行文件路径，而不是拼 `target/release/<name>`；这样能覆盖 target 目录配置和 workspace。
- `release` 对应 Cargo 的 release profile，`debug` 对默认 dev 构建；暂时拒绝 `profile`。
  除了已有的 `serde_json` 不需要新库依赖；不能引入 C 构建依赖。
- 返回可执行文件与已校验的 `resources`。不创建 bundle 目录。macOS 上由 packager 组装
  `.app`；`Info.plist` 使用 `AppConfig`、`ProjectInfo` 和必需的 bundle identifier。补上
  缺失的平台图标输入：Windows 已经使用安装器图标，macOS 需要可选 `.icns`；Flutter 保留
  来源自己提供的默认值。
- 只有当可执行文件能在不猜测的情况下确定时，`--use-existing-build` 才能跳过构建；做不到
  就明确报不支持，不能退回猜路径。
- `clean` 只删 pacor 的暂存和产物，绝不删除共享的 Cargo target 目录。
- 退出条件：Linux、macOS、Windows 的夹具用 stub Cargo 并断言完整参数向量；资源到达每种
  格式；Android 不可用。

### W6 — 文档与发布证明

- 为 Cargo 来源和资源添加中英双语文档，从两份 README 链接，并更新配置模板和平台文档。
- 只有能力真的构建并运行过之后，才更新 README 的范围和平台状态文字。Cargo 来源只在示例中
  提 iced、egui、Slint 等名字，不承诺框架专属适配器。
- 代码边界迁移后更新 AGENTS.md，让它描述新架构，而不是旧的“平台代码只在 backend”规则。
- 在三个桌面宿主上用至少一个真实 Cargo GUI 样例验证；CI 的要求仍然是基于 stub 的测试。

## 测试

- 现有 Flutter 测试是回归基准：移动代码时不改它断言的路径、参数或产物。
- 来源测试使用夹具 manifest 和 stub 可执行文件，沿用
  `crates/pacor-packaging-android/tests/android_smoke.rs` 的模式，并断言完整参数向量。Cargo
  夹具提供 metadata 和构建 JSON，不需要真实工具链。
- packager 测试直接构造 `BuiltApp`。覆盖不含 Flutter 文件的 Cargo 形状，并证明资源会出现在
  AppImage、deb、NSIS、MSI、portable ZIP、DMG 和 updater archive 中，路径符合文档。
- 资源测试覆盖目录、destination 映射、缺失 source、路径穿越、符号链接逃逸、重复和大小写
  不敏感冲突、父子重叠，以及与生成文件冲突。
- 配置测试覆盖 `auto`（一个 manifest、两个、都没有）、两个兼容 alias，以及 Cargo 拒绝
  `profile`。能力测试覆盖 Cargo 无 Android。
- 代码阶段仍然必须跑 AGENTS.md 的完整提交前检查，包括 release profile 的 lint 和交叉目标
  `cargo check`。

## 风险与应对

| 风险 | 应对 |
| --- | --- |
| Flutter Linux 按格式重建模板不适应干净的 build/pack 拆分 | 整段留在 Flutter 来源里；最后迁移并保留测试 |
| 通用契约泄漏 Flutter 概念 | 目标 payload 显式化；共享字段尽量小；每个 packager 加只有 Cargo 的夹具 |
| Cargo 路径靠猜，在 workspace 或 target-dir 设置下出错 | 用 Cargo metadata 和构建 artifact 消息，绝不手拼路径 |
| 资源逃出包或与生成文件冲突 | 构建前校验；共用一套安装与冲突检查 |
| 重命名破坏已有 Flutter 用户 | 保留 serde/CLI alias，并测试旧配置与命令行 |
| 把 Cargo 来源误当成支持所有 Rust GUI 或 Tauri | 按构建契约命名；文档写清排除项；明确拒绝自带打包器的框架 |
| 裸可执行文件的 macOS bundle 元数据不全 | macOS packager 负责组装；要求 bundle identifier 并测结果 |

## 完成定义

- `[project].kind`、Cargo 来源、资源和管线按上面的边界实现；目标 packager 里没有来源专属
  分支。
- Flutter 打包产出与之前相同的产物和路径，旧配置与 CLI 拼写仍被接受。
- Cargo 构建能在 Linux、macOS、Windows 打包，所有格式都包含声明的全部资源，Android 提前
  拒绝。
- 要求的测试矩阵在没有真实工具链时通过；正式宣称状态前，已在三个桌面宿主上打包过一个真实
  Cargo GUI 样例。
- 两种语言的文档都只描述已经存在的能力。
