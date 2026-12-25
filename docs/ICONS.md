<p align='center'>
<span>English</span> | <a href="ICONS.zh-CN.md">中文</a>
</p>

# Platform icons

Each platform takes the icon format it consumes natively. Configured paths may
be absolute or relative to the project root. A missing file, a wrong extension,
or a malformed image fails before packaging starts.

## Windows

`platforms.windows.icon` is one `.ico` file for the installer and the shortcuts.
Without it a Flutter project keeps its runner icon and a Cargo project downloads
the pinned `windows/app.ico` default.

## macOS

`platforms.macos.icon` is one `.icns` file. Without it a Flutter bundle keeps its
own icon and a Cargo app downloads the pinned `macos/app.icns` default.

## Linux

Linux accepts exactly two forms; `platforms.linux.icon` is either one SVG path
or a list of PNG paths.

### One SVG

`platforms.linux.icon = "assets/icon.svg"` points at an SVG whose root `<svg>`
element has a `viewBox` attribute with four numbers and a positive width and
height. The file is installed as

```text
/usr/share/icons/hicolor/scalable/apps/<name>.svg
```

### Square PNGs

`platforms.linux.icon = ["icons/16x16.png", "icons/32x32.png", ...]` is a
non-empty array of PNG files. Each PNG must be square; its pixel width becomes
its theme directory. For example, a 16, 32, 48 and 128 pixel set produces:

```text
/usr/share/icons/hicolor/
├── index.theme
├── 16x16/apps/<name>.png
├── 32x32/apps/<name>.png
├── 48x48/apps/<name>.png
└── 128x128/apps/<name>.png
```

Two PNGs with the same pixel size, a non-square image, or a file that is not a
valid PNG is an error. Pacor writes `index.theme` for both forms, listing
exactly the directories it installs, and uses the same `<name>` as the desktop
entry's `Icon` key.

Without `platforms.linux.icon` the pinned default icon set is downloaded.

The AppImage root also gets a relative link to the primary icon that linuxdeploy
expects. The 32 pixel PNG is preferred when present, otherwise the largest PNG
is used, or the SVG when that is the only form configured.
