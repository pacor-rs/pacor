//! Project-source selection and Cargo-specific configuration.
//!
//! These values describe the project kind the user chose and the few Cargo
//! build inputs pacor needs. Everything about building the actual application
//! lives in the source crate; this module only models the configuration schema.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::core::source::ProjectKind;

/// What the `[project] kind` key says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ProjectKindSetting {
    /// Choose from the manifest present in the project root.
    #[default]
    Auto,
    Flutter,
    Cargo,
}

impl ProjectKindSetting {
    /// The explicit kind, or `None` when the manifest decides.
    pub fn explicit(self) -> Option<ProjectKind> {
        match self {
            Self::Auto => None,
            Self::Flutter => Some(ProjectKind::Flutter),
            Self::Cargo => Some(ProjectKind::Cargo),
        }
    }
}

/// One entry from `[project.cargo].resources`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ResourceSpec {
    /// A path copied with the same relative path under the resource root.
    Path(PathBuf),
    /// A source path with an explicitly chosen destination under the root.
    Mapping {
        source: PathBuf,
        #[serde(default)]
        destination: Option<PathBuf>,
    },
}

impl ResourceSpec {
    pub fn source(&self) -> &PathBuf {
        match self {
            Self::Path(path) => path,
            Self::Mapping { source, .. } => source,
        }
    }

    /// The destination relative to the platform resource root.
    pub fn destination(&self) -> &PathBuf {
        match self {
            Self::Path(path) => path,
            Self::Mapping {
                source,
                destination,
            } => destination.as_ref().unwrap_or(source),
        }
    }
}

/// Cargo-specific inputs for a Cargo-built desktop project.
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct CargoConfig {
    /// Workspace package name to select when the workspace has several.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    /// Cargo binary target to select when the package has several.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binary: Option<String>,
    /// Cargo features to enable for the build.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<String>,
    /// External files or directories shipped with the executable.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub resources: Vec<ResourceSpec>,
}

/// The `[project]` section.
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct ProjectConfig {
    /// Explicit project kind; `auto` looks at the manifest filenames.
    pub kind: ProjectKindSetting,
    /// Cargo source configuration.
    pub cargo: CargoConfig,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_resource_path_keeps_its_relative_path() {
        let parsed: CargoConfig = toml::from_str("resources = [\"assets\"]\n").unwrap();
        assert_eq!(parsed.resources.len(), 1);
        assert_eq!(parsed.resources[0].source(), &PathBuf::from("assets"));
        assert_eq!(parsed.resources[0].destination(), &PathBuf::from("assets"));
    }

    #[test]
    fn a_resource_mapping_can_choose_its_destination() {
        let text = "resources = [{ source = \"data/defaults.json\", destination = \"config/defaults.json\" }]\n";
        let parsed: CargoConfig = toml::from_str(text).unwrap();
        assert_eq!(
            parsed.resources[0].destination(),
            &PathBuf::from("config/defaults.json")
        );
    }
}
