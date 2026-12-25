<p align='center'>
<span>English</span> | <a href="PROJECT_SOURCES.zh-CN.md">中文</a>
</p>

# Project sources: architecture and implementation plan

This document is the implementation plan for making the project type an independent
dimension of pacor, then adding a source for Cargo-built desktop applications. It
describes work to do; nothing here claims a capability the current code already has.

## Scope

The goal is to package Flutter projects and Cargo desktop projects without duplicating
the platform installers. iced is the motivating example of the second family, not the
shape of the integration.

A **Cargo source** covers applications whose complete build is a normal `cargo build`
and whose payload is one native executable plus optional external resources. iced,
egui/eframe, Slint and gpui are examples. The kind is called `cargo`, not `iced`: no
type, configuration key or error message gets a framework name. Frameworks that own
their build and bundling (`tauri build`, the Dioxus CLI, ...) do not fit this contract;
they would need their own source.

In scope:

- Flutter: Linux, macOS, Windows and Android, with existing behaviour unchanged.
- Cargo: Linux, macOS and Windows. Android is rejected before any tool is looked up.
- The host architecture only, as today; no cross-compilation.
- Optional resources configured for a Cargo project.

Out of scope: iOS, cross-compilation, a plugin or dynamic adapter system, arbitrary
command templates, and framework-owned bundlers. A framework that needs its own CLI
is a new source, not a flag on this one.

## Architecture

The present `BundleBuilder` mixes two jobs: producing an application with a framework
toolchain, and turning that application into a platform installer. Its signature names
Flutter (`use_existing_flutter_build`, `flutter_build_path`), all four platform
backends load `FlutterProject` from `pubspec.yaml`, and the CLI runs `flutter clean`
after a build. Adding another project type through those seams would touch every
layer.

The new architecture separates two roles that vary independently:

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

- **ProjectSource** knows the project kind: where metadata comes from, which targets it
  supports, how to build a goal, and how to undo or clean source-owned build state.
- **TargetPackager** knows one platform: its formats, validation, signing, packaging,
  artifact names and checksums. It never runs a framework build command or reads a
  manifest path itself.
- `pacor-packaging` composes the two. Only this crate knows both registries.

### Contracts

The names below are the contract to implement. Spelling may still change in work
package 1; the direction and ownership may not.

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

`BuildGoal` includes the package format on purpose: the Flutter Linux source replaces
template files whose paths differ between AppImage and deb, so it builds once per
format. A source that does not need a format-specific build may reuse one build, but
the pipeline does not assume that it can.

`plan` is pure: it validates the target configuration and returns all goals before the
first tool runs. `package` is the only code that writes artifacts. `after_build` and
`clean` replace the framework-specific cleanup currently hard-coded in the CLI.

`BuiltApp` carries `ProjectInfo` (name, version, description), the goal, the path of
the main executable, the validated resource list, and a target-specific payload:

- Flutter provides its prepared payload: a Linux bundle tree, a finished `.app` on
  macOS, the Windows runner tree, or Android build outputs.
- Cargo provides one executable plus resources. It is not reshaped into a
  Flutter-looking bundle, and no `lib/` or `data/` directory is invented.

The macOS packager owns normalisation of a bare executable into a `.app`; it generates
the `Info.plist` from project and platform metadata and requires
`platforms.macos.bundle_identifier` for a Cargo project.

## Resources

Resources are part of the Cargo contract, not a per-format afterthought. They live
under `[project.cargo]`, so Flutter's own asset handling is not given a second
meaning:

```toml
[project.cargo]
resources = [
  "assets",                                      # assets/... under the resource root
  { source = "data/defaults.json", destination = "config/defaults.json" },
]
```

- `resources` is optional; omission means an empty list.
- `source` is relative to the project root and may name a file or a directory, which
  is included recursively. `destination` is optional; without it the normalised source
  path is used.
- `destination` is a path under the target's resource root, never absolute, and never
  contains `..`.

| Target | Resource root |
| --- | --- |
| Linux deb and AppImage | `/usr/share/<project-name>/` inside the package (the AppDir uses `usr/share/<project-name>/`) |
| macOS | `<name>.app/Contents/Resources/` |
| Windows | the installation directory, beside the executable |

The same destination has the same relative path on every target. Every format must
ship the complete list: AppImage, deb, NSIS, MSI, portable ZIP, DMG and the
`.app.tar.gz` updater archive. A format that omits a resource is a bug.

Validation runs before the first build command: source paths must exist and must
resolve inside the project root; symlinks that escape are rejected; destinations must
be normalised and relative; duplicate destinations and case-insensitive collisions are
rejected; an entry may not overlap another as parent and child; an entry may not
replace a packager-generated file (the executable, desktop entry, icons, `Info.plist`).
Copies are applied in destination order so archive contents stay reproducible.

## Lifecycle and invariants

1. Load configuration and resolve one project kind. Construct one source and one
   target packager through the registries in `pacor-packaging`.
2. Run `source.validate(target)` and `packager.plan(source, request)`. Both must
   succeed before any build command or file write.
