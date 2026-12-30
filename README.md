<p align='center'>
<img src='docs/pacor.avif' width='64' />
<br/>
<a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="License"></a>
<a href="https://www.rust-lang.org/"><img src="https://img.shields.io/badge/rust-2024-orange.svg" alt="Rust"></a>
<br/>
<span>English</span> | <a href="README.zh-CN.md">中文</a>
</p>

# Pacor

A cross-platform packaging tool for Flutter applications and Cargo desktop applications.

Pacor reads **one `pacor.toml`** describing every supported platform and turns
your build output into an installer for the target you choose:

| Target    | Output                                                  | Status        |
| --------- | ------------------------------------------------------- | ------------- |
| macOS     | `.dmg` (optional codesign + notarization) + updater `.tar.gz` | implemented   |
| Windows   | NSIS installer (per-user or per-machine) or MSI, plus a portable `.zip` | implemented   |
| Linux     | AppImage and/or `.deb`                                  | implemented   |
| Android   | per-ABI `.apk` and/or `.aab` (optional signing)          | implemented   |
| —         | RPM                                                     | not yet       |

> Early-stage project: features and configuration may still change.

## Scope

Pacor runs the project build (`flutter build` for Flutter, `cargo build` for a Cargo
desktop project) and owns everything after it, including the order in which those
steps have to happen. The [Cargo desktop projects](docs/CARGO.md) guide documents
the second source.

- **One `pacor.toml`, valid on every host.** Every platform section is parsed on
  every host and every backend is compiled on every host, so a Windows-only
  change is type-checked on Linux and one committed file serves every machine.
- **Missing tools are provisioned, not assumed.** When the `makensis` on `PATH`
  cannot be used, pacor falls back to a pinned archive checked against its
  SHA-256; templates and the fallback icon set come from an immutable tag, and
  mirrors cover networks that cannot reach GitHub.
- **The signing order that makes the artifact valid.** The Windows executable is
  signed before NSIS embeds it, an App Bundle is stripped of Gradle's signature
  before `jarsigner` adds pacor's, and the macOS app is signed inside out before
  the DMG is built.

It is a packaging tool, not a release platform: artifacts are written to
`output_dir` and nothing is uploaded.

### When not to use pacor

