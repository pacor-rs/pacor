//! The Linux icon model and the hicolor theme layout it installs.
//!
//! Linux accepts either one scalable SVG or a set of square PNGs whose pixel
//! sizes become hicolor theme directories. Both package formats share this
//! installation code, including the generated `index.theme`, so the AppImage and
//! the DEB agree on every installed icon path.

use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fmt::Display,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};

use pacor_core::error::{BuildError, Error};
use pacor_core::utils::fs::ensure_directory_exists;

/// Size preferred as the primary icon when it is available.
pub(super) const PRIMARY_ICON_SIZE: u32 = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum IconFormat {
    Png,
    Svg,
}

impl IconFormat {
    pub(crate) fn as_str(&self) -> &'static str {
        match self {
            IconFormat::Png => "png",
            IconFormat::Svg => "svg",
        }
    }
}

impl TryFrom<&OsStr> for IconFormat {
    type Error = pacor_core::error::Error;

    fn try_from(value: &OsStr) -> std::result::Result<Self, Self::Error> {
        match value.to_ascii_lowercase().to_string_lossy() {
            std::borrow::Cow::Borrowed("png") => Ok(IconFormat::Png),
            std::borrow::Cow::Borrowed("svg") => Ok(IconFormat::Svg),
            _ => Err(Error::Build(BuildError::ArtifactGeneration {
                artifact: "icon".to_string(),
                reason: "Invalid icon format".to_string(),
            })),
        }
    }
}

impl Display for IconFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// One source icon in a Linux build.
#[derive(Debug, Clone)]
pub(super) enum Icon {
    Png { size: u32, path: PathBuf },
    Svg { path: PathBuf },
}

impl Icon {
    pub(super) fn png(size: u32, path: PathBuf) -> Self {
        Self::Png { size, path }
    }

    pub(super) fn svg(path: PathBuf) -> Self {
        Self::Svg { path }
    }

    pub(super) fn path(&self) -> &Path {
        match self {
            Self::Png { path, .. } | Self::Svg { path } => path,
        }
    }

    pub(super) fn format(&self) -> IconFormat {
        match self {
            Self::Png { .. } => IconFormat::Png,
            Self::Svg { .. } => IconFormat::Svg,
        }
    }

    #[cfg(test)]
    pub(super) fn size(&self) -> Option<u32> {
        match self {
            Self::Png { size, .. } => Some(*size),
            Self::Svg { .. } => None,
        }
    }
}

/// The icon inputs resolved for one Linux build.
#[derive(Debug, Clone, Default)]
pub(super) struct IconSet {
    png: BTreeMap<u32, Icon>,
    svg: Option<Icon>,
}

impl IconSet {
    pub(super) fn from_png(png: BTreeMap<u32, Icon>) -> Self {
        Self { png, svg: None }
    }

