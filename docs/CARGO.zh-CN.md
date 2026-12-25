<p align='center'>
<a href="CARGO.md">English</a> | <span>中文</span>
</p>

# Cargo 桌面项目

Pacor 可以打包这样的 Rust 桌面应用：完整构建就是普通的 `cargo build`，产物是一个原生可
执行文件。iced、egui/eframe、Slint、gpui 等都覆盖在内；这个来源叫 `cargo`，不按某一个
框架命名。

自带打包流程的框架，例如 Tauri（`tauri build`）或 Dioxus CLI，不属于 Cargo 来源；它们需要
单独的是来源适配器。

## 选择来源

`[project] kind` 接受 `auto`、`flutter` 或 `cargo`。`auto` 根据项目根目录的 manifest 选择：
`pubspec.yaml` 是 Flutter，`Cargo.toml` 是 Cargo。两者同时存在或都不存在时，pacor 会停止并
要求显式指定 kind，不会通过检查依赖去猜框架。

Cargo 来源支持 Linux、macOS 与 Windows，不支持 Android。

```toml
[project]
kind = "cargo"

[project.cargo]
# package = "my-app"      # 工作区有多个成员时选择成员
# binary = "my-app"       # 包有多个 [[bin]] 时选择目标
# features = ["wayland"]  # 构建启用的 Cargo feature
# resources = ["assets"]  # 可选的外部运行资源，见下文
```

Pacor 通过 Cargo 元数据确认包，并读取 `cargo build` 的 JSON artifact 消息得到可执行文件
路径，不会自己拼接 `target/...` 路径。和 Flutter 一样只做宿主原生构建，不包含交叉编译。
`release` 和 `debug` 映射到 Cargo 的 profile，`profile` 会被拒绝。Cargo 的
`--use-existing-build` 不受支持，因为可执行文件路径来自本次构建自己的输出。

## 资源

Cargo 可执行文件运行时可能需要旁边的文件。用可选的 `resources` 列表声明：

```toml
[project.cargo]
resources = [
  "assets",
  { source = "data/defaults.json", destination = "config/defaults.json" },
]
```

`source` 相对项目根目录，可以是文件或目录（目录递归包含）。没有显式映射时，规范化后的
source 路径就是 destination。destination 是平台资源根下的路径，不能是绝对路径，也不能含
`..`。

| 目标平台 | 资源根 |
| --- | --- |
| Linux deb 与 AppImage | 包内 `/usr/share/<project-name>/`（AppDir 内是 `usr/share/<project-name>/`） |
| macOS | `<name>.app/Contents/Resources/` |
| Windows | 安装目录，与可执行文件同级 |

资源列表必须完整包含在每种格式中：AppImage、deb、NSIS、MSI、portable ZIP、DMG 以及
`.app.tar.gz` updater archive。source 不存在、destination 重复或仅大小写不同、destination
相互重叠、以及会覆盖生成文件的 destination 都会报错。

## 平台要求

- **Windows** 的安装包与快捷方式图标取自 `platforms.windows.icon`（一个 `.ico` 文件）。
  未配置时 Flutter 项目保留 runner 图标，Cargo 项目下载来自 tools main 分支的
  `windows/app.ico` 默认图标。
- **macOS** 需要 `platforms.macos.bundle_identifier`。它的 `platforms.macos.icon` 是
  一个 `.icns` 文件。未配置时 Flutter bundle 保留自己的图标，Cargo 应用下载来自
  tools main 分支的 `macos/app.icns` 默认图标。Pacor 用可执行文件和资源组装 `.app`，
  再走正常的本地化、签名、公证与 DMG 流程。
- **Linux** 的 `platforms.linux.icon` 可以是单个带 `viewBox` 属性的 SVG 文件，也可以
  是一组宽高一致的 PNG 文件。未配置时下载默认图标集。SVG 安装到
  `usr/share/icons/hicolor/scalable/apps/<name>.svg`；PNG 按像素尺寸安装到
  `usr/share/icons/hicolor/<size>x<size>/apps/<name>.png`，并写入 hicolor 的
  `index.theme`。两种配置写法见配置模板。

`pacor clean` 删除 pacor 的产物和暂存，但不会删除 Cargo 共享的 `target/` 目录。
