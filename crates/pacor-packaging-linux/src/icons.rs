//! Linux icon validation, discovery and the default icon-set cache.
//!
//! A configured Linux icon is either one SVG file with a `viewBox` attribute or
//! a list of square PNG files. Both are validated here before any package format
//! is built; without configuration the pinned default icon set is downloaded.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use pacor_core::config::LinuxIcon;
use pacor_core::utils::archive::extract_zip;
use pacor_core::utils::downloader::download_file;
use pacor_core::utils::fs::ensure_directory_exists;

use crate::icon::{Icon, IconSet};

/// Icon sizes the default icon set provides, per the freedesktop conventions.
pub(crate) const STANDARD_ICON_SIZES: [u32; 9] = [16, 24, 32, 48, 64, 128, 256, 512, 1024];

/// URL of the fallback icon set, used when no `platforms.linux.icon` is configured.
///
/// Fetched from the tag pacor pins, like the build templates: the icons belong
/// to the same contract and must not drift onto a newer branch.
fn default_icons_url() -> String {
    pacor_core::tools::template_url("linux/icons.zip")
}

/// Collect the icons available for the build.
///
/// `configured` is `platforms.linux.icon`. When it is not set, the bundled
/// default icon set is downloaded into `tools_dir/icons/<TEMPLATE_REF>` on
/// first use, so a cached set cannot outlive the tag it came from. Relative
/// paths are resolved against `project_root`.
pub(crate) fn search_icons(
    configured: Option<&LinuxIcon>,
    tools_dir: &Path,
    project_root: &Path,
) -> Result<IconSet> {
    match configured {
        Some(icon) => resolve_configured_icons(icon, project_root),
        None => default_icons(tools_dir),
    }
}

/// Validate and resolve the `platforms.linux.icon` value.
///
/// Keeping this separate lets `pacor check` reject an invalid SVG or PNG pair
/// before a build starts, while the default set is only fetched when a build
/// actually needs it.
pub(crate) fn resolve_configured_icons(icon: &LinuxIcon, project_root: &Path) -> Result<IconSet> {
    match icon {
        LinuxIcon::Svg(path) => {
            let path = resolve_project_path(project_root, path);
            validate_svg_icon(&path)?;
            Ok(IconSet::from_svg(Icon::svg(path)))
        }
        LinuxIcon::Png(paths) => {
            if paths.is_empty() {
                bail!(
                    "`platforms.linux.icon` lists no PNG files; provide at least one square .png file"
                );
            }

            let mut icons = BTreeMap::new();
            for path in paths {
                let path = resolve_project_path(project_root, path);
                let size = png_icon_size(&path)?;
                if let Some(existing) = icons.get(&size) {
                    bail!(
                        "`platforms.linux.icon` lists two {size}x{size} PNG files: `{}` and `{}`",
                        Icon::path(existing).display(),
                        path.display()
                    );
                }
                icons.insert(size, Icon::png(size, path));
            }
            Ok(IconSet::from_png(icons))
        }
    }
}

fn resolve_project_path(project_root: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        project_root.join(path)
    }
}

fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| value.eq_ignore_ascii_case(extension))
}

/// Check that `path` is an SVG whose root element carries a usable `viewBox`.
fn validate_svg_icon(path: &Path) -> Result<()> {
    if !has_extension(path, "svg") {
        bail!(
            "`platforms.linux.icon` must point at a .svg file: {}",
            path.display()
        );
    }
    let source = fs::read_to_string(path).with_context(|| {
        format!(
            "failed to read `platforms.linux.icon` SVG file `{}`",
            path.display()
        )
    })?;
    if !svg_has_view_box(&source) {
        bail!(
            "SVG icon `{}` must have a `viewBox` attribute on its root <svg> element",
            path.display()
        );
    }
    Ok(())
}

/// Validate a PNG icon and return its square pixel size.
fn png_icon_size(path: &Path) -> Result<u32> {
    if !has_extension(path, "png") {
        bail!(
            "`platforms.linux.icon` must list .png files: {}",
            path.display()
        );
    }
    let data = fs::read(path).with_context(|| {
        format!(
            "failed to read `platforms.linux.icon` PNG file `{}`",
            path.display()
        )
    })?;
    let (width, height) = png_dimensions(&data).ok_or_else(|| {
        anyhow::anyhow!(
            "PNG icon `{}` is not a valid PNG file (expected the PNG signature and an IHDR chunk)",
            path.display()
        )
    })?;
    if width == 0 || height == 0 || width != height {
        bail!(
            "PNG icon `{}` must be square with a non-zero size (got {width}x{height})",
            path.display()
        );
    }
    Ok(width)
}