3. For every goal: `source.build(goal, request)` and then
   `packager.package(&app, request)`.
4. After a successful build run `source.after_build` unless `--skip-cleanup` is set.
5. Source-owned temporary edits (the Linux template swap) use an RAII guard and are
   restored on every exit, including errors.

Further rules:

- A target packager never depends on a source crate and never branches on
  `ProjectKind`.
- A source never writes into `output_dir` and never chooses artifact names.
- All paths in a `BuiltApp` are absolute after construction; the executable must lie
  inside the source-owned payload root, which a source may also return as an owned
  temporary directory.
- `pacor clean` is delegated. The source cleans only source-owned build state
  (Flutter keeps its current `flutter clean`; the Cargo source must not delete the
  shared Cargo `target/` tree), and the packager removes artifacts by its declared
  suffixes.
- An unsupported `(kind, target)` pair fails in validation, before tools are probed
  or files are written.

## Configuration and compatibility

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

- With `kind = "auto"`, only a `pubspec.yaml` or `Cargo.toml` in the project root may
  select the source. Both or neither is an error that asks for an explicit `kind`; no
  dependency inspection guesses a framework.
- The project root is the directory containing `pacor.toml`. Without `--config`, pacor
  searches upward for `pacor.toml` instead of `pubspec.yaml`. A Flutter project whose
  config sits beside its pubspec is unaffected.
- `[build].flutter_build_mode` remains a serde alias for `build.mode`;
  `--use-existing-flutter-build` remains a hidden alias for `--use-existing-build`.
  `PACOR_BUILD_MODE` keeps its name. The old names are documented as deprecated, not
  removed.
- `BuildMode` becomes generic. Flutter-specific meanings of profile and obfuscation
  move to the Flutter source; the Cargo source rejects `profile` during validation.
- The Flutter-specific `output_dir` guards for `build/` and `tmp/` move to the Flutter
  source. The common rule remains: the path is relative and stays inside the project.
- `Platform` stays the four values; there is no `Platform::Cargo`. Capability is a
  property of the source's `targets()`.
- `pacor check` and `pacor clean` stop naming Flutter and delegate to the source and
  packager. The `pacor android` shorthand remains a Flutter-only convenience.
- `pacor init` recognises both manifests; the configuration template documents the
  `[project]` and `[project.cargo]` fields.

## Work packages

Each work package is one or a few reviewable PRs and must leave the tree green. Do not
start the next package before the previous one has met its exit criteria.

### W1 — Freeze the contracts (no behaviour change)

- Add the project-source contract types in `pacor-core`: `ProjectKind`, `ProjectInfo`,
  `BuildGoal`, `BuildRequest`, `Resource`, `BuiltApp`, `ProjectSource` and
  `TargetPackager`. Keep `BundleBuilder` in place while the old path still uses it.
- Document ownership, validation order and the no-source-crate rule on the traits.
- Test the data types where they carry logic (goal/format round trips, path
  normalisation) and keep the existing suite passing.
- Exit: the crate compiles on every host, tests are unchanged, and no runtime path
  changed.

### W2 — Extract `pacor-source-flutter`

- Add the workspace crate and implement `ProjectSource` for Flutter.
- Move Flutter-owned code out of generic crates: `FlutterProject` and its path
  calculations from `core/project.rs`; `execute_flutter_*` and the Flutter build
  helper from `core/utils/command` and `core/packaging.rs`; the Flutter modules in
  each backend; Linux `project_templates.rs`; the macOS entitlements default; the
  Windows runner/CMake/Runner.rc metadata helpers.
- `FlutterSource::build(goal)` owns the per-format Linux template swap and rebuild;
  `LinuxPackager::plan` only emits `BuildGoal::Linux(format)` for every configured
  format.
- While the platform packagers are converted, keep a thin adapter that turns the new
  source output back into the old `BundleBuilder` entry point. No public CLI or
  artifact output changes.
- Interaction tests that moved with the code must keep their assertions. Exit: the
  full Flutter suite passes and behaviour is byte-for-byte compatible for artifacts.

### W3 — Convert the target packagers to `BuiltApp`

- Define the target payload types in `pacor-core`; keep Flutter's prepared payload
  types distinct from the common executable and resource fields.
- Add one resource-installation step shared by every format of a target, with the
  roots and collision rules above.
- Convert the packagers one at a time: Windows first (the smallest output surface),
  then macOS, then Linux (the per-format template build is the riskiest move), then
  Android (Flutter-only). Each conversion removes Flutter names from that backend.
- Replace the old `BundleBuilder` dispatch and clean/artifact methods with the
  pipeline contract. Add payload-level tests that do not import any source crate.
- Exit: all platform tests pass against hand-built `BuiltApp` fixtures as well as
  Flutter sources; the dependency graph of every `pacor-packaging-*` crate excludes
  the source crates.

### W4 — Project kind, configuration and CLI

- Add `ProjectKind` resolution and the `[project]` section, including the `auto`
  rules and the both-manifests error.
- Add `build.mode` with the `flutter_build_mode` alias; move the Flutter-specific
  `build/` and `tmp/` output-dir validation to the Flutter source.
