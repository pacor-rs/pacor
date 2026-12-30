//! Windows platform configuration (NSIS or MSI installer / portable archive).

use std::fmt::Display;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{self, MapAccess, Visitor},
};

use crate::i18n::Locale;

/// Where the NSIS installer puts the application and which privileges it asks for.
#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum NsisInstallMode {
    /// Install below `%LOCALAPPDATA%` for the current user only; no elevation.
    #[default]
    User,

    /// Install below `%ProgramFiles%` for every user; asks for an administrator.
    Machine,
}

impl NsisInstallMode {
    /// Lowercase spelling used by the CLI override and the display summary.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Machine => "machine",
        }
    }
}

impl Display for NsisInstallMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

impl std::str::FromStr for NsisInstallMode {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().as_str() {
            "user" => Ok(Self::User),
            "machine" => Ok(Self::Machine),
            other => Err(format!(
                "unsupported NSIS install mode `{other}` (expected one of: user, machine)"
            )),
        }
    }
}

/// Supported Windows installer formats.
///
/// The NSIS install mode belongs to the format, so `msi` cannot carry a mode it
/// would ignore. In `pacor.toml` an NSIS format is written `{ nsis = "user" }`
/// or `{ nsis = "machine" }`; MSI is `"msi"`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum InstallerFormat {
    /// Nullsoft Scriptable Install System (NSIS) installer.
    Nsis(NsisInstallMode),

    /// Windows Installer (MSI) package. Installs per-machine (below
    /// `%ProgramFiles%`) and needs administrator rights to install.
    Msi,
}

impl<'de> Deserialize<'de> for InstallerFormat {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct InstallerFormatVisitor;

        impl<'de> Visitor<'de> for InstallerFormatVisitor {
            type Value = InstallerFormat;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("`\"msi\"` or `{ nsis = \"user\" | \"machine\" }`")
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                match value {
                    "msi" => Ok(InstallerFormat::Msi),
                    other => Err(E::custom(format!(
                        "unsupported Windows installer format `{other}` (expected `\"msi\"` or `{{ nsis = \"user\" | \"machine\" }}`)"
                    ))),
                }
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let Some(key) = map.next_key::<String>()? else {
                    return Err(de::Error::custom(
                        "expected `nsis = \"user\"` or `nsis = \"machine\"`",
                    ));
                };
                if key != "nsis" {
                    return Err(de::Error::custom(format!(
                        "unsupported key `{key}` for Windows installer format (use `nsis = \"user\" | \"machine\"`, or `\"msi\"` for MSI)"
                    )));
                }
                let mode = map.next_value::<NsisInstallMode>()?;
                if let Some(extra) = map.next_key::<String>()? {
                    return Err(de::Error::custom(format!(
                        "unexpected key `{extra}` next to `nsis`"
                    )));
                }
                Ok(InstallerFormat::Nsis(mode))
            }
        }

        deserializer.deserialize_any(InstallerFormatVisitor)
    }
}

impl Default for InstallerFormat {
    /// Derive `Default` cannot put `#[default]` on a tuple variant; per-user
    /// NSIS remains the default.
    fn default() -> Self {
        Self::Nsis(NsisInstallMode::User)
    }
}

impl InstallerFormat {
    /// The NSIS install mode, or `None` for MSI, which is always per-machine.
    pub fn nsis_install_mode(&self) -> Option<NsisInstallMode> {
        match self {
            Self::Nsis(mode) => Some(*mode),
            Self::Msi => None,
        }
    }
}

/// Command-line spelling of `--format` for Windows.
///
/// The config file uses the structured form (`{ nsis = "machine" }`); the CLI
/// uses a flat token, with `=` mirroring the config key and value.
impl std::str::FromStr for InstallerFormat {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (format, mode) = match value.split_once('=') {
            Some((format, mode)) => (format, Some(mode)),
            None => (value, None),
        };
        match (format.to_ascii_lowercase().as_str(), mode) {
            ("msi", None) => Ok(Self::Msi),
            ("nsis", Some(mode)) => Ok(Self::Nsis(mode.parse()?)),
            ("nsis", None) => {
                Err("`--format nsis` needs a mode: use `nsis=user` or `nsis=machine`".to_string())
            }
            _ => Err(format!(
                "unsupported Windows installer format `{value}` (expected one of: nsis=user, nsis=machine, msi)"
            )),
        }
    }
}

impl Display for InstallerFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Nsis(mode) => write!(f, "nsis ({mode})"),
            Self::Msi => f.write_str("msi"),
        }
    }
}