/// Read the IHDR width and height from a PNG byte stream.
fn png_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if data.len() < 24 || data[..8] != SIGNATURE || &data[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(data[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(data[20..24].try_into().ok()?);
    Some((width, height))
}

/// Whether the root `<svg>` element has a valid `viewBox` attribute.
///
/// SVG files are XML, but pulling in an XML dependency just to read one
/// attribute is not worth the dependency graph. This scanner skips the XML
/// prolog and comments, finds the root start tag while respecting quoted
/// values, and requires the four `viewBox` numbers with a positive width and
/// height.
fn svg_has_view_box(source: &str) -> bool {
    let mut rest = source.strip_prefix('\u{feff}').unwrap_or(source);
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix("<?") {
            let Some(end) = after.find("?>") else {
                return false;
            };
            rest = &after[end + 2..];
        } else if let Some(after) = rest.strip_prefix("<!--") {
            let Some(end) = after.find("-->") else {
                return false;
            };
            rest = &after[end + 3..];
        } else if let Some(after) = rest.strip_prefix("<!") {
            let Some(remaining) = skip_declaration(after) else {
                return false;
            };
            rest = remaining;
        } else {
            break;
        }
    }

    let Some(tag_rest) = rest.strip_prefix('<') else {
        return false;
    };
    let Some(tag_end) = find_tag_end(tag_rest) else {
        return false;
    };
    let tag = &tag_rest[..tag_end];
    let name_end = tag
        .find(|character: char| character.is_whitespace() || character == '/')
        .unwrap_or(tag.len());
    let name = &tag[..name_end];
    if name != "svg" && !name.ends_with(":svg") {
        return false;
    }
    root_tag_has_view_box(&tag[name_end..])
}

fn skip_declaration(source: &str) -> Option<&str> {
    let bytes = source.as_bytes();
    let mut index = 0;
    let mut quote = None;
    let mut square_brackets = 0usize;
    while index < bytes.len() {
        let byte = bytes[index];
        if let Some(open) = quote {
            if byte == open {
                quote = None;
            }
        } else {
            match byte {
                b'"' | b'\'' => quote = Some(byte),
                b'[' => square_brackets += 1,
                b']' => square_brackets = square_brackets.saturating_sub(1),
                b'>' if square_brackets == 0 => return Some(&source[index + 1..]),
                _ => {}
            }
        }
        index += 1;
    }
    None
}

fn find_tag_end(source: &str) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut index = 0;
    let mut quote = None;
    while index < bytes.len() {
        let byte = bytes[index];
        if let Some(open) = quote {
            if byte == open {
                quote = None;
            }
        } else {
            match byte {
                b'"' | b'\'' => quote = Some(byte),
                b'>' => return Some(index),
                _ => {}
            }
        }
        index += 1;
    }
    None
}

fn root_tag_has_view_box(attributes: &str) -> bool {
    let bytes = attributes.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        while index < bytes.len() && (bytes[index].is_ascii_whitespace() || bytes[index] == b'/') {
            index += 1;
        }
        if index >= bytes.len() {
            break;
        }

        let name_start = index;
        while index < bytes.len() && !bytes[index].is_ascii_whitespace() && bytes[index] != b'=' {
            index += 1;
        }
        let name = &attributes[name_start..index];
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index >= bytes.len() || bytes[index] != b'=' {
            continue;
        }
        index += 1;
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index >= bytes.len() || (bytes[index] != b'"' && bytes[index] != b'\'') {
            return false;
        }
        let quote = bytes[index];
        index += 1;
        let value_start = index;
        while index < bytes.len() && bytes[index] != quote {
            index += 1;
        }
        if index >= bytes.len() {
            return false;
        }
        let value = &attributes[value_start..index];
        if name == "viewBox" {
            return valid_view_box(value);
        }
        index += 1;
    }
    false
}

fn valid_view_box(value: &str) -> bool {
    let parts: Vec<&str> = value
        .split(|character: char| character.is_ascii_whitespace() || character == ',')
        .filter(|part| !part.is_empty())
        .collect();
    if parts.len() != 4 {
        return false;
    }
    let Ok(numbers) = parts
        .iter()
        .map(|part| part.parse::<f64>())
        .collect::<std::result::Result<Vec<_>, _>>()
    else {
        return false;
    };
    numbers.iter().all(|number| number.is_finite()) && numbers[2] > 0.0 && numbers[3] > 0.0
}

