<p align='center'>
<a href="ICONS.md">English</a> | <span>中文</span>
</p>

# 平台图标

各平台使用自己原生支持的图标格式。配置路径可以是绝对路径，也可以相对于项目根目录。
文件不存在、扩展名不对或图片格式不合法时，pacor 会在打包开始前报错。

## Windows

`platforms.windows.icon` 是安装包与快捷方式使用的一个 `.ico` 文件。
未配置时 Flutter 项目保留 runner 图标，Cargo 项目下载固定的 `windows/app.ico` 默认图标。

## macOS

`platforms.macos.icon` 是一个 `.icns` 文件。未配置时 Flutter bundle 保留自己的图标，
Cargo 应用下载固定的 `macos/app.icns` 默认图标。

## Linux

Linux 只支持两种形式：`platforms.linux.icon` 要么是一个 SVG 路径，要么是一组 PNG 路径。

### 单张 SVG

`platforms.linux.icon = "assets/icon.svg"` 指向一个根 `<svg>` 元素带有 `viewBox` 属性的
SVG 文件；`viewBox` 必须有四个数值，且宽高为正数。文件安装到

```text
/usr/share/icons/hicolor/scalable/apps/<name>.svg
```

### 方形 PNG 图片组

`platforms.linux.icon = ["icons/16x16.png", "icons/32x32.png", ...]` 是一个非空的 PNG
文件数组。每张 PNG 必须宽高一致，像素宽度决定它所属的主题目录。例如 16、32、48、128
像素的图片组会生成：

```text
/usr/share/icons/hicolor/
├── index.theme
├── 16x16/apps/<name>.png
├── 32x32/apps/<name>.png
├── 48x48/apps/<name>.png
└── 128x128/apps/<name>.png
```

同一个像素尺寸出现两张 PNG、图片宽高不一致，或者文件不是合法 PNG，都会报错。
两种形式都会写入 `index.theme`，其中只列出实际安装的目录；图标文件名中的 `<name>`
与 desktop entry 的 `Icon` 键相同。

未配置 `platforms.linux.icon` 时，下载固定版本的默认图标集。

AppImage 根目录还会创建 linuxdeploy 所需的相对图标链接。存在 32 像素 PNG 时优先用它，
否则使用最大的 PNG；只配置了 SVG 时则使用 SVG。
