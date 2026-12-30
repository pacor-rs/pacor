<p align='center'>
<img src='docs/pacor.avif' width='64' />
<br/>
<a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="License"></a>
<a href="https://www.rust-lang.org/"><img src="https://img.shields.io/badge/rust-2024-orange.svg" alt="Rust"></a>
<br/>
<a href="README.md">English</a> | <span>中文</span>
</p>

# Pacor

用于 Flutter 应用程序与 Cargo 桌面应用程序的跨平台打包工具。

Pacor 读取**一份 `pacor.toml`**（描述所有支持的平台），并把你选择的平台的构建产物打包成安装包：

| 目标平台  | 产物                                                         | 状态        |
| --------- | ------------------------------------------------------------ | ----------- |
| macOS     | `.dmg`（可选签名与公证）+ 自动更新 `.tar.gz`                  | 已实现      |
| Windows   | NSIS 安装包（用户级或全机）或 MSI，以及便携版 `.zip`         | 已实现      |
| Linux     | AppImage 和/或 `.deb`                                         | 已实现      |
| Android   | 按 ABI 拆分的 `.apk` 和/或 `.aab`（可选签名）                 | 已实现      |
| —         | RPM                                                           | 尚未实现    |

> 项目处于前期阶段，功能和配置仍可能变化。

## 适用范围

Pacor 执行项目构建（Flutter 用 `flutter build`，Cargo 桌面项目用 `cargo build`），
并接管它之后的所有步骤，包括这些步骤的先后顺序。
[Cargo 桌面项目](docs/CARGO.zh-CN.md) 说明了第二种来源。

- **一份 `pacor.toml`，在任意宿主上都有效。** 所有平台配置段在任意宿主上都会解析，
  所有后端在任意宿主上都会编译，因此只涉及 Windows 的改动在 Linux 上也能被类型检查，
  同一份文件提交一次即可在任意机器上使用。
- **缺少工具时自行准备，而不是假定机器已装好。** `PATH` 里的 NSIS 不可用时会回退到
  固定归档并校验 SHA-256；模板与兜底图标来自不可变的标签；无法访问 GitHub 的网络
  可配置镜像。
- **让产物有效的签名顺序。** Windows 主程序先签名、再由 NSIS 嵌入；AAB 先剥离 Gradle
  签名、再由 `jarsigner` 追加 pacor 的签名；macOS 的 `.app` 由内向外签完，才构建 DMG。

它是打包工具，不是发布平台：产物写入 `output_dir`，不上传任何地方。

### 什么情况下不要用 pacor