/// Download the default icon set into the tag-keyed cache when it is missing.
fn default_icons(tools_dir: &Path) -> Result<IconSet> {
    let default_dir = tools_dir
        .join("icons")
        .join(pacor_core::tools::TEMPLATE_REF);
    if !holds_entries(&default_dir) {
        download_default_icons(&default_dir)?;
    }

    let icons = icons_from_default_directory(&default_dir);
    if icons.is_empty() {
        bail!(
            "the default Linux icon set in `{}` contains none of the expected PNG files (16x16.png, ...)",
            default_dir.display()
        );
    }
    Ok(icons)
}

fn icons_from_default_directory(directory: &Path) -> IconSet {
    let mut png = BTreeMap::new();
    for size in STANDARD_ICON_SIZES {
        let path = directory.join(format!("{size}x{size}.png"));
        if path.is_file() {
            png.insert(size, Icon::png(size, path));
        }
    }
    IconSet::from_png(png)
}

/// Pick the icon used to represent the application.
///
/// Prefers 32 pixels; otherwise the largest available PNG, then a scalable SVG.
pub(crate) fn resolve_primary_icon(icons: &IconSet) -> Result<&Icon> {
    icons.primary().ok_or_else(|| {
        anyhow::anyhow!(
            "no Linux icons available; set `platforms.linux.icon` to one SVG file with a `viewBox` or a list of square PNG files"
        )
    })
}

/// Whether `directory` holds at least one entry.
///
/// The default icon set is a directory, so "cached" cannot be `exists()`: the directory used to
/// be created before the download, and a transfer that failed left an empty one behind that
/// satisfied every later check.
fn holds_entries(directory: &Path) -> bool {
    fs::read_dir(directory)
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false)
}

/// Download and unpack the default icon set into `directory`.
fn download_default_icons(directory: &Path) -> Result<()> {
    let url = default_icons_url();
    debug!(url = %url, "Downloading default icons");

    // A directory that exists but holds nothing is a download that never finished, left by a
    // version that created it first. `remove_dir` refuses a populated directory, so a real icon
    // set is never deleted here.
    if directory.exists() {
        fs::remove_dir(directory).with_context(|| {
            format!(
                "failed to clear the empty icon cache at {}; remove it and build again",
                directory.display()
            )
        })?;
    }

    let data = download_file(&url)?;
    unpack_icons(&data, directory)?;

    info!(directory = %directory.display(), "Default icons downloaded");
    Ok(())
}