    pub(super) fn from_svg(svg: Icon) -> Self {
        Self {
            png: BTreeMap::new(),
            svg: Some(svg),
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.png.is_empty() && self.svg.is_none()
    }

    pub(super) fn icons(&self) -> impl Iterator<Item = &Icon> {
        self.png.values().chain(self.svg.iter())
    }

    /// The icon used at the AppDir root: 32 pixels, then the largest PNG,
    /// then the scalable SVG.
    pub(super) fn primary(&self) -> Option<&Icon> {
        self.png
            .get(&PRIMARY_ICON_SIZE)
            .or_else(|| self.png.values().next_back())
            .or(self.svg.as_ref())
    }
}

/// Directory of the hicolor theme an icon of this format belongs in.
///
/// A theme only searches the directories its `index.theme` lists, context included:
/// an icon written straight into `<size>x<size>/` is never found. Vectors live in
/// `scalable/apps` whatever size they claim, which is what the theme expects.
pub(super) fn hicolor_relative_dir(icon: &Icon) -> PathBuf {
    match icon {
        Icon::Svg { .. } => PathBuf::from("scalable").join("apps"),
        Icon::Png { size, .. } => PathBuf::from(format!("{size}x{size}")).join("apps"),
    }
}

/// The same directory as `hicolor_relative_dir`, always with `/` separators.
///
/// `index.theme` is read on Linux; using `Path::display` would write backslashes
/// into it whenever pacor runs on Windows.
fn hicolor_directory_name(icon: &Icon) -> String {
    match icon {
        Icon::Svg { .. } => "scalable/apps".to_string(),
        Icon::Png { size, .. } => format!("{size}x{size}/apps"),
    }
}

pub(super) fn install_icons_to_hicolor_dir(
    app_name: &str,
    hicolor_dir: &Path,
    icons: &IconSet,
) -> Result<()> {
    for icon in icons.icons() {
        let dest_dir = hicolor_dir.join(hicolor_relative_dir(icon));
        ensure_directory_exists(&dest_dir)?;
        let dest = dest_dir.join(format!("{}.{}", app_name, icon.format()));
        std::fs::copy(icon.path(), &dest).with_context(|| {
            format!(
                "failed to install icon {} at {}",
                icon.path().display(),
                dest.display()
            )
        })?;
    }

    if !icons.is_empty() {
        let index = hicolor_dir.join("index.theme");
        std::fs::write(&index, render_index_theme(icons))
            .with_context(|| format!("failed to write {}", index.display()))?;
    }

    Ok(())
}

/// The hicolor `index.theme` that names only the directories installed here.
fn render_index_theme(icons: &IconSet) -> String {
    let mut directories = Vec::new();
    let mut sections = String::new();

    for icon in icons.icons() {
        let directory = hicolor_directory_name(icon);
        directories.push(directory.clone());
        sections.push_str(&format!("\n[{directory}]\n"));
        match icon {
            Icon::Png { size, .. } => {
                sections.push_str(&format!(
                    "Size={size}\nContext=Applications\nType=Threshold\n"
                ));
            }
            Icon::Svg { .. } => {
                sections.push_str(
                    "Size=128\nMinSize=1\nMaxSize=1024\nContext=Applications\nType=Scalable\n",
                );
            }
        }
    }

    format!(
        "[Icon Theme]\nName=Hicolor\nComment=Fallback icon theme\nHidden=true\nDirectories={}\n{sections}",
        directories.join(",")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_icon_format_as_str() {
        assert_eq!(IconFormat::Png.as_str(), "png");
        assert_eq!(IconFormat::Svg.as_str(), "svg");
    }

    #[test]
    fn test_icon_format_display() {
        assert_eq!(format!("{}", IconFormat::Png), "png");
        assert_eq!(format!("{}", IconFormat::Svg), "svg");
    }

    #[test]
    fn test_icon_format_try_from_valid() {
        assert_eq!(
            IconFormat::try_from(OsStr::new("png")).unwrap(),
            IconFormat::Png
        );
        assert_eq!(
            IconFormat::try_from(OsStr::new("svg")).unwrap(),
            IconFormat::Svg
        );
        assert_eq!(
            IconFormat::try_from(OsStr::new("PNG")).unwrap(),
            IconFormat::Png
        );
        assert_eq!(
            IconFormat::try_from(OsStr::new("SVG")).unwrap(),
            IconFormat::Svg
        );
    }

    #[test]
    fn test_icon_format_try_from_invalid() {
        assert!(IconFormat::try_from(OsStr::new("gif")).is_err());
        assert!(IconFormat::try_from(OsStr::new("jpeg")).is_err());
    }

    /// The context directory is part of the theme's lookup path: without it the
    /// installed icon is invisible to every icon theme.
    #[test]
    fn icons_land_in_the_apps_context_of_their_size() {
        let png = Icon::png(32, PathBuf::from("/icons/32x32.png"));
        assert_eq!(
            hicolor_relative_dir(&png),
            Path::new("32x32").join("apps"),
            "raster icons belong in <size>x<size>/apps"
        );

        let svg = Icon::svg(PathBuf::from("/icons/icon.svg"));
        assert_eq!(
            hicolor_relative_dir(&svg),
            Path::new("scalable").join("apps"),
            "vectors belong in scalable/apps whatever size they claim"
        );
    }

    #[test]
    fn test_icon_new() {
        let icon = Icon::png(32, PathBuf::from("/icons/32x32.png"));
        assert_eq!(icon.size(), Some(32));
        assert_eq!(icon.path(), Path::new("/icons/32x32.png"));
        assert_eq!(icon.format(), IconFormat::Png);

        let svg = Icon::svg(PathBuf::from("/icons/icon.svg"));
        assert_eq!(svg.size(), None);
        assert_eq!(svg.format(), IconFormat::Svg);
    }

    #[test]
    fn test_icon_format_equality() {
        assert_eq!(IconFormat::Png, IconFormat::Png);
        assert_ne!(IconFormat::Png, IconFormat::Svg);
    }

    #[test]
    fn the_index_theme_lists_every_installed_directory_in_posix_form() {
        let icons = IconSet::from_png(BTreeMap::from([
            (16, Icon::png(16, PathBuf::from("16.png"))),
            (32, Icon::png(32, PathBuf::from("32.png"))),
            (128, Icon::png(128, PathBuf::from("128.png"))),
        ]));

        let index = render_index_theme(&icons);

        assert!(index.contains("Directories=16x16/apps,32x32/apps,128x128/apps"));
        assert!(index.contains("[32x32/apps]\nSize=32\nContext=Applications\nType=Threshold"));
        assert!(!index.contains('\\'), "{index}");
    }

    #[test]
    fn a_scalable_svg_is_declared_as_a_scalable_apps_directory() {
        let icons = IconSet::from_svg(Icon::svg(PathBuf::from("icon.svg")));

        let index = render_index_theme(&icons);

        assert!(index.contains("Directories=scalable/apps"));
        assert!(index.contains("[scalable/apps]"));
        assert!(index.contains("Type=Scalable"));
    }

    #[test]
    fn installation_writes_the_png_tree_and_index_theme() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        std::fs::create_dir_all(&source).unwrap();
        let small = source.join("16.png");
        let large = source.join("128.png");
        std::fs::write(&small, b"small").unwrap();
        std::fs::write(&large, b"large").unwrap();
        let icons = IconSet::from_png(BTreeMap::from([
            (16, Icon::png(16, small)),
            (128, Icon::png(128, large)),
        ]));
        let hicolor = temp.path().join("hicolor");

        install_icons_to_hicolor_dir("myapp", &hicolor, &icons).unwrap();

        assert_eq!(
            std::fs::read(hicolor.join("16x16/apps/myapp.png")).unwrap(),
            b"small"
        );
        assert_eq!(
            std::fs::read(hicolor.join("128x128/apps/myapp.png")).unwrap(),
            b"large"
        );
        let index = std::fs::read_to_string(hicolor.join("index.theme")).unwrap();
        assert!(index.contains("Directories=16x16/apps,128x128/apps"));
    }

    #[test]
    fn installation_puts_one_svg_at_the_scalable_app_path() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("icon.svg");
        std::fs::write(&source, "<svg viewBox=\"0 0 24 24\"/>").unwrap();
        let icons = IconSet::from_svg(Icon::svg(source));
        let hicolor = temp.path().join("hicolor");

        install_icons_to_hicolor_dir("myapp", &hicolor, &icons).unwrap();

        assert!(hicolor.join("scalable/apps/myapp.svg").is_file());
        assert!(hicolor.join("index.theme").is_file());
    }
}
