// Copyright 2016-2019 Cargo-Bundle developers <https://github.com/burtonageo/cargo-bundle>
// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

//! Debian package (`.deb`) builder.
//!
//! A `.deb` is an `ar` archive containing three members:
//!
//! ```text
//! foobar_1.2.3_amd64.deb   # actually an ar archive
//!     debian-binary        # format version ("2.0")
//!     control.tar.gz       # control, md5sums, maintainer scripts
//!     data.tar.gz          # the files to install
//! ```
//!
//! Responsibilities are split as follows:
//!
//! - [`data`]: assemble `data.tar.gz` (the payload filesystem layout)
//! - [`control`]: generate `control.tar.gz` (metadata, scripts, md5sums)
//! - [`archive`]: `ar`/`tar`/`gzip` primitives and installed-size accounting
//! - this module: orchestration and the template swap around the Flutter build

mod archive;
mod control;
mod data;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Result;

use pacor_core::config::{AppConfig, DebianConfig};
use pacor_core::core::arch::Arch;
use pacor_core::core::freedesktop::FreeDesktop;
use pacor_core::core::source::Resource;
use pacor_core::utils::fs::{clean_dir, ensure_directory_exists};

use crate::icon::Icon;

/// Everything required to build a `.deb`.
pub struct DebianPackageBuildConfig<'a> {
    pub app_config: &'a AppConfig,
    pub app_executable_name: &'a str,
    pub additional_icons: &'a BTreeMap<u32, Icon>,
    pub bundle_root: &'a Path,
    pub resources: &'a [Resource],
    pub output_directory: &'a Path,
    pub desktop: &'a FreeDesktop,
    pub target_architecture: &'a Arch,
    pub package_version: &'a str,
    pub package_description: &'a str,
    pub debian_package_config: DebianConfig,
    pub artifact_name: &'a str,
    pub maintainer: Option<&'a str>,
}

/// Builds Debian packages from a Flutter Linux build.
pub struct DebianPackageBuilder<'a> {
    config: DebianPackageBuildConfig<'a>,
}

impl<'a> DebianPackageBuilder<'a> {
    /// Create a builder from the provided configuration.
    pub fn from_config(config: DebianPackageBuildConfig<'a>) -> Self {
        debug!(
            package = config.app_executable_name,
            "Initializing Debian package builder"
        );
        Self { config }
    }

    /// Debian package name: dpkg forbids underscores.
    fn package_name(&self) -> String {
        self.config.app_executable_name.replace('_', "-")
    }

    /// Build the `.deb` and return its path.
    pub fn build_package(&self) -> Result<PathBuf> {
        let package_name = self.package_name();
        let output_path = self.config.output_directory.join(self.config.artifact_name);
        info!(
            package = %package_name,
            output = %output_path.display(),
            "Starting Debian package build"
        );

        ensure_directory_exists(self.config.output_directory)?;

        // The staging directory must outlive the whole assembly.
        let staging_guard = tempfile::TempDir::with_prefix("pacor_deb")?;
        let staging_dir = staging_guard.path().join(&package_name);
        clean_dir(&staging_dir)?;

        let data_root = data::assemble_data_root(
            &staging_dir,
            &data::DataContext {
                app_config: self.config.app_config,
                executable_name: self.config.app_executable_name,
                package_name: &package_name,
                bundle_root: self.config.bundle_root,
                resources: self.config.resources,
                desktop: self.config.desktop,
                icons: self.config.additional_icons,
                extra_files: self.config.debian_package_config.files(),
            },
        )?;

        let control_dir = staging_dir.join("control");
        control::write_control_members(
            &control_dir,
            &data_root,
            &control::ControlContext {
                app_config: self.config.app_config,
                package_name: &package_name,
                version: self.config.package_version,
                description: self.config.package_description,
                architecture: self.config.target_architecture,
                maintainer: self.config.maintainer,
                debian: &self.config.debian_package_config,
            },
        )?;

        // How to build the members of a .deb:
        // http://www.tldp.org/HOWTO/Debian-Binary-Package-Building-HOWTO/x60.html#AEN66
        let debian_binary = staging_dir.join("debian-binary");
        archive::write_file_with_content(&debian_binary, "2.0\n")?;

        debug!("Compressing control and data sections");
        let control_archive = archive::create_gzipped_tarball(&control_dir)?;
        let data_archive = archive::create_gzipped_tarball(&data_root)?;

        archive::create_ar_archive(
            vec![debian_binary, control_archive, data_archive],
            &output_path,
        )?;

        info!(path = %output_path.display(), "Debian package built successfully");
        Ok(output_path)
    }
}