- **iOS**：不支持；IPA 与商店上传可用 [`fastforge`](https://pub.dev/packages/fastforge)。
- **发布**：Play、App Store、Release 页面交给 CI。
- **Tauri 等自带打包流程的框架**：它们需要自己的来源适配器，见 [docs/CARGO.md](docs/CARGO.zh-CN.md)。
- **RPM**，以及状态表中标为「尚未实现」的格式。
- **交叉构建安装包**：pacor 调用目标平台自己的工具链，Windows 安装包在 Windows 上构建。
  如果 CI 只需要打包，一个 workflow 可能就足够了。

## 安装

```bash
git clone https://github.com/pacor-rs/pacor.git
cd pacor
cargo build --release
```

编译后的二进制文件位于 `target/release/pacor`。

## 快速开始

```bash
# 1. 在项目根目录生成带注释的 pacor.toml
pacor init

# 2. 编辑 pacor.toml（应用信息、输出目录、各平台选项）

# 3. 为指定平台构建
pacor build --target linux      # 格式取自 pacor.toml 中的 formats（appimage、deb 等）
pacor build --target windows
pacor build --target macos
pacor build --target android

# 省略 --target 时构建宿主平台
pacor build
```

## 命令

| 命令                                                        | 说明                                   |
| ----------------------------------------------------------- | -------------------------------------- |
| `pacor init [--force]`                                      | 写入带注释的配置模板                   |
| `pacor build [--target OS] [--format FMT]...`               | 构建安装包                             |
| `pacor android`                                             | `pacor build --target android` 的别名  |
| `pacor clean [--target OS]`                                 | 删除构建产物（带 `--target` 时只删该目标的） |
| `pacor cache clean [--dry-run]`                             | 清除缓存中已下载的工具与模板           |
| `pacor check [--target OS]`                                 | 校验项目、配置与构建工具               |
| `pacor config [--full]`                                     | 打印生效的配置                         |

`pacor clean` 作用于项目；`pacor cache clean` 清空用户配置目录下的共享缓存
（默认图标集、构建模板、`linuxdeploy`、NSIS）。被清除的内容会在下次需要时
重新下载，`--dry-run` 可先列出将要删除的内容。

全局参数：`--config <path>`（默认项目根目录下的 `pacor.toml`；该文件必须存在，
可用 `pacor init` 生成；它描述的项目就是该文件所在的目录，因此 `output_dir`、
`deb.files`、keystore 与签名路径等相对路径都相对该目录解析，而不是相对当前工作目录）、
`--command-output <none|normal|verbose>`（外部命令输出；`none` 时仍然安静，但命令失败时
会附带它写到标准错误的最后若干行）、
`-l/--log-level <error|warn|info|debug>`。

所有平台配置段在任意宿主上都会解析，因此同一份 `pacor.toml` 可在 macOS、
Linux、Windows 通用；只有 `--target` 选中的段会被使用。各平台后端始终参与编译，
因此不支持的目标会在运行时给出清晰的「缺少工具 X」错误，而不是被静默忽略。

## 配置

`pacor.toml` 位于项目根目录，`pacor build`、`pacor clean`、`pacor check`
与 `pacor config` 都会读取它。文件缺失时，配置加载会报错并给出期望的路径，
同时提示可用 `pacor init` 生成；pacor 不认识的键同样是错误——写错一个键会直接加载失败，
而不是静默退回默认值。执行 `pacor init` 可生成完整注释模板，或查看参考模板
[`crates/pacor-core/src/config/template.toml`](crates/pacor-core/src/config/template.toml)。
各平台的图标路径与 Linux 的 hicolor 目录结构见 [docs/ICONS.md](docs/ICONS.md)。
精简示例：

```toml
[project]
kind = "auto"

[app]
default_locale = "en-US"
url = "https://example.com"

[app.i18n.en-US]
name = "My App"
display_name = "My App"
publisher = "My Company"

[build]
mode = "release"
output_dir = "dist"

[platforms.linux]
formats = ["appimage", "deb"]

[platforms.windows]
# `{ nsis = "user" }`（默认）无需管理员权限；`{ nsis = "machine" }` 会请求管理员
# 权限并为所有用户安装；`"msi"` 生成全机 MSI。
installer_format = { nsis = "user" }
build_portable = true
# certificate_path = "cert.pfx"        # 配合 PACOR_WINDOWS_CERT_PASSWORD 即可签名
# timestamp_url = "http://timestamp.digicert.com"

[platforms.macos]
minimum_system_version = "10.14"

[platforms.android]
target_abi = ["arm64-v8a"]
formats = ["apk"]                                  # 上架 Play 用 ["apk", "aab"]
# flavor = "prod"
# keystore_file = "android/app/upload-keystore.jks"  # 还需 key_alias 与两个口令
```

`mode` 决定构建模式。Flutter 使用自己的 release/debug/profile 模式与对应的产物目录
（例如 `build/windows/x64/runner/Debug`）；Cargo 项目接受 release 与 debug。Android 目前
始终构建 release APK。

密钥优先从环境变量读取，且不会被写回配置文件：
`PACOR_WINDOWS_CERT_PASSWORD`、`PACOR_ANDROID_KEYSTORE_PASSWORD`、
`PACOR_ANDROID_KEY_PASSWORD`。GitHub 镜像相关变量见
[docs/ENVIRONMENT_VARIABLES.md](docs/ENVIRONMENT_VARIABLES.zh-CN.md)，APK 签名配置见
[docs/ANDROID.md](docs/ANDROID.zh-CN.md)。
`PACOR_OUTPUT_DIR` 与 `PACOR_BUILD_MODE` 会覆盖 `[build]` 中的对应项。

## macOS 平台

`pacor build --target macos` 会把安装镜像与更新归档写入输出目录，各自附带一个 `.sha1`：

```
dist/MyApp-1.0.0+1-arm64.dmg
dist/MyApp-1.0.0+1-arm64.app.tar.gz
```

配置了 `platforms.macos.codesign_identity` 时，`.app` 由内向外签名——先签嵌套的 framework
与 dylib，再签 bundle；镜像构建完成后再单独签名。`platforms.macos.notarize_credentials` 会把
镜像提交给 Apple 公证并装订票据，这两步才能让下载到本地的副本不再触发 Gatekeeper 警告。
`platforms.macos` 里还有 bundle identifier、最低系统版本与 App Store 分类，pacor 会把它们写入
构建产出的 `Info.plist`；`[app.i18n]` 则变成每种语言一个 `.lproj`。

[`docs/MACOS.md`](docs/MACOS.zh-CN.md) 记录产物、配置项、签名与公证流程、缓存布局，以及这些布局能
解释的失败。

## Windows 平台

`pacor build --target windows` 会在输出目录写入 NSIS 安装包，以及（`build_portable = false`
之外的默认情况）便携版 ZIP，每个产物旁都有对应的 `.sha1`：

```
dist/MyApp-1.0.0+1-x64-setup.exe
dist/MyApp-1.0.0+1-x64-portable.zip
```

NSIS 安装包默认执行用户级安装（`%LOCALAPPDATA%`，无需管理员权限）；
`installer_format = { nsis = "machine" }` 会请求管理员权限，并为所有用户安装到
`%ProgramFiles%`，卸载信息写入 `HKLM`，快捷方式位于所有用户目录。两种模式都提供桌面与
开始菜单快捷方式，在应用运行时会拒绝安装或卸载，并按 `[app.i18n]` 生成本地化界面。
便携版 ZIP 的所有条目都位于单层 `<name>-<version>-<arch>/` 目录下，解压不会把应用文件散落出来。

代码签名由 `platforms.windows` 配置驱动，并且**先签名应用主程序、再编译安装包**：NSIS 会把
文件内容嵌入安装包，若顺序颠倒，用户安装到的程序仍然没有签名。安装包自身也会签名，
`timestamp_url` 保证签名在证书过期后仍然有效。`signtool.exe` 的查找顺序为：配置路径 →
`PATH` → 已安装的 Windows SDK。

当 `PATH` 中的 `makensis` 可写其插件目录时会直接使用它，否则 pacor 会把固定版本的 NSIS
下载到 `%APPDATA%\pacor\windows\nsis\<模板 tag>`，与它渲染的模板放在一起。
产物细节、签名选项、缓存布局与由此可解释的报错见 [docs/WINDOWS.md](docs/WINDOWS.zh-CN.md)。

`installer_format` 同时决定安装格式与 NSIS 的安装范围：`{ nsis = "user" }` 为当前用户安装
（位于 `%LOCALAPPDATA%`，无需管理员权限），`{ nsis = "machine" }` 为全机安装（位于
`%ProgramFiles%`，需要管理员权限），`"msi"` 为全机安装并为每个配置的语言各产出一个包——
`light` 无法合并定义了相同标识符的本地化文件。命令行的 `--format nsis=user`、`--format nsis=machine`
和 `--format msi` 可覆盖配置。工具链、模板契约与实现所遵循的约束见
[docs/MSI.md](docs/MSI.zh-CN.md)。

## Android 平台

`pacor build --target android`（或 `pacor android`）在一次 Flutter 调用中为每个配置的 ABI 构建
一个 release APK，并在输出目录写入产物及其同名 `.sha1`：

```
dist/MyApp-1.0.0+1-arm64-v8a.apk
```

Android App Bundle（Google Play 的分发格式）是**可选项**：它不能直接安装，只发布 APK 的工程
没必要为它买单。

```toml
[platforms.android]
formats = ["apk", "aab"]     # 默认 ["apk"]
```

这样同一次构建会再执行 `flutter build appbundle` 并产出 `dist/MyApp-1.0.0+1.aab`。
`target_abi` 选择 ABI（`armeabi-v7a`、`arm64-v8a`、`x86_64`，至少一项）——对 APK 它决定产出
哪些文件，对 AAB 它决定这**唯一一个**文件里包含哪些 ABI；`flavor` 会透传为
`flutter build … --flavor`。

签名由 `platforms.android` 驱动：配置 `keystore_file` 即对所选格式全部开启，此时 `key_alias`
与两个口令（`PACOR_ANDROID_KEYSTORE_PASSWORD`、`PACOR_ANDROID_KEY_PASSWORD`）都是必填项，配置
错误会在构建前失败，而不是产出未签名的产物。APK 走 `apksigner`（Android SDK build-tools），
AAB 走 `jarsigner`（JDK）；两者都按"配置路径 → `PATH` → 各自的常见安装位置"查找。AAB 在签名前
会**剥离 Gradle 已有的 JAR 签名**，因此发布出去的包只有一个签名者——`jarsigner` 是追加签名而不是
替换，而 Flutter 自带模板的 release 构建用的是 **debug** 证书。

未配置 keystore 时，产物保持 Gradle 给出的签名；pacor 会检测并在它是 debug 证书时告警。Dart 的
AOT 符号被 `--split-debug-info=tmp/` 拆到项目下的 `tmp/`，因此不进入产物；该目录由清理步骤删除，
需要保留（供 `flutter symbolize` 使用）时加 `--skip-cleanup`。

Android 始终构建 release（构建模式体现在 APK 文件名里）、不使用 `[app.i18n]`。
配置项、两套签名工具链、已知限制与常见报错见 [docs/ANDROID.md](docs/ANDROID.zh-CN.md)。

## 项目结构

Pacor 采用 Cargo workspace，每个 crate 职责单一：

```
crates/
├── pacor-core/                 # 配置 schema、来源契约、共享工具
├── pacor-source-flutter/       # Flutter 元数据、flutter build、Linux 模板替换
├── pacor-source-cargo/         # Cargo 元数据/构建、可执行文件与资源
├── pacor-packaging/            # 来源解析、注册表、构建管线
├── pacor-packaging-linux/      # AppImage、DEB、图标、desktop 入口
├── pacor-packaging-macos/      # DMG、plist、本地化、签名、公证
├── pacor-packaging-windows/    # NSIS、MSI、便携 ZIP、signtool 签名
├── pacor-packaging-android/    # APK/AAB 组装、ABI、签名
└── pacor-cli/                  # clap 参数、分发、输出、二进制 `pacor`
```

依赖方向单向：`pacor-core` ← 来源与平台 crate ← `pacor-packaging` ← `pacor-cli`。
平台 packager 不依赖任何来源 crate；Flutter 专属代码（包括 Linux runner 模板处理和
Windows runner 元数据）现在位于 `pacor-source-flutter`。

### 构建模板

构建模板与兜底图标集放在另一个仓库
[`pacor-rs/tools`](https://github.com/pacor-rs/tools)。它们从**标签**下载，绝不从分支下载：
`pacor-core/src/tools.rs` 固定了本次构建所针对的标签，每个后端都从它推导下载 URL。

这样模板与渲染它们的代码始终同步——模板的改动到不了不理解它的 pacor 构建。标签同时也是
每个缓存路径的一部分（`<tools>/deb/1.3.1`、`<tools>/icons/1.3.1` 等），所以只要提升标签就能让
陈旧副本失效；标签内容不可变，因此不需要其它机制。

标签采用 GNU 风格版本号（`MAJOR.MINOR`，可选带补丁号），而不是带 `v` 前缀的形式：
向后兼容的模板新增是小版本号提升，不兼容的是大版本号提升。`v1` 早于这个约定，它持有的
树就是 `1.0` 会指向的那一份。

需要改动模板时：

1. 在 `pacor-rs/tools` 中修改模板并创建新标签，用标签信息写明它所描述的契约（标签永不移动）；
2. 提升 `crates/pacor-core/src/tools.rs` 里的 `TEMPLATE_REF`。

使用了 pacor 不提供的变量的模板会让构建失败，而不是把占位符烧进生成的源码，因此不一致是
响亮的。

## 开发

把项目构建步骤与平台打包解耦、加入 Cargo 桌面应用（iced 等纯 Cargo 构建的 GUI）的
[项目来源实施计划](docs/PROJECT_SOURCES.zh-CN.md) 描述了后续工作。

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# 可选端到端检查：用真实的 makensis 编译渲染出的 NSIS 脚本
# （需要预先准备工具链目录，见 docs/WINDOWS.md）
cargo test -p pacor-packaging-windows -- --ignored
```

由于所有后端在任意宿主上都会编译，在 Linux 上执行上述检查即可同时类型检查
macOS 与 Windows 后端。项目不含 C 依赖（压缩使用纯 Rust 的 `zlib-rs` 后端），
因此无需任何交叉编译工具链即可检查其它目标平台：

```bash
rustup target add x86_64-pc-windows-msvc x86_64-apple-darwin aarch64-apple-darwin
cargo check --workspace --target x86_64-pc-windows-msvc
cargo check --workspace --target x86_64-apple-darwin
cargo check --workspace --target aarch64-apple-darwin
```

## 持续集成与发布

`.github/workflows` 下有七个工作流，分别负责检查、发布、缓存维护与分支清理；
**[docs/CI.md](docs/CI.zh-CN.md)** 逐个说明它们什么时候跑、跑什么，以及发版流程。

简述：PR 会在 Linux、macOS、Windows 上跑 `fmt`、`clippy`、测试与 release 构建，另外还有一次
release profile 的 lint（`#[cfg(debug_assertions)]` 那段代码）与三个交叉目标的
`cargo check`；推送 `v*` tag 会产出六个平台的二进制、每个资产的 `.sha256` 与汇总的
`SHA256SUMS`；`main` 每天重新构建为 `nightly` 预发布。发版只需 dispatch 一次
**Publish Release**：它提升版本号、检查并构建临时分支、先发布草稿，之后才快进 `main`
并打 tag，因此 tag 与清单不可能对不上。

## 许可证

本项目采用 MIT 许可证 - 详情请见 [LICENSE](LICENSE) 文件。