/// Configuration for Windows builds.
///
/// All fields are always deserializable, regardless of the host, so a single
/// `pacor.toml` can describe a Windows target when building from any OS.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct WindowsConfig {
    /// Whether Windows builds are enabled.
    #[serde(default = "super::default_enabled")]
    pub enabled: bool,

    /// Installer format to generate, including the NSIS install mode.
    ///
    /// `{ nsis = "user" }` (the default) installs below `%LOCALAPPDATA%` without
    /// elevation; `{ nsis = "machine" }` asks for administrator rights and
    /// installs below `%ProgramFiles%` for every user; `"msi"` produces a
    /// per-machine MSI.
    #[serde(default)]
    pub installer_format: InstallerFormat,

    /// Also produce a portable (standalone) ZIP archive.
    #[serde(default = "default_portable_build")]
    pub build_portable: bool,

    /// Installer and shortcut icon (an `.ico` file).
    ///
    /// Relative paths are resolved against the project root. Without it a
    /// Flutter project keeps its runner icon and a Cargo project downloads the
    /// default Windows icon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<PathBuf>,

    /// Path to the code signing tool executable (e.g. `signtool.exe`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signing_tool_path: Option<PathBuf>,

    /// Path to the code signing certificate file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certificate_path: Option<PathBuf>,

    /// Certificate password. Prefer the `PACOR_WINDOWS_CERT_PASSWORD` env var.
    #[serde(default, skip_serializing)]
    pub certificate_password: Option<String>,

    /// RFC 3161 timestamp server used while signing.
    ///
    /// Without a timestamp an Authenticode signature stops being valid when the
    /// certificate expires; set this to an empty string to sign without one.
    #[serde(default = "default_timestamp_url")]
    pub timestamp_url: Option<String>,

    /// MSI upgrade code (GUID). Only relevant when `installer_format = "msi"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msi_upgrade_code: Option<String>,

    /// Code page of the MSI package, e.g. `65001` for UTF-8.
    ///
    /// Only relevant when `installer_format = "msi"`. Windows Installer stores
    /// every string in a single code page per package and pacor defaults to the
    /// one belonging to the locale. Setting this is the way out when a localized
    /// string uses a character that code page cannot represent — a `©` in a
    /// `zh-CN` package fails to build with `LGHT0311`, because code page 936 has
    /// no `©`. Rewording is usually the better fix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msi_codepage: Option<u32>,
}

fn default_portable_build() -> bool {
    true
}

fn default_timestamp_url() -> Option<String> {
    Some("http://timestamp.digicert.com".to_string())
}

impl WindowsConfig {
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Resolve the configured Windows icon against `project_root`.
    pub fn resolve_icon(&self, project_root: &Path) -> Result<Option<PathBuf>> {
        crate::core::icon::resolve_native_icon(
            project_root,
            self.icon.as_deref(),
            "ico",
            "platforms.windows.icon",
        )
    }

    pub fn installer_format(&self) -> &InstallerFormat {
        &self.installer_format
    }

    pub fn signing_tool_path(&self) -> &Option<PathBuf> {
        &self.signing_tool_path
    }

    pub fn certificate_path(&self) -> &Option<PathBuf> {
        &self.certificate_path
    }

    /// Certificate password, with the environment variable taking precedence.
    pub fn certificate_password(&self) -> Option<String> {
        std::env::var("PACOR_WINDOWS_CERT_PASSWORD")
            .ok()
            .or_else(|| self.certificate_password.clone())
    }

    pub fn is_portable_build_enabled(&self) -> bool {
        self.build_portable
    }

    /// Timestamp server for Authenticode signing, or `None` when disabled.
    ///
    /// An empty value turns timestamping off, which is occasionally needed in
    /// networks without access to a timestamp authority.
    pub fn timestamp_url(&self) -> Option<&str> {
        self.timestamp_url
            .as_deref()
            .map(str::trim)
            .filter(|url| !url.is_empty())
    }

    /// MSI `UpgradeCode`, derived from the application when not configured.    ///
    /// The `UpgradeCode` decides which earlier products an installation may
    /// replace, so it has to stay identical across releases. Deriving it from
    /// the name and publisher means a project does not have to invent a GUID,
    /// while `msi_upgrade_code` still pins it explicitly when the app is renamed
    /// or handed to another publisher.
    pub fn resolved_upgrade_code(&self, app_name: &str, publisher: &str) -> String {
        if let Some(code) = self.msi_upgrade_code.as_deref()
            && !code.trim().is_empty()
        {
            return code.trim().to_string();
        }

        crate::packaging::deterministic_uuid_v5(&format!(
            "pacor:windows:msi:{app_name}:{publisher}"
        ))
    }

