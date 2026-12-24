use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Deserialize, Serialize, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum BuildMode {
    #[default]
    Release,
    Debug,
    Profile,
}

impl BuildMode {
    /// Value passed to `flutter build <target> --<mode>`.
    pub fn as_str(&self) -> &'static str {
        match self {
            BuildMode::Release => "release",
            BuildMode::Debug => "debug",
            BuildMode::Profile => "profile",
        }
    }

    /// Directory Flutter uses for this mode in a desktop build output.
    ///
    /// The names are capitalised by Flutter itself (`Release`, `Debug`,
    /// `Profile`), so they cannot be derived from [`Self::as_str`].
    pub fn dir_name(&self) -> &'static str {
        match self {
            BuildMode::Release => "Release",
            BuildMode::Debug => "Debug",
            BuildMode::Profile => "Profile",
        }
    }

    /// Whether `flutter build` accepts `--obfuscate --split-debug-info` here.
    ///
    /// Obfuscation needs an AOT build, so Flutter rejects the flags in debug
    /// mode.
    pub fn supports_obfuscation(&self) -> bool {
        match self {
            BuildMode::Release | BuildMode::Profile => true,
            BuildMode::Debug => false,
        }
    }
}

impl std::str::FromStr for BuildMode {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "release" => Ok(Self::Release),
            "debug" => Ok(Self::Debug),
            "profile" => Ok(Self::Profile),
            other => Err(format!(
                "invalid build mode `{other}` (expected one of: release, debug, profile)"
            )),
        }
    }
}

impl std::fmt::Display for BuildMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// Build options
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct BuildOptions {
    #[serde(alias = "flutter_build_mode")]
    pub mode: BuildMode,
    pub output_dir: String,
}

impl Default for BuildOptions {
    fn default() -> Self {
        Self {
            mode: BuildMode::Release,
            output_dir: "dist".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_build_mode_is_release() {
        assert_eq!(BuildMode::default(), BuildMode::Release);
    }

    #[test]
    fn test_build_mode_as_str() {
        assert_eq!(BuildMode::Release.as_str(), "release");
        assert_eq!(BuildMode::Debug.as_str(), "debug");
        assert_eq!(BuildMode::Profile.as_str(), "profile");
    }

    #[test]
    fn test_build_mode_display() {
        assert_eq!(format!("{}", BuildMode::Release), "release");
    }

    #[test]
    fn test_build_mode_serde() {
        let toml_str = toml::to_string(&BuildOptions {
            mode: BuildMode::Debug,
            output_dir: "dist".to_string(),
        })
        .unwrap();
        assert!(toml_str.contains("debug"));
        let opts: BuildOptions = toml::from_str(&toml_str).unwrap();
        assert_eq!(opts.mode, BuildMode::Debug);
    }

    #[test]
    fn test_build_mode_dir_name() {
        assert_eq!(BuildMode::Release.dir_name(), "Release");
        assert_eq!(BuildMode::Debug.dir_name(), "Debug");
        assert_eq!(BuildMode::Profile.dir_name(), "Profile");
    }

    #[test]
    fn obfuscation_is_rejected_by_debug_builds() {
        assert!(BuildMode::Release.supports_obfuscation());
        assert!(BuildMode::Profile.supports_obfuscation());
        assert!(!BuildMode::Debug.supports_obfuscation());
    }

    #[test]
    fn test_build_options_default() {
        let opts = BuildOptions::default();
        assert_eq!(opts.mode, BuildMode::Release);
        assert_eq!(opts.output_dir, "dist");
    }

    #[test]
    fn the_legacy_flutter_build_mode_key_is_still_accepted() {
        let opts: BuildOptions = toml::from_str("flutter_build_mode = \"debug\"").unwrap();
        assert_eq!(opts.mode, BuildMode::Debug);
    }

    #[test]
    fn the_generic_build_mode_key_selects_the_same_mode() {
        let opts: BuildOptions = toml::from_str("mode = \"profile\"").unwrap();
        assert_eq!(opts.mode, BuildMode::Profile);
    }
}
