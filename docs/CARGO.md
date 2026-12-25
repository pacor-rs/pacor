<p align='center'>
<span>English</span> | <a href="CARGO.zh-CN.md">中文</a>
</p>

# Cargo desktop projects

Pacor can package a Rust desktop application whose complete build is a normal
`cargo build` and whose output is one native executable. This covers iced,
egui/eframe, Slint, gpui and similar applications; the source is named `cargo`,
not after any one framework.

Frameworks that own their bundling process, such as Tauri (`tauri build`) or the
Dioxus CLI, are not Cargo-source projects. They need a separate source adapter.

## Selecting the source

`[project] kind` accepts `auto`, `flutter` or `cargo`. With `auto`, the source is
chosen from the manifest in the project root: `pubspec.yaml` means Flutter,
`Cargo.toml` means Cargo. If both or neither exist, pacor stops and asks for an
explicit kind. It does not inspect dependencies to guess a framework.

The Cargo source supports Linux, macOS and Windows. It does not support Android.

```toml
[project]
kind = "cargo"

[project.cargo]
# package = "my-app"      # selects a workspace member when there are several
# binary = "my-app"       # selects a [[bin]] target when the package has several
# features = ["wayland"]  # Cargo features enabled for the build
# resources = ["assets"]  # optional runtime files, see below
```

Pacor asks Cargo for package metadata and reads the executable path from the JSON
artifact message of `cargo build`; it does not construct a `target/...` path
itself. Builds are host-native, as with Flutter: cross-compilation is not part of
this source. The `release` and `debug` build modes map to Cargo's profiles;
`profile` is rejected. `--use-existing-build` is not supported for Cargo because
the executable path is resolved from the build's own output.

## Resources

A Cargo executable may need files beside it at runtime. Declare them with the
optional `resources` list:

```toml
[project.cargo]
resources = [
  "assets",
  { source = "data/defaults.json", destination = "config/defaults.json" },
]
```

`source` is relative to the project root and may be a file or a directory
(directories are included recursively). Without a mapping object, the normalised
source path is also the destination. A destination is a path below the target's
resource root and cannot be absolute or contain `..`.

| Target | Resource root |
| --- | --- |
| Linux deb and AppImage | `/usr/share/<project-name>/` in the package (AppDir: `usr/share/<project-name>/`) |
| macOS | `<name>.app/Contents/Resources/` |
| Windows | the installation directory, beside the executable |

The complete resource list is included in every format: AppImage, deb, NSIS, MSI,
portable ZIP, DMG and the `.app.tar.gz` updater archive. Missing sources, duplicate
or case-colliding destinations, overlapping destinations, and destinations that
would replace a generated file are errors.

## Platform requirements

- **Windows** takes its installer and shortcut icon from `platforms.windows.icon`,
  an `.ico` file. Without it a Flutter project keeps its runner icon and a Cargo
  project downloads the `windows/app.ico` default from the tools main branch.
- **macOS** needs `platforms.macos.bundle_identifier`. Its `platforms.macos.icon` is
  an `.icns` file. Without it a Flutter bundle keeps its own icon and a Cargo app
  downloads the `macos/app.icns` default from the tools main branch. Pacor assembles
  the `.app`, then runs the normal localization, signing, notarization and DMG steps.
- **Linux** takes `platforms.linux.icon` as either one SVG file with a `viewBox`
  attribute or a list of square PNG files. Without it the default icon set is
  downloaded. The SVG is installed as
  `usr/share/icons/hicolor/scalable/apps/<name>.svg`; PNGs become
  `usr/share/icons/hicolor/<size>x<size>/apps/<name>.png` alongside the hicolor
  `index.theme`. See the configuration template for both accepted shapes.

`pacor clean` removes pacor's artifacts and staging, but does not delete Cargo's
shared `target/` directory.