    /// Code page to write into an MSI localization for `locale`.
    ///
    /// Defaults to the locale's own code page, which is what WiX would infer;
    /// [`WindowsConfig::msi_codepage`] overrides it for projects whose text does
    /// not fit.
    pub fn resolved_msi_codepage(&self, locale: &Locale) -> u32 {
        self.msi_codepage
            .unwrap_or_else(|| locale.as_msi_codepage())
    }
}

impl Default for WindowsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            installer_format: InstallerFormat::default(),
            signing_tool_path: None,
            certificate_path: None,
            certificate_password: None,
            timestamp_url: default_timestamp_url(),
            msi_upgrade_code: None,
            msi_codepage: None,
            build_portable: true,
            icon: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamping_defaults_to_a_public_authority() {
        let config = WindowsConfig::default();

        assert_eq!(
            config.timestamp_url(),
            Some("http://timestamp.digicert.com")
        );
    }

    /// The default stays per-user, `{ nsis = "machine" }` selects the elevated
    /// scope, and both shapes round-trip through TOML unchanged.
    #[test]
    fn installer_format_carries_the_nsis_install_mode() {
        let default = WindowsConfig::default();
        assert_eq!(
            default.installer_format(),
            &InstallerFormat::Nsis(NsisInstallMode::User)
        );
        assert_eq!(default.installer_format().to_string(), "nsis (user)");
        assert_eq!(
            default.installer_format().nsis_install_mode(),
            Some(NsisInstallMode::User)
        );

        let configured: WindowsConfig =
            toml::from_str("installer_format = { nsis = \"machine\" }").unwrap();
        assert_eq!(
            configured.installer_format(),
            &InstallerFormat::Nsis(NsisInstallMode::Machine)
        );
        assert_eq!(configured.installer_format().to_string(), "nsis (machine)");
        assert_eq!(
            configured.installer_format().nsis_install_mode(),
            Some(NsisInstallMode::Machine)
        );
        let serialized = toml::to_string(&configured).unwrap();
        let reparsed: WindowsConfig = toml::from_str(&serialized).unwrap();
        assert_eq!(reparsed.installer_format(), configured.installer_format());
        assert!(serialized.contains("nsis = \"machine\""), "{serialized}");

        let msi: WindowsConfig = toml::from_str("installer_format = \"msi\"").unwrap();
        assert_eq!(msi.installer_format(), &InstallerFormat::Msi);
        assert_eq!(msi.installer_format().to_string(), "msi");
        assert_eq!(InstallerFormat::Msi.nsis_install_mode(), None);
    }

    #[test]
    fn an_unknown_installer_format_lists_the_valid_values() {
        let error = toml::from_str::<WindowsConfig>("installer_format = { nsis = \"admin\" }")
            .unwrap_err()
            .to_string();

        assert!(error.contains("admin"), "{error}");
        assert!(error.contains("user"), "{error}");
        assert!(error.contains("machine"), "{error}");

        // The bare string form was retired with the structured enum; the error
        // has to show the shape that replaces it instead of serde's generic
        // "expected newtype variant" message.
        let error = toml::from_str::<WindowsConfig>("installer_format = \"nsis\"")
            .unwrap_err()
            .to_string();
        assert!(error.contains("nsis"), "{error}");
        assert!(
            error.contains("{ nsis = \"user\" | \"machine\" }"),
            "{error}"
        );

        let error = toml::from_str::<WindowsConfig>(
            "installer_format = { nsis = \"machine\", msi = true }",
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("unsupported key `msi`"), "{error}");
        assert!(error.contains("nsis"), "{error}");
    }

    /// The CLI has no TOML table, so `--format` mirrors the config key/value
    /// as `nsis=user` / `nsis=machine` and keeps `msi` as a bare token.
    #[test]
    fn the_cli_format_spelling_requires_an_explicit_nsis_mode() {
        assert_eq!(
            "msi".parse::<InstallerFormat>().unwrap(),
            InstallerFormat::Msi
        );
        assert_eq!(
            "nsis=user".parse::<InstallerFormat>().unwrap(),
            InstallerFormat::Nsis(NsisInstallMode::User)
        );
        assert_eq!(
            "nsis=machine".parse::<InstallerFormat>().unwrap(),
            InstallerFormat::Nsis(NsisInstallMode::Machine)
        );

        let bare = "nsis".parse::<InstallerFormat>().unwrap_err();
        assert!(bare.contains("nsis=user"), "{bare}");
        assert!(bare.contains("nsis=machine"), "{bare}");
        let unknown = "bogus".parse::<InstallerFormat>().unwrap_err();
        assert!(unknown.contains("bogus"), "{unknown}");
        assert!(unknown.contains("nsis=machine"), "{unknown}");
    }

    #[test]
    fn an_empty_timestamp_url_disables_timestamping() {
        let config: WindowsConfig = toml::from_str("timestamp_url = \"\"").unwrap();

        assert_eq!(config.timestamp_url(), None);
    }

    #[test]
    fn an_absent_timestamp_url_keeps_the_default() {
        let config: WindowsConfig = toml::from_str("build_portable = false").unwrap();

        assert!(config.timestamp_url().is_some());
        assert!(!config.is_portable_build_enabled());
    }

    /// The code page is what explains `LGHT0311`, so its default has to follow
    /// the locale and the override has to win.
    #[test]
    fn the_msi_codepage_follows_the_locale_unless_overridden() {
        let config = WindowsConfig::default();

        assert_eq!(config.resolved_msi_codepage(&Locale::EnUs), 1252);
        assert_eq!(config.resolved_msi_codepage(&Locale::ZhCn), 936);
        assert_eq!(config.msi_codepage, None);

        let config: WindowsConfig = toml::from_str("msi_codepage = 65001").unwrap();
        assert_eq!(config.resolved_msi_codepage(&Locale::ZhCn), 65001);
        assert_eq!(config.resolved_msi_codepage(&Locale::EnUs), 65001);
    }

    /// A project that never configures a GUID still gets a stable one, and the
    /// name and publisher are what it is derived from.
    #[test]
    fn the_upgrade_code_is_derived_and_stable() {
        let config = WindowsConfig::default();

        let derived = config.resolved_upgrade_code("my_app", "My Company");
        assert_eq!(
            derived,
            config.resolved_upgrade_code("my_app", "My Company")
        );
        assert_ne!(
            derived,
            config.resolved_upgrade_code("my_app", "Other Company")
        );
        assert_ne!(
            derived,
            config.resolved_upgrade_code("other_app", "My Company")
        );
        assert!(
            derived.starts_with('{') && derived.ends_with('}'),
            "{derived}"
        );

        let configured: WindowsConfig =
            toml::from_str("msi_upgrade_code = \"{11223344-5566-7788-99AA-BBCCDDEEFF00}\"")
                .unwrap();
        assert_eq!(
            configured.resolved_upgrade_code("my_app", "My Company"),
            "{11223344-5566-7788-99AA-BBCCDDEEFF00}"
        );

        // An empty value means "derive it", not "use an empty GUID".
        let empty: WindowsConfig = toml::from_str("msi_upgrade_code = \"  \"").unwrap();
        assert!(
            empty
                .resolved_upgrade_code("my_app", "My Company")
                .starts_with('{')
        );
    }

    #[test]
    fn a_single_windows_icon_file_is_still_accepted() {
        let config: WindowsConfig = toml::from_str("icon = \"icons/windows/icon.ico\"").unwrap();

        assert_eq!(
            config.icon.as_deref(),
            Some(Path::new("icons/windows/icon.ico"))
        );
    }

    #[test]
    fn a_single_windows_icon_file_is_resolved_against_the_project_root() {
        let temp = tempfile::tempdir().unwrap();
        let icon = temp.path().join("icons/windows/icon.ico");
        std::fs::create_dir_all(icon.parent().unwrap()).unwrap();
        std::fs::write(&icon, b"icon").unwrap();
        let config: WindowsConfig = toml::from_str("icon = \"icons/windows/icon.ico\"").unwrap();

        assert_eq!(config.resolve_icon(temp.path()).unwrap(), Some(icon));
    }

    #[test]
    fn a_missing_single_windows_icon_file_names_the_setting_and_path() {
        let temp = tempfile::tempdir().unwrap();
        let config: WindowsConfig = toml::from_str("icon = \"icons/missing.ico\"").unwrap();

        let error = config.resolve_icon(temp.path()).unwrap_err().to_string();
        assert!(error.contains("platforms.windows.icon"), "{error}");
        assert!(error.contains("missing.ico"), "{error}");
    }
}