- **iOS.** Not supported; [`fastforge`](https://pub.dev/packages/fastforge)
  covers IPA and store uploads.
- **Publishing.** Play, the App Store and release pages are left to CI.
- **Tauri and framework-owned bundlers.** They need their own source adapter; see [docs/CARGO.md](docs/CARGO.md).
- **RPM**, and anything else the status table marks "not yet".
- **Cross-building installers.** Pacor drives the target platform's own
  toolchain, so Windows installers are built on Windows. A CI matrix that only
  packages may need nothing more than a workflow.

## Installation

```bash
git clone https://github.com/pacor-rs/pacor.git
cd pacor
cargo build --release
```

The binary is written to `target/release/pacor`.

## Quick start

```bash
# 1. Create a commented pacor.toml in your project root
pacor init

# 2. Edit pacor.toml (app metadata, output dir, per-platform options)

# 3. Build for a target platform
pacor build --target linux      # formats from pacor.toml ([appimage, deb, ...])
pacor build --target windows
pacor build --target macos
pacor build --target android

# Omit --target to build for the host platform
pacor build
```

## Commands

| Command                              | Description                                              |
| ------------------------------------ | -------------------------------------------------------- |
| `pacor init [--force]`               | Write the commented configuration template               |
| `pacor build [--target OS] [--format FMT]...` | Build an installer                              |
| `pacor android`                      | Alias for `pacor build --target android`                 |
| `pacor clean [--target OS]`          | Remove build artifacts (with `--target`, only that target's) |
| `pacor cache clean [--dry-run]`      | Remove downloaded tools and templates from the cache     |
| `pacor check [--target OS]`          | Validate the project, configuration and build tools      |
| `pacor config [--full]`              | Print the effective configuration                        |

`pacor clean` touches the project; `pacor cache clean` empties the shared cache
under the user configuration directory (default icon set, build templates,
`linuxdeploy`, NSIS). Everything removed is fetched again on demand, so
`--dry-run` lists it first.

Global flags: `--config <path>` (defaults to `pacor.toml` in the project root; the
file is required and `pacor init` writes it), and the project it describes is the
directory that file lives in, so every relative path inside it — `output_dir`,
`deb.files`, keystore and signing paths — is resolved there rather than against the
shell's working directory.
`--command-output <none|normal|verbose>` (external command output; `none` keeps the
streams quiet but a failure still reports the last lines the tool wrote to standard
error),
`-l/--log-level <error|warn|info|debug>`.

All platform sections are parsed on every host, so the same `pacor.toml` works
on macOS, Linux and Windows — only the section selected by `--target` is used.
Packaging backends are always compiled, so an unsupported target fails at
runtime with a clear "tool X not found" error rather than being silently absent.

## Configuration

`pacor.toml` lives in the project root and is read by `pacor build`,
`pacor clean`, `pacor check` and `pacor config`. When it is missing, loading the
configuration fails with the expected path and a pointer to `pacor init`, and a key
pacor does not know is an error too: a typo fails the load instead of quietly falling
back to a default. Run
`pacor init` to generate a fully commented template, or read the reference
template at
[`crates/pacor-core/src/config/template.toml`](crates/pacor-core/src/config/template.toml).
Platform-specific icon paths and the Linux hicolor layout are described in
[docs/ICONS.md](docs/ICONS.md).
A trimmed example:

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
# `{ nsis = "user" }` (default) needs no admin rights; `{ nsis = "machine" }`
# asks for them and installs for all users; `"msi"` builds a per-machine MSI.
installer_format = { nsis = "user" }
build_portable = true
# certificate_path = "cert.pfx"        # + PACOR_WINDOWS_CERT_PASSWORD to sign
# timestamp_url = "http://timestamp.digicert.com"

[platforms.macos]
minimum_system_version = "10.14"

[platforms.android]
target_abi = ["arm64-v8a"]
formats = ["apk"]                                  # or ["apk", "aab"] for Google Play
# flavor = "prod"
# keystore_file = "android/app/upload-keystore.jks"  # + key_alias and the two passwords
```

`mode` selects the build mode. Flutter uses its release/debug/profile modes and
the matching output directory (for example `build/windows/x64/runner/Debug`); a
Cargo project accepts release and debug. Android always builds a release APK.

Secrets are read from the environment first and are never written back:
`PACOR_WINDOWS_CERT_PASSWORD`, `PACOR_ANDROID_KEYSTORE_PASSWORD`,
`PACOR_ANDROID_KEY_PASSWORD`. See
[docs/ENVIRONMENT_VARIABLES.md](docs/ENVIRONMENT_VARIABLES.md) for the GitHub
mirror variables, and [docs/ANDROID.md](docs/ANDROID.md) for the APK signing
configuration. `PACOR_OUTPUT_DIR` and `PACOR_BUILD_MODE` override the
corresponding `[build]` keys.

## macOS packages

`pacor build --target macos` writes the installer image and the updater archive into
the output directory, each with a `.sha1` next to it:

```
dist/MyApp-1.0.0+1-arm64.dmg
dist/MyApp-1.0.0+1-arm64.app.tar.gz
```

The `.app` is signed inside out — nested frameworks and dylibs first, the bundle
second — when `platforms.macos.codesign_identity` is set, the image is signed after
it has been built, and `platforms.macos.notarize_credentials` submits that image to
Apple and staples the ticket: the two steps that keep Gatekeeper quiet on a
downloaded copy. `platforms.macos` also carries the bundle identifier, the minimum
system version and the App Store category, which pacor writes into the built
`Info.plist`, and `[app.i18n]` becomes one `.lproj` per locale.

[`docs/MACOS.md`](docs/MACOS.md) documents the artifacts, the configuration keys, the
signing and notarization flow, the cache layout and the failures that layout explains.

## Windows packages

`pacor build --target windows` writes an NSIS installer and, unless
`build_portable = false`, a portable ZIP into the output directory, each with a
`.sha1` file next to it:

```
dist/MyApp-1.0.0+1-x64-setup.exe
dist/MyApp-1.0.0+1-x64-portable.zip
```

The NSIS installer defaults to a per-user install (`%LOCALAPPDATA%`) and needs no
administrator rights; `installer_format = { nsis = "machine" }` asks for them and
installs below `%ProgramFiles%` for all users, with the uninstall entry in `HKLM`
and all-users shortcuts. Both modes offer desktop and Start Menu shortcuts, refuse
to install or uninstall while the application is running, and are localized from
`[app.i18n]`. The portable archive contains everything below a single
`<name>-<version>-<arch>/` directory, so extracting it cannot scatter the application.

Code signing is driven by `platforms.windows` and signs the application
executable *before* the installer is compiled, because NSIS embeds the file
contents — signing afterwards would leave the installed copy unsigned. The
installer is signed as well, and `timestamp_url` keeps both signatures valid past
the certificate's expiry. `signtool.exe` is looked up in the configured path,
then `PATH`, then the installed Windows SDKs.

`makensis` from `PATH` is used when its plugin directory is writable; otherwise
pacor downloads a pinned NSIS build into
`%APPDATA%\pacor\windows\nsis\<template tag>` alongside the templates it renders.
`installer_format` selects the installer and, for NSIS, its scope:
`{ nsis = "user" }` installs per user (below `%LOCALAPPDATA%`, no administrator
rights), `{ nsis = "machine" }` installs per machine (below `%ProgramFiles%`,
needs them), and `msi` produces one per-machine package per configured locale,
because `light` cannot merge localizations that define the same identifiers.
`--format nsis=user`, `--format nsis=machine` and `--format msi` override the
configured value on the command line.
[`docs/MSI.md`](docs/MSI.md) records the toolchain, the template contract and the
constraints the implementation is built around.

[`docs/WINDOWS.md`](docs/WINDOWS.md) documents the artifacts, the signing
options, the cache layout and the failures that layout explains.

## Android packages

`pacor build --target android` (or `pacor android`) builds one release APK per
configured ABI in a single Flutter invocation and writes them, each with a
`.sha1` next to it, into the output directory:

```
dist/MyApp-1.0.0+1-arm64-v8a.apk
```

An Android App Bundle — the format Google Play publishes from — is opt-in,
because it cannot be installed directly and a project that only ships APKs should
not pay for building one:

```toml
[platforms.android]
formats = ["apk", "aab"]     # default is ["apk"]
```

which adds `dist/MyApp-1.0.0+1.aab` from `flutter build appbundle` in the same
run. `target_abi` selects the ABIs (`armeabi-v7a`, `arm64-v8a`, `x86_64`; at least
one) — for the bundle it decides which ABIs that single file contains — and
`flavor` is passed through to `flutter build … --flavor`.

Signing is driven by `platforms.android`: setting `keystore_file` enables it for
every configured format, and `key_alias` plus both passwords
(`PACOR_ANDROID_KEYSTORE_PASSWORD`, `PACOR_ANDROID_KEY_PASSWORD`) are then
required, so a misconfigured keystore fails before the build rather than shipping
an unsigned artifact. APKs go through `apksigner` (Android SDK build-tools), App
Bundles through `jarsigner` (a JDK); each is looked up in its configured path,
then `PATH`, then its usual home. A bundle is stripped of the signature Gradle
produced before pacor signs it, so the published bundle carries exactly one
signer — `jarsigner` adds signatures rather than replacing them, and Flutter's own
template signs release builds with the **debug** certificate.

Without a configured keystore the artifact keeps whatever signature Gradle
produced, and pacor inspects it and warns when it carries that debug certificate.
Flutter's Dart AOT symbols are split into `tmp/` so they stay out of the
artifacts, and they are deleted by the cleanup step — pass `--skip-cleanup` to
keep them for `flutter symbolize`.

Android always builds release (the build mode is part of the file name) and does
not use `[app.i18n]`. [`docs/ANDROID.md`](docs/ANDROID.md) documents the
configuration, both signing toolchains, the known limitations and the failures
the implementation explains.

## Project layout

Pacor is a Cargo workspace. Each crate has a single responsibility:

```
crates/
├── pacor-core/                 # config schema, source contract, shared helpers
├── pacor-source-flutter/       # Flutter metadata, flutter build, Linux template swap
├── pacor-source-cargo/         # Cargo metadata/build, executable + resources
├── pacor-packaging/            # source resolution, registry, build pipeline
├── pacor-packaging-linux/      # AppImage, DEB, icons, desktop entry
├── pacor-packaging-macos/      # DMG, plist, localization, signing, notarization
├── pacor-packaging-windows/    # NSIS, MSI, portable ZIP, signtool signing
├── pacor-packaging-android/    # APK/AAB assembly, ABIs, signing
└── pacor-cli/                  # clap arguments, dispatch, output, binary `pacor`
```

Dependencies flow in one direction: `pacor-core` ← source and platform crates ←
`pacor-packaging` ← `pacor-cli`. A platform packager never depends on a source
crate; the Flutter-only code (including the Linux runner template handling and
the Windows runner metadata) now lives in `pacor-source-flutter`.

### Build templates

Build templates and the fallback icon set live in a separate repository,
[`pacor-rs/tools`](https://github.com/pacor-rs/tools). They are fetched from a
**tag**, never a branch: `pacor-core/src/tools.rs` pins the tag this build is
written against, and every backend derives its download URLs from it.

That keeps the templates and the code that renders them in lockstep — a template
change cannot reach a pacor build that does not understand it. It also means the
tag is part of each cache path (`<tools>/deb/1.3.1`, `<tools>/icons/1.3.1`, …), so
bumping the tag is all it takes to invalidate stale copies; tag contents are
immutable, so nothing else is required.

Tags are GNU-style version numbers (`MAJOR.MINOR`, optionally with a patch level)
rather than the `v`-prefixed form: a backward-compatible template addition is a
minor bump, an incompatible one a major bump. `v1` predates the convention and
holds the tree that `1.0` would name.

When a template change is needed:

1. change the templates in `pacor-rs/tools` and create a new tag, updating the
   tag message with the contract it describes (tags are never moved);
2. bump `TEMPLATE_REF` in `crates/pacor-core/src/tools.rs`.

Templates that use a variable pacor does not provide fail the build rather than
baking the placeholder into the generated source, so a mismatch is loud.

## Development

The [project-source implementation plan](docs/PROJECT_SOURCES.md) covers separating
project build steps from platform packaging and adding Cargo desktop applications
(iced and other plain Cargo-built GUIs).

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Opt-in end-to-end check: compiles the rendered NSIS script with a real
# `makensis` (needs a prepared toolchain directory, see docs/WINDOWS.md)
cargo test -p pacor-packaging-windows -- --ignored
```

Because every backend is compiled on every host, the checks above on Linux
already type-check the macOS and Windows backends. There are no C dependencies
(compression uses the pure-Rust `zlib-rs` backend), so the other targets can be
cross-checked without any cross toolchain:

```bash
rustup target add x86_64-pc-windows-msvc x86_64-apple-darwin aarch64-apple-darwin
cargo check --workspace --target x86_64-pc-windows-msvc
cargo check --workspace --target x86_64-apple-darwin
cargo check --workspace --target aarch64-apple-darwin
```

## Continuous integration

Seven workflows under `.github/workflows` cover the checks, the release, cache
housekeeping and branch cleanup; **[docs/CI.md](docs/CI.md)** describes each of them, the
release procedure and the caching scheme.

In short: a pull request runs `fmt`, `clippy`, the test suite and a release build on
Linux, macOS and Windows, plus a release-profile lint pass (the `#[cfg(debug_assertions)]`
code path) and three cross-target `cargo check` runs; a `v*` tag is published with six
binaries, per-asset `.sha256` files and a combined `SHA256SUMS`; `main` is rebuilt every
day as the `nightly` pre-release. A release is one dispatch of **Publish Release**: it bumps
the version, checks and builds a temporary branch, publishes the draft, and only then
fast-forwards `main` and tags it, so the tag and the manifest cannot disagree.

## License

MIT — see [LICENSE](LICENSE).