/// Unpack an icon archive into `directory` through a temporary sibling.
///
/// Extracting straight into the destination made one failed download permanent: the
/// half-written directory satisfied the cache check on the next run, the download was skipped,
/// and the build failed with "no icons found" — advice pointing at the configuration while
/// the real cause was a transfer that never completed.
fn unpack_icons(data: &[u8], directory: &Path) -> Result<()> {
    let parent = directory
        .parent()
        .ok_or_else(|| anyhow::anyhow!("{} has no parent directory", directory.display()))?;
    ensure_directory_exists(parent)?;

    let staging = tempfile::TempDir::with_prefix_in("pacor-icons", parent)?;
    extract_zip(data, staging.path())?;

    // The staging directory is a sibling, so the rename stays on one filesystem and either
    // happens completely or not at all.
    let staged = staging.keep();
    fs::rename(&staged, directory)
        .with_context(|| format!("failed to move the icon set into {}", directory.display()))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icon::IconFormat;
    use tempfile::TempDir;

    fn write_icon(dir: &Path, name: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(name), "icon").unwrap();
    }

    fn png_bytes(width: u32, height: u32) -> Vec<u8> {
        let mut data = vec![0u8; 24];
        data[..8].copy_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        data[8..12].copy_from_slice(&13u32.to_be_bytes());
        data[12..16].copy_from_slice(b"IHDR");
        data[16..20].copy_from_slice(&width.to_be_bytes());
        data[20..24].copy_from_slice(&height.to_be_bytes());
        data
    }

    fn write_png(path: &Path, width: u32, height: u32) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, png_bytes(width, height)).unwrap();
    }

    fn resolve(icon: &LinuxIcon, root: &Path) -> IconSet {
        resolve_configured_icons(icon, root).unwrap()
    }

    /// A failed download must leave nothing behind. The destination used to be created before
    /// the transfer, so the next run found a directory that existed, skipped the download and
    /// reported "no icons found" for good.
    #[test]
    fn a_failed_icon_download_leaves_no_cache_behind() {
        let temp = TempDir::new().unwrap();
        let directory = temp.path().join("icons").join("tag");
        std::fs::create_dir_all(directory.parent().unwrap()).unwrap();

        let error = unpack_icons(b"not an archive", &directory).unwrap_err();

        assert!(!directory.exists(), "{error}");
        assert!(
            !holds_entries(directory.parent().unwrap()),
            "staging left behind"
        );
    }

    /// A cache directory that exists but holds nothing is a download that never finished, from
    /// a version that created it first; it must not count as cached.
    #[test]
    fn an_empty_cache_directory_is_not_cached() {
        let temp = TempDir::new().unwrap();
        let directory = temp.path().join("icons").join("tag");
        std::fs::create_dir_all(&directory).unwrap();

        assert!(!holds_entries(&directory));

        write_icon(&directory, "32x32.png");
        assert!(holds_entries(&directory));
    }

    #[test]
    fn standard_icon_sizes_are_unique_and_ascending() {
        assert_eq!(STANDARD_ICON_SIZES.len(), 9);
        assert_eq!(STANDARD_ICON_SIZES[0], 16);
        assert_eq!(STANDARD_ICON_SIZES[8], 1024);

        for pair in STANDARD_ICON_SIZES.windows(2) {
            assert!(pair[1] > pair[0], "sizes must ascend: {pair:?}");
        }
    }

    #[test]
    fn the_default_icon_set_directory_is_read_by_pixel_size() {
        let temp = TempDir::new().unwrap();
        write_png(&temp.path().join("32x32.png"), 32, 32);
        write_png(&temp.path().join("256x256.png"), 256, 256);
        write_png(&temp.path().join("33x33.png"), 33, 33);

        let icons = icons_from_default_directory(temp.path());

        assert_eq!(icons.icons().count(), 2);
        assert_eq!(icons.primary().unwrap().size(), Some(32));
    }

    #[test]
    fn a_configured_svg_with_a_view_box_is_resolved_against_the_project_root() {
        let temp = TempDir::new().unwrap();
        let svg = temp.path().join("icons/icon.svg");
        std::fs::create_dir_all(svg.parent().unwrap()).unwrap();
        std::fs::write(&svg, "<svg viewBox=\"0 0 24 24\"></svg>").unwrap();

        let icons = resolve(
            &LinuxIcon::Svg(PathBuf::from("icons/icon.svg")),
            temp.path(),
        );
        let primary = resolve_primary_icon(&icons).unwrap();

        assert_eq!(primary.format(), IconFormat::Svg);
        assert_eq!(primary.path(), svg);
    }

    #[test]
    fn an_svg_without_a_view_box_is_rejected() {
        let temp = TempDir::new().unwrap();
        let svg = temp.path().join("icon.svg");
        std::fs::write(&svg, "<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>").unwrap();

        let error =
            resolve_configured_icons(&LinuxIcon::Svg(PathBuf::from("icon.svg")), temp.path())
                .unwrap_err()
                .to_string();

        assert!(error.contains("icon.svg"), "{error}");
        assert!(error.contains("viewBox"), "{error}");
    }

    #[test]
    fn the_svg_root_tag_must_carry_a_valid_view_box() {
        for source in [
            "<svg viewBox=\"0 0 24 24\"/>",
            "<svg viewBox = '0, 0, 24, 24' width=\"24\"></svg>",
            "<?xml version=\"1.0\"?>\n<!-- vector -->\n<svg\n width=\"24\"\n viewBox=\"0 0 24 24\">",
            "<!DOCTYPE svg PUBLIC \"-//W3C//DTD SVG 1.1//EN\" \"http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd\"><svg viewBox=\"0 0 1 1\"/>",
        ] {
            assert!(svg_has_view_box(source), "{source}");
        }

        for source in [
            "<svg/>",
            "<svg viewbox=\"0 0 24 24\"/>",
            "<svg viewBox=\"0 0 0 24\"/>",
            "<svg viewBox=\"0 0 24\"/>",
            "<g viewBox=\"0 0 24 24\"/>",
            "not xml",
        ] {
            assert!(!svg_has_view_box(source), "{source}");
        }
    }

    #[test]
    fn a_png_list_is_keyed_by_each_files_pixel_size() {
        let temp = TempDir::new().unwrap();
        write_png(&temp.path().join("icons/16.png"), 16, 16);
        write_png(&temp.path().join("icons/32.png"), 32, 32);
        write_png(&temp.path().join("icons/128.png"), 128, 128);

        let icons = resolve(
            &LinuxIcon::Png(vec![
                PathBuf::from("icons/16.png"),
                PathBuf::from("icons/32.png"),
                PathBuf::from("icons/128.png"),
            ]),
            temp.path(),
        );

        assert_eq!(icons.icons().count(), 3);
        assert_eq!(icons.primary().unwrap().size(), Some(32));
        for (size, icon) in icons
            .icons()
            .filter_map(|icon| icon.size().map(|size| (size, icon)))
        {
            assert_eq!(icon.format(), IconFormat::Png);
            assert!(icon.path().ends_with(format!("icons/{size}.png")));
        }
    }

    #[test]
    fn a_non_square_png_is_rejected() {
        let temp = TempDir::new().unwrap();
        write_png(&temp.path().join("wide.png"), 16, 32);

        let error = resolve_configured_icons(
            &LinuxIcon::Png(vec![PathBuf::from("wide.png")]),
            temp.path(),
        )
        .unwrap_err()
        .to_string();

        assert!(error.contains("wide.png"), "{error}");
        assert!(error.contains("square"), "{error}");
        assert!(error.contains("16x32"), "{error}");
    }

    #[test]
    fn duplicate_png_sizes_are_rejected_before_one_silently_wins() {
        let temp = TempDir::new().unwrap();
        write_png(&temp.path().join("one.png"), 32, 32);
        write_png(&temp.path().join("two.png"), 32, 32);

        let error = resolve_configured_icons(
            &LinuxIcon::Png(vec![PathBuf::from("one.png"), PathBuf::from("two.png")]),
            temp.path(),
        )
        .unwrap_err()
        .to_string();

        assert!(error.contains("32x32"), "{error}");
        assert!(error.contains("one.png"), "{error}");
        assert!(error.contains("two.png"), "{error}");
    }

    #[test]
    fn a_png_entry_must_be_a_real_png_and_an_empty_list_is_rejected() {
        let temp = TempDir::new().unwrap();
        std::fs::write(temp.path().join("fake.png"), b"not a png").unwrap();

        let error = resolve_configured_icons(
            &LinuxIcon::Png(vec![PathBuf::from("fake.png")]),
            temp.path(),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("fake.png"), "{error}");
        assert!(error.contains("valid PNG"), "{error}");

        let error = resolve_configured_icons(&LinuxIcon::Png(Vec::new()), temp.path())
            .unwrap_err()
            .to_string();
        assert!(error.contains("no PNG files"), "{error}");
    }

    #[test]
    fn the_linux_icon_shape_picks_the_expected_extension() {
        let temp = TempDir::new().unwrap();
        std::fs::write(temp.path().join("icon.svg"), "<svg/>").unwrap();
        std::fs::write(temp.path().join("icon.png"), b"not a png").unwrap();

        let svg_error =
            resolve_configured_icons(&LinuxIcon::Svg(PathBuf::from("icon.png")), temp.path())
                .unwrap_err()
                .to_string();
        assert!(svg_error.contains(".svg"), "{svg_error}");

        let png_error = resolve_configured_icons(
            &LinuxIcon::Png(vec![PathBuf::from("icon.svg")]),
            temp.path(),
        )
        .unwrap_err()
        .to_string();
        assert!(png_error.contains(".png"), "{png_error}");
    }

    #[test]
    fn primary_icon_prefers_32_pixels_then_the_largest_png_then_the_svg() {
        let temp = TempDir::new().unwrap();
        write_png(&temp.path().join("32.png"), 32, 32);
        write_png(&temp.path().join("256.png"), 256, 256);
        let both = resolve(
            &LinuxIcon::Png(vec![PathBuf::from("32.png"), PathBuf::from("256.png")]),
            temp.path(),
        );
        assert_eq!(resolve_primary_icon(&both).unwrap().size(), Some(32));

        let large = resolve(
            &LinuxIcon::Png(vec![PathBuf::from("256.png"), PathBuf::from("32.png")]),
            temp.path(),
        );
        assert_eq!(resolve_primary_icon(&large).unwrap().size(), Some(32));

        let only_large = resolve(&LinuxIcon::Png(vec![PathBuf::from("256.png")]), temp.path());
        assert_eq!(resolve_primary_icon(&only_large).unwrap().size(), Some(256));

        let svg = IconSet::from_svg(Icon::svg(temp.path().join("icon.svg")));
        assert_eq!(
            resolve_primary_icon(&svg).unwrap().format(),
            IconFormat::Svg
        );
    }

    #[test]
    fn primary_icon_error_names_the_new_configuration_field() {
        let error = resolve_primary_icon(&IconSet::default()).unwrap_err();

        assert!(error.to_string().contains("platforms.linux.icon"));
        assert!(error.to_string().contains("viewBox"));
    }

    #[test]
    fn the_default_icon_set_comes_from_the_pinned_tag() {
        let url = default_icons_url();

        assert!(url.contains(pacor_core::tools::TEMPLATE_REF), "{url}");
        assert!(!url.contains("/refs/heads/"), "{url}");
        assert!(url.ends_with("/linux/icons.zip"), "{url}");
    }
}