- Add the `[project.cargo]` fields and the resource specification. Keep every new key
  under `deny_unknown_fields` so a typo cannot silently turn into a default.
- Change the default root discovery from `pubspec.yaml` to `pacor.toml`; update
  `init`, `check`, `clean` and the CLI help. Keep both compatibility aliases with
  tests.
- Exit: old Flutter configurations and command lines are accepted unchanged;
  `--target android` with a Cargo project fails with the supported-target list before
  touching tools; ambiguous detection names both manifests.

### W5 — Add `pacor-source-cargo`

- Accept a root `Cargo.toml`, resolve the package and binary through
  `cargo metadata --no-deps --format-version 1`, and use `[project.cargo].package` /
  `.binary` when the workspace or package is ambiguous. An unresolved ambiguity lists
  the choices instead of picking one.
- Run `cargo build` for the selected binary and enabled features. Read the executable
  path from Cargo's JSON artifact message rather than constructing
  `target/release/<name>`; this covers target-directory settings and workspaces.
- Map `release` to Cargo's release profile and `debug` to the default dev build; reject
  `profile` for now. No new library dependency is needed beyond the existing
  `serde_json`; no C build dependency may be introduced.
- Return a built app with the executable and validated `resources`. Do not create a
  bundle directory. On macOS the packager assembles the `.app`; its Info.plist uses
  `AppConfig`, `ProjectInfo` and the required bundle identifier. Add the missing
  platform icon inputs: Windows already consumes an installer icon, macOS needs an
  optional `.icns`; Flutter keeps its source-provided defaults.
- `--use-existing-build` may skip the build only when the executable can be resolved
  without guessing. Where that is not possible, return a clear unsupported error;
  never fall back to a guessed path.
- `clean` removes pacor's staging and artifacts but never the shared Cargo target
  directory.
- Exit: Linux, macOS and Windows fixtures use stub Cargo executables and assert the
  complete argument vectors; resources reach every format; Android is unavailable.

### W6 — Documentation and release proof

- Add user documentation for the Cargo source and resources in both languages, link
  it from both READMEs, and update the configuration template and platform docs.
- Update the README scope and the platform status wording only after the capability
  has actually been built and run. The source is described as iced, egui, Slint, ...
  only as examples; no framework-specific adapter is promised.
- Update AGENTS.md once the code boundaries have moved, so it describes the new
  architecture rather than the old rule that platform code lives only in backends.
- Verify on the three desktop hosts with at least one real Cargo GUI example; keep
  the stub-based tests as the CI requirement.

## Tests

- The existing Flutter suite is the regression oracle: do not change its asserted
  paths, flags or artifacts while moving code.
- Source tests use a fixture manifest and stub executables, the same pattern as
  `crates/pacor-packaging-android/tests/android_smoke.rs`, and assert the complete
  argument vector. The Cargo fixture supplies metadata and build JSON and does not
  need a real toolchain.
- Packager tests construct a `BuiltApp` directly. They cover the Cargo shape with no
  Flutter files and prove that resources appear in AppImage, deb, NSIS, MSI, portable
  ZIP, DMG and the updater archive with the documented roots.
- Resource tests cover directories, destination mapping, missing sources, traversal,
  symlink escape, duplicate and case-insensitive collisions, parent/child overlap and
  collisions with generated files.
- Configuration tests cover `auto` (one manifest, both manifests, neither), both
  compatibility aliases and rejected `profile` for Cargo. Capability tests cover
  Cargo without Android.
- The full pre-commit list in AGENTS.md stays mandatory for code phases; the check
  includes the release-profile lint and the cross-target `cargo check` runs.

## Risks and mitigations

| Risk | Mitigation |
| --- | --- |
| Flutter's Linux per-format template build does not fit a clean build/pack split | Keep it entirely inside the Flutter source; move it last and preserve its tests |
| The generic contract leaks Flutter concepts | Make target payloads explicit; keep shared fields tiny; add Cargo-only fixtures in each packager |
| Cargo paths are guessed and break on workspaces or target-dir settings | Use Cargo metadata and build artifact messages; never construct the path |
| Resources escape the package or collide with generated files | Validate before build; share one installation step and one collision checker |
| Existing Flutter users are broken by renames | Keep serde/CLI aliases and test old configuration and command lines |
| The Cargo source is mistaken for enabling every Rust GUI or Tauri | Name the kind by build contract; document exclusions; reject framework-owned bundlers in scope statements |
| macOS bundle metadata is incomplete for a bare executable | The macOS packager owns assembly; require bundle identifier and test the resulting bundle |

## Definition of done

- `[project].kind`, the Cargo source, resources and the pipeline are implemented with
  the boundaries above; no source-specific branch exists in a target packager.
- Flutter packaging produces the same artifacts and paths as before, with old
  configuration and CLI spellings accepted.
- Cargo builds package on Linux, macOS and Windows, include all declared resources in
  every format, and reject Android early.
- The required test matrix passes without a real toolchain; a real Cargo GUI example
  has been packaged on the three desktop hosts before any status claim.
- Both languages of the documentation describe only what exists.
