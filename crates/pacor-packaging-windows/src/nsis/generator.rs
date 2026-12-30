//! Rendering of the pinned NSIS template into an installer script.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::{fs, io};

use anyhow::Result;

use pacor_core::error::{BuildError, Error};
use pacor_core::packaging::windows_version;
use pacor_core::utils::template::render_template;
use pacor_core::{
    config::{AppConfig, NsisInstallMode},
    i18n::Locale,
};

/// Returns the NSIS language code for a locale.
///
/// Also used by [`crate::nsis`] to fetch exactly the language files the script
/// will include.
///
/// # References
/// - [NSIS Language Examples](https://nsis.sourceforge.io/Examples/languages.nsi)
/// - [Modern UI Multi-Language](https://nsis.sourceforge.io/Examples/Modern%20UI/MultiLanguage.nsi)
pub(super) fn nsis_lang_code(locale: &Locale) -> &'static str {
    match locale {
        Locale::EnUs | Locale::EnGb => "English",
        Locale::ZhCn => "SimpChinese",
        Locale::ZhTw => "TradChinese",
        Locale::JaJp => "Japanese",
    }
}

/// Converts an NSIS language code to its constant identifier.
///
/// The MUI language files define `${LANG_ENGLISH}`, `${LANG_SIMPCHINESE}`, … so
/// the constant is the upper-cased language name with a `LANG_` prefix.
fn nsis_lang_constant(lang_code: &str) -> String {
    format!("LANG_{}", lang_code.to_uppercase())
}

/// Encapsulates all language-specific content for NSIS script generation.
///
/// This structure holds the various language-dependent sections that will be
/// interpolated into the NSIS installer script template.
struct LanguageContent {
    /// Language macro insertions (e.g., `!insertmacro MUI_LANGUAGE "English"`)
    language_macros: String,

    /// Language file include directives
    language_includes: String,

    /// Version information blocks for each language
    version_info_blocks: String,

    /// Language-specific string definitions
    localized_strings: String,
}

/// Generator for NSIS (Nullsoft Scriptable Install System) installer scripts.
///
/// This generator creates Windows installer packages by:
/// 1. Reading the NSIS template cached from the pinned tag
/// 2. Generating localized content for all supported languages
/// 3. Rendering the final installer script
///
/// The template files themselves are provisioned by
/// [`crate::nsis::NsisBuilder`], which keeps this module free of network access.
#[derive(Debug)]
pub(super) struct NSISGenerator<'a> {
    /// Application configuration containing metadata and localization info
    pub(super) app_config: &'a AppConfig,

    /// Whether the rendered installer installs per user or per machine
    pub(super) install_mode: NsisInstallMode,

    /// Application name (used as fallback for localized names)
    pub(super) app_name: &'a str,

    /// Default application description
    pub(super) default_description: &'a str,

    /// Application version string (e.g., "1.0.0")
    pub(super) version: &'a str,

    /// Name of the main executable file
    pub(super) executable_name: &'a str,

    /// Base name for the installer file
    pub(super) installer_name: &'a str,

    /// Default copyright notice
    pub(super) default_legal_copyright: &'a str,

    /// Directory where NSIS tools and templates are cached
    pub(super) nsis_install_dir: &'a Path,

    /// Path to the application icon file
    pub(super) icon_path: &'a Path,

    /// Directory containing the built application files
    pub(super) build_output_dir: &'a Path,

    /// Directory where the final installer will be output
    pub(super) installer_output_dir: &'a Path,
}

/// Escape a value for a quoted NSIS string.
///
/// NSIS has no quoting escape of its own: a double quote ends the string wherever it
/// appears, and a dollar sign starts a variable reference or an escape sequence. A display
/// name like `My "Pro" App` therefore ended the string early and `makensis` rejected the
/// script, while a publisher containing a dollar sign expanded to nothing — or to a
/// variable of that name, if one existed.
fn nsis_escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            // The only way to keep either character literal is NSIS' own escape.
            '$' => escaped.push_str("$$"),
            '"' => {
                escaped.push('$');
                escaped.push('\\');
                escaped.push('"');
            }
            _ => escaped.push(character),
        }
    }
    escaped
}

impl<'a> NSISGenerator<'a> {
    /// Default `$INSTDIR` for the selected install mode.
    ///
    /// The template resolves this in `.onInit`, after `SetRegView 64`, because
    /// `InstallDirRegKey` ignores the registry view and would read the 32-bit
    /// view of a per-machine installation.
    fn default_install_dir(&self) -> &'static str {
        match self.install_mode {
            NsisInstallMode::User => r"$LOCALAPPDATA\${APP_NAME}",
            NsisInstallMode::Machine => r"$PROGRAMFILES64\${APP_NAME}",
        }
    }

    /// Requested execution level embedded in the installer and uninstaller.
    fn execution_level(&self) -> &'static str {
        match self.install_mode {
            NsisInstallMode::User => "user",
            NsisInstallMode::Machine => "admin",
        }
    }

    /// Registry root holding the install directory and the uninstall entry.
    fn registry_root(&self) -> &'static str {
        match self.install_mode {
            NsisInstallMode::User => "HKCU",
            NsisInstallMode::Machine => "HKLM",
        }
    }

    /// Shell folder context for the desktop and Start Menu shortcuts.
    fn shell_var_context(&self) -> &'static str {
        match self.install_mode {
            NsisInstallMode::User => "current",
            NsisInstallMode::Machine => "all",
        }
    }

    /// Generates all language-specific content for the NSIS script in a single pass.
    ///
    /// This method efficiently processes all localized metadata and produces:
    /// - Language macro insertions
    /// - Language file includes
    /// - Version information for each language
    /// - Localized string definitions
    ///
    /// # Returns
    /// A `LanguageContent` struct containing all generated language-specific sections.
    fn generate_all_language_content(&self) -> LanguageContent {
        let locale_count = self.app_config.i18n().len();
        debug!("Generating language content for {} locales", locale_count);

        let mut language_macros = Vec::with_capacity(locale_count);

        // Add language file includes, with the default language first
        let default_locale = self.app_config.default_locale();
        let default_lang_code = nsis_lang_code(default_locale);
        debug!(
            "Default locale: {} ({})",
            default_lang_code,
            self.app_config
                .i18n()
                .get(default_locale)
                .and_then(|m| m.name())
                .unwrap_or("Unknown")
        );

        let mut language_includes = Vec::with_capacity(locale_count);

        let mut version_info_lines = vec![format!(
            "VIProductVersion \"{}\"",
            windows_version(self.version)
        )];
        let mut localized_strings = Vec::with_capacity(locale_count);

        // Several locales can share one NSIS language — `en-US` and `en-GB` are both
        // `English` — and emitting it twice makes `!insertmacro MUI_LANGUAGE` and the
        // language `!include` appear twice, which `makensis` rejects outright. The
        // default locale is rendered first so the language the installer opens in keeps
        // its own metadata; the others contribute only codes nothing has claimed yet.
        let mut locales: Vec<_> = self.app_config.i18n().iter().collect();
        locales.sort_by_key(|(locale, _)| ((*locale) != default_locale, (*locale).clone()));

        let mut rendered_codes: Vec<&str> = Vec::with_capacity(locale_count);
        for (locale, metadata) in locales {
            let lang_code = nsis_lang_code(locale);
            if rendered_codes.contains(&lang_code) {
                debug!(
                    ?locale,
                    lang_code, "skipping a locale that shares an NSIS language"
                );
                continue;
            }
            rendered_codes.push(lang_code);

            let nsis_lang_const = nsis_lang_constant(lang_code);

            debug!(
                "Processing locale: {} - Name: {}, Publisher: {}",
                lang_code,
                metadata.name().unwrap_or(self.app_name),
                metadata.publisher()
            );

            // 1. Language macro insertions
            language_macros.push(format!("!insertmacro MUI_LANGUAGE \"{}\"", lang_code));

            // 2. Language file include: one per code, first occurrence wins, which the
            //    duplicate check above already guarantees.
            language_includes.push(self.language_include(lang_code));

            // 3. Version information block
            version_info_lines.push(format!("\n; {} Version Information", lang_code));

            let version_info_keys = [
                (
                    "ProductName",
                    nsis_escape(metadata.name().unwrap_or(self.app_name)),
                ),
                ("ProductVersion", nsis_escape(self.version)),
                ("CompanyName", nsis_escape(metadata.publisher())),
                ("FileVersion", nsis_escape(self.version)),
            ];

            for (key, value) in version_info_keys {
                version_info_lines.push(format!(
                    "VIAddVersionKey /LANG=${{{}}} \"{}\" \"{}\"",
                    nsis_lang_const, key, value
                ));
            }

            version_info_lines.push(format!(
                "VIAddVersionKey /LANG=${{{}}} \"FileDescription\" \"{}\"",
                nsis_lang_const,
                nsis_escape(metadata.description().unwrap_or(self.default_description))
            ));

            version_info_lines.push(format!(
                "VIAddVersionKey /LANG=${{{}}} \"LegalCopyright\" \"{}\"",
                nsis_lang_const,
                nsis_escape(metadata.copyright().unwrap_or(self.default_legal_copyright))
            ));

            // 4. Localized string definitions
            localized_strings.push(format!("; {} LangStrings", lang_code));

            localized_strings.push(format!(
                "LangString APP_DISPLAY_NAME ${{{}}} \"{}\"",
                nsis_lang_const,
                nsis_escape(
                    metadata
                        .display_name()
                        .unwrap_or(metadata.name().unwrap_or(self.app_name))
                )
            ));

            localized_strings.push(format!(
                "LangString APP_PUBLISHER ${{{}}} \"{}\"\n",
                nsis_lang_const,
                nsis_escape(metadata.publisher())
            ));
        }

        debug!(
            "Successfully generated language content for all {} locales",
            locale_count
        );

        LanguageContent {
            language_macros: language_macros.join("\n"),
            language_includes: language_includes.join("\n"),
            version_info_blocks: version_info_lines.join("\n"),
            localized_strings: localized_strings.join("\n"),
        }
    }

    /// `!include` directive for one language's installer strings.
    ///
    /// The template uses `SECTION_*`, `DESC_*`, `SHORTCUT_*` and `MSG_*`
    /// LangStrings that NSIS does not define: they come from the
    /// `languages/<NSIS language>.nsh` files of the pinned tag, which live in
    /// pacor's cache. The path therefore has to be absolute — the template's own
    /// example points at `${NSISDIR}\languages`, a directory NSIS does not ship
    /// (`Contrib\Language files` holds the MUI language files instead).
    fn language_include(&self, lang_code: &str) -> String {
        let path = self
            .nsis_install_dir
            .join("languages")
            .join(format!("{lang_code}.nsh"));

        format!("!include \"{}\"", nsis_escape(&path.display().to_string()))
    }

    /// Renders the NSIS script by replacing placeholders in the template.
    ///
    /// # Arguments
    /// * `template` - The NSIS template content with placeholders
    ///
    /// # Returns
    /// The fully rendered NSIS script content with all placeholders replaced.
    ///
    /// # Errors
    /// Returns an error if rendering fails.
    fn render_nsis_script(&self, template: &str) -> Result<String> {
        debug!("Starting NSIS script rendering");

        let installer_output_path = self.installer_output_dir.join(self.installer_name);

        debug!("Generating language-specific content");
        let lang_content = self.generate_all_language_content();

        let icon_path_str = self.icon_path.display().to_string();
        let build_output_dir_str = self.build_output_dir.display().to_string();
        let installer_output_path_str = installer_output_path.display().to_string();

        debug!("Template variables:");
        debug!("  APP_NAME: {}", self.app_name);
        debug!("  APP_VERSION: {}", self.version);
        debug!("  APP_URL: {}", self.app_config.url());
        debug!("  APP_EXECUTABLE: {}", self.executable_name);
        debug!("  APP_ICON_PATH: {}", icon_path_str);
        debug!("  BUILD_OUTPUT_DIR: {}", build_output_dir_str);
        debug!("  INSTALLER_OUTPUT_PATH: {}", installer_output_path_str);
        debug!("  NSIS_INSTALL_MODE: {}", self.install_mode);

        // Each of these is substituted inside a quoted `!define` in the template, so it is
        // escaped once here rather than at every use. They stay owned because the map
        // borrows from them.
        let escaped = [
            ("APP_NAME", nsis_escape(self.app_name)),
            ("APP_VERSION", nsis_escape(self.version)),
            ("APP_URL", nsis_escape(self.app_config.url())),
            ("APP_EXECUTABLE", nsis_escape(self.executable_name)),
            ("APP_ICON_PATH", nsis_escape(&icon_path_str)),
            ("BUILD_OUTPUT_DIR", nsis_escape(&build_output_dir_str)),
            (
                "INSTALLER_OUTPUT_PATH",
                nsis_escape(&installer_output_path_str),
            ),
        ];

        // Build replacement map for template rendering
        let mut replacements: HashMap<&str, &str> = escaped
            .iter()
            .map(|(key, value)| (*key, value.as_str()))
            .collect();
        replacements.extend([
            ("LANGUAGE_MACROS", lang_content.language_macros.as_str()),
            ("LANGUAGE_INCLUDE", lang_content.language_includes.as_str()),
            ("VERSION_INFO", lang_content.version_info_blocks.as_str()),
            ("LANGUAGE_STRINGS", lang_content.localized_strings.as_str()),
            ("DEFAULT_INSTALL_DIR", self.default_install_dir()),
            ("EXECUTION_LEVEL", self.execution_level()),
            ("REGISTRY_ROOT", self.registry_root()),
            ("SHELL_VAR_CONTEXT", self.shell_var_context()),
        ]);

        debug!(
            "Rendering template with {} placeholders",
            replacements.len()
        );
        let rendered_script = render_template(template, &replacements)?;

        debug!(
            "Successfully rendered NSIS script ({} bytes)",
            rendered_script.len()
        );

        Ok(rendered_script)
    }

    /// Generates the complete NSIS installer script.
    ///
    /// This is the main entry point for NSIS script generation. It:
    /// 1. Reads the template cached from the pinned tag
    /// 2. Generates localized content
    /// 3. Renders and saves the final script
    ///
    /// # Returns
    /// The path to the generated NSIS script file.
    ///
    /// # Errors
    /// Returns an error if the template cannot be read or rendered.
    pub(super) fn generate(&self, temp_dir: &Path) -> Result<PathBuf> {
        info!("Starting NSIS installer script generation...");

        let template_path = self.nsis_install_dir.join("template.nsi");
        let template_content = fs::read_to_string(&template_path).map_err(|e| {
            Error::Io(io::Error::new(
                e.kind(),
                format!(
                    "Failed to read NSIS template at {}: {}",
                    template_path.display(),
                    e
                ),
            ))
        })?;

        // Render the template with all replacements
        let nsis_script_content = self.render_nsis_script(&template_content).map_err(|e| {
            BuildError::TemplateProcessing {
                template: "template.nsi".to_string(),
                reason: e.to_string(),
            }
        })?;

        let output_path = temp_dir.join("installer.nsi");

        // Write the generated script to disk
        fs::write(&output_path, nsis_script_content).map_err(|e| {
            Error::Io(io::Error::new(
                e.kind(),
                format!(
                    "Failed to write NSIS script to {}: {}",
                    output_path.display(),
                    e
                ),
            ))
        })?;

        info!(
            path = %output_path.display(),
            "NSIS script generated successfully",
        );
        Ok(output_path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::test_support::{
        app_config, bilingual_config, require_nsis_toolchain, write_minimal_icon,
    };
    use pacor_core::i18n::Locale;

    /// A generator whose paths are only ever inspected, never touched.
    fn generator<'a>(app_config: &'a AppConfig, nsis_install_dir: &'a Path) -> NSISGenerator<'a> {
        generator_for_mode(app_config, nsis_install_dir, NsisInstallMode::User)
    }

    fn generator_for_mode<'a>(
        app_config: &'a AppConfig,
        nsis_install_dir: &'a Path,
        install_mode: NsisInstallMode,
    ) -> NSISGenerator<'a> {
        NSISGenerator {
            app_config,
            install_mode,
            app_name: "my_app",
            default_description: "desc",
            version: "1.0.0+1",
            executable_name: "my_app.exe",
            installer_name: "my_app-1.0.0+1-x64-setup.exe",
            default_legal_copyright: "Copyright",
            nsis_install_dir,
            icon_path: Path::new("/project/windows/runner/resources/app_icon.ico"),
            build_output_dir: Path::new("/project/build/windows/x64/runner/Release"),
            installer_output_dir: Path::new("/project/dist"),
        }
    }

    fn english_config() -> AppConfig {
        app_config(&[Locale::EnUs])
    }

    #[test]
    fn nsis_lang_constant_matches_the_mui_defines() {
        assert_eq!(nsis_lang_constant("English"), "LANG_ENGLISH");
        assert_eq!(nsis_lang_constant("SimpChinese"), "LANG_SIMPCHINESE");
        assert_eq!(nsis_lang_constant("TradChinese"), "LANG_TRADCHINESE");
        assert_eq!(nsis_lang_constant("Japanese"), "LANG_JAPANESE");
    }

    /// The template's own example (`${NSISDIR}\languages\…`) points at a
    /// directory NSIS does not ship; the strings the template needs come from
    /// the pinned tag, which lives in pacor's cache.
    #[test]
    fn language_includes_point_into_the_cache() {
        let config = english_config();
        // Spelt out the same way `language_include` builds the path, so the
        // assertion holds on hosts that use a different separator.
        let expected = Path::new("/cache/windows/nsis/v1")
            .join("languages")
            .join("SimpChinese.nsh");

        assert_eq!(
            generator(&config, Path::new("/cache/windows/nsis/v1")).language_include("SimpChinese"),
            format!("!include \"{}\"", expected.display())
        );
    }

    /// `en-US` and `en-GB` are both the NSIS `English` language, so a project that
    /// configures both used to emit `!insertmacro MUI_LANGUAGE "English"` and its
    /// `!include` twice — which `makensis` rejects, failing the whole installer build.
    #[test]
    fn locales_sharing_an_nsis_language_are_emitted_once() {
        let config = app_config(&[Locale::EnUs, Locale::EnGb]);

        let script = generator(&config, Path::new("/cache/nsis/v1"))
            .render_nsis_script("{{LANGUAGE_MACROS}}\n{{LANGUAGE_INCLUDE}}\n{{VERSION_INFO}}")
            .unwrap();

        assert_eq!(
            script
                .matches("!insertmacro MUI_LANGUAGE \"English\"")
                .count(),
            1,
            "the language macro must appear once: {script}"
        );
        assert_eq!(
            script.matches("!include").count(),
            1,
            "the language file must be included once: {script}"
        );
        // The default locale wins, so `en-US` is the metadata that survives.
        assert!(
            script.contains("My App"),
            "the default locale renders the version info: {script}"
        );
    }
    #[test]
    fn nsis_files_are_fetched_from_the_pinned_tag() {
        let url = pacor_core::tools::template_url("windows/nsis/template.nsi");

        assert!(url.contains(pacor_core::tools::TEMPLATE_REF), "{url}");
        assert!(url.contains("/refs/tags/"), "{url}");
        assert!(!url.contains("/refs/heads/"), "{url}");
        assert!(url.ends_with("/windows/nsis/template.nsi"), "{url}");
    }

    #[test]
    fn plugin_and_language_files_share_the_same_pin() {
        for file in [
            "Plugins/nsProcess.nsh",
            "Plugins/nsProcess.dll",
            "languages/SimpChinese.nsh",
        ] {
            let url = pacor_core::tools::template_url(&format!("windows/nsis/{file}"));
            assert!(url.contains(pacor_core::tools::TEMPLATE_REF), "{url}");
            assert!(url.ends_with(&format!("/windows/nsis/{file}")), "{url}");
        }
    }

    /// NSIS has no quoting escape of its own: an unescaped double quote ends the string
    /// wherever it appears, and a bare dollar sign starts a variable reference.
    #[test]
    fn nsis_escape_keeps_quotes_and_dollars_literal() {
        assert_eq!(
            nsis_escape(r#"ACME "Pro" Tools"#),
            r#"ACME $\"Pro$\" Tools"#
        );
        assert_eq!(nsis_escape("ACME $Co"), "ACME $$Co");
        assert_eq!(nsis_escape("ACME"), "ACME");
    }

    /// The metadata reaches three different quoted contexts (LangString,
    /// VIAddVersionKey and the `!define` block), so it is escaped once in the generator
    /// rather than by whoever builds each line.
    #[test]
    fn metadata_is_escaped_before_it_reaches_the_script() {
        let mut config = english_config();
        config.i18n.insert(
            Locale::EnUs,
            pacor_core::config::AppMetadata::new(
                Some("My \"Pro\" App"),
                Some("My \"Pro\" App"),
                Some("A $5 tool"),
                "ACME $Co",
                Some("Copyright (C) 2025 ACME $Co."),
            ),
        );

        let script = generator(&config, Path::new("/cache/nsis/v1"))
            .render_nsis_script("{{LANGUAGE_STRINGS}}\n{{VERSION_INFO}}\n{{APP_NAME}}")
            .unwrap();

        assert!(script.contains(r#"My $\"Pro$\" App"#), "{script}");
        assert!(script.contains("ACME $$Co"), "{script}");
        assert!(script.contains("A $$5 tool"), "{script}");
        assert!(
            !script.contains("My \"Pro\" App"),
            "the unescaped form has to be gone: {script}"
        );
    }
    /// Renders a stand-in for the pinned template that uses every placeholder
    /// the real one uses, so a missing replacement fails here rather than at
    /// `makensis` time.
    #[test]
    fn rendering_fills_every_placeholder_the_template_uses() {
        let app_config = bilingual_config();
        let generator = generator(&app_config, Path::new("/cache/nsis/v1"));

        let script = generator
            .render_nsis_script(
                "{{LANGUAGE_MACROS}}\n{{LANGUAGE_STRINGS}}\n{{LANGUAGE_INCLUDE}}\n\
                 !define APP_NAME \"{{APP_NAME}}\"\n\
                 !define APP_VERSION \"{{APP_VERSION}}\"\n\
                 !define APP_URL \"{{APP_URL}}\"\n\
                 !define APP_EXECUTABLE \"{{APP_EXECUTABLE}}\"\n\
                 !define APP_ICON \"{{APP_ICON_PATH}}\"\n\
                 !define BUILD_OUTPUT_DIR \"{{BUILD_OUTPUT_DIR}}\"\n\
                 !define INSTALLER_OUTPUT_PATH \"{{INSTALLER_OUTPUT_PATH}}\"\n\
                 DEFAULT_INSTALL_DIR={{DEFAULT_INSTALL_DIR}}\n\
                 EXECUTION_LEVEL={{EXECUTION_LEVEL}}\n\
                 REGISTRY_ROOT={{REGISTRY_ROOT}}\n\
                 SHELL_VAR_CONTEXT={{SHELL_VAR_CONTEXT}}\n\
                 {{VERSION_INFO}}",
            )
            .expect("every placeholder must be provided");

        assert!(script.contains("!define APP_NAME \"my_app\""), "{script}");
        assert!(
            script.contains("!define APP_VERSION \"1.0.0+1\""),
            "the user-visible version keeps the build number: {script}"
        );
        assert!(
            script.contains(&format!(
                "!define BUILD_OUTPUT_DIR \"{}\"",
                generator.build_output_dir.display()
            )),
            "{script}"
        );
        assert!(
            script.contains(&format!(
                "!define INSTALLER_OUTPUT_PATH \"{}\"",
                generator
                    .installer_output_dir
                    .join(generator.installer_name)
                    .display()
            )),
            "{script}"
        );
        assert!(
            script.contains("!insertmacro MUI_LANGUAGE \"English\"")
                && script.contains("!insertmacro MUI_LANGUAGE \"SimpChinese\""),
            "{script}"
        );
        // The default locale is included first so its strings exist earliest.
        let english = script.find("English.nsh").expect("english include");
        let chinese = script.find("SimpChinese.nsh").expect("chinese include");
        assert!(english < chinese, "{script}");
        assert!(
            script.contains("VIProductVersion \"1.0.0.1\""),
            "the product version must be numeric: {script}"
        );
        assert!(
            script.contains("LangString APP_DISPLAY_NAME ${LANG_SIMPCHINESE} \"我的应用\""),
            "{script}"
        );
        assert!(
            script.contains(
                "VIAddVersionKey /LANG=${LANG_ENGLISH} \"CompanyName\" \"Publisher Name\""
            ),
            "{script}"
        );
        assert!(
            script.contains(r"DEFAULT_INSTALL_DIR=$LOCALAPPDATA\${APP_NAME}"),
            "{script}"
        );
        assert!(script.contains("EXECUTION_LEVEL=user"), "{script}");
        assert!(script.contains("REGISTRY_ROOT=HKCU"), "{script}");
        assert!(script.contains("SHELL_VAR_CONTEXT=current"), "{script}");
        assert!(!script.contains("{{"), "unreplaced placeholder: {script}");
    }

    /// The template receives only constants derived from the mode; the user
    /// and machine scopes may not drift apart (for example an admin installer
    /// that still writes HKCU or creates only per-user shortcuts).
    #[test]
    fn install_mode_selects_matching_privileges_registry_and_shortcuts() {
        let config = english_config();
        let template =
            "{{DEFAULT_INSTALL_DIR}}|{{EXECUTION_LEVEL}}|{{REGISTRY_ROOT}}|{{SHELL_VAR_CONTEXT}}";

        let per_user =
            generator_for_mode(&config, Path::new("/cache/nsis/v1"), NsisInstallMode::User)
                .render_nsis_script(template)
                .unwrap();
        assert_eq!(per_user, r"$LOCALAPPDATA\${APP_NAME}|user|HKCU|current");

        let per_machine = generator_for_mode(
            &config,
            Path::new("/cache/nsis/v1"),
            NsisInstallMode::Machine,
        )
        .render_nsis_script(template)
        .unwrap();
        assert_eq!(per_machine, r"$PROGRAMFILES64\${APP_NAME}|admin|HKLM|all");
    }

    /// Compiles the rendered script with a real `makensis`.
    ///
    /// Ignored by default because it needs a local NSIS toolchain; see
    /// [`require_nsis_toolchain`] and `docs/WINDOWS.md`.
    #[test]
    #[ignore = "requires an NSIS toolchain; set PACOR_NSIS_TOOLCHAIN_DIR"]
    fn the_rendered_script_compiles_with_makensis() {
        use std::process::Command;

        use crate::nsis::{install_plugin_dll, stage_plugin_include};

        let toolchain = require_nsis_toolchain();
        let makensis = toolchain.join("makensis.exe");

        let temp = tempfile::TempDir::new().unwrap();

        // A stand-in for the Flutter build output: the installer only needs
        // files it can embed.
        let build_dir = temp.path().join("build/windows/x64/runner/Release");
        fs::create_dir_all(build_dir.join("data")).unwrap();
        fs::write(build_dir.join("my_app.exe"), b"stub executable").unwrap();
        fs::write(build_dir.join("data/app.so"), b"stub library").unwrap();

        let installer_output_dir = temp.path().join("dist");
        fs::create_dir_all(&installer_output_dir).unwrap();

        let icon_path = temp.path().join("app_icon.ico");
        write_minimal_icon(&icon_path);

        // Both plugin files have to be prepared exactly as a build would: the
        // include next to the script, the DLL in the plugin directory.
        stage_plugin_include(&toolchain, temp.path()).unwrap();
        install_plugin_dll(&toolchain, &toolchain).unwrap();

        let config = bilingual_config();

        // Both modes must compile from the same template. The manifest each
        // installer embeds is what Windows UAC acts on, so assert the requested
        // execution level there as well as in the generated script.
        for (mode, expected_manifest) in [
            (NsisInstallMode::User, b"asInvoker".as_slice()),
            (NsisInstallMode::Machine, b"requireAdministrator".as_slice()),
        ] {
            let mode_output_dir = installer_output_dir.join(mode.as_str());
            fs::create_dir_all(&mode_output_dir).unwrap();
            let installer_name = "my_app-1.0.0+1-x64-setup.exe";
            let generator = NSISGenerator {
                app_config: &config,
                install_mode: mode,
                app_name: "my_app",
                default_description: "A Flutter application",
                version: "1.0.0+1",
                executable_name: "my_app.exe",
                installer_name,
                default_legal_copyright: "Copyright (C) 2025 Example",
                nsis_install_dir: &toolchain,
                icon_path: &icon_path,
                build_output_dir: &build_dir,
                installer_output_dir: &mode_output_dir,
            };

            let script = generator.generate(temp.path()).unwrap();
            let script_text = fs::read_to_string(&script).unwrap();
            assert_eq!(
                script_text.matches("SetRegView 64").count(),
                2,
                "installer and uninstaller must both select the 64-bit registry view: {script_text}"
            );
            assert!(
                script_text.contains("ReadRegStr $R1"),
                "the install directory must be read after SetRegView: {script_text}"
            );
            assert!(
                script_text.contains("InstallDir \"\"")
                    && script_text.contains(r#"${If} $INSTDIR == """#),
                "an empty InstallDir keeps /D= distinguishable from the default: {script_text}"
            );
            assert!(
                !script_text.contains("DeleteRegKey /ifempty"),
                "uninstall must remove the app key instead of leaving InstallDir behind: {script_text}"
            );
            match mode {
                NsisInstallMode::User => {
                    assert!(
                        script_text.contains("RequestExecutionLevel user"),
                        "{script_text}"
                    );
                    assert!(
                        script_text.contains("SetShellVarContext current"),
                        "{script_text}"
                    );
                    assert_eq!(
                        script_text.matches("SetShellVarContext current").count(),
                        2,
                        "installer and uninstaller must share the shortcut context: {script_text}"
                    );
                    assert!(
                        script_text
                            .contains(r#"WriteRegStr HKCU "Software\${APP_NAME}" "InstallDir""#),
                        "{script_text}"
                    );
                    assert!(
                        script_text.contains(r#"StrCpy $INSTDIR "$LOCALAPPDATA\${APP_NAME}""#),
                        "{script_text}"
                    );
                    assert!(
                        script_text.contains(r#"DeleteRegKey HKCU "Software\${APP_NAME}""#),
                        "{script_text}"
                    );
                    assert!(!script_text.contains("WriteRegStr HKLM"), "{script_text}");
                    assert!(
                        !script_text.contains("SetShellVarContext all"),
                        "{script_text}"
                    );
                }
                NsisInstallMode::Machine => {
                    assert!(
                        script_text.contains("RequestExecutionLevel admin"),
                        "{script_text}"
                    );
                    assert!(
                        script_text.contains("SetShellVarContext all"),
                        "{script_text}"
                    );
                    assert_eq!(
                        script_text.matches("SetShellVarContext all").count(),
                        2,
                        "installer and uninstaller must share the all-users shortcut context: {script_text}"
                    );
                    assert!(
                        script_text
                            .contains(r#"WriteRegStr HKLM "Software\${APP_NAME}" "InstallDir""#),
                        "{script_text}"
                    );
                    assert!(
                        script_text.contains(r#"StrCpy $INSTDIR "$PROGRAMFILES64\${APP_NAME}""#),
                        "{script_text}"
                    );
                    assert!(
                        script_text.contains(r#"DeleteRegKey HKLM "Software\${APP_NAME}""#),
                        "{script_text}"
                    );
                    assert!(!script_text.contains("WriteRegStr HKCU"), "{script_text}");
                    assert!(
                        !script_text.contains("SetShellVarContext current"),
                        "{script_text}"
                    );
                    assert!(
                        script_text.contains(r"$PROGRAMFILES64\${APP_NAME}"),
                        "{script_text}"
                    );
                }
            }
            let registry_root = match mode {
                NsisInstallMode::User => "HKCU",
                NsisInstallMode::Machine => "HKLM",
            };
            for expected in [
                format!("!define MUI_LANGDLL_REGISTRY_ROOT \"{registry_root}\""),
                format!("ReadRegStr $R1 {registry_root}"),
                format!("DeleteRegKey {registry_root} "),
            ] {
                assert!(script_text.contains(&expected), "{expected}: {script_text}");
            }

            let output = Command::new(&makensis)
                .args(["/INPUTCHARSET", "UTF8", "/V3"])
                .arg(&script)
                .output()
                .expect("failed to run makensis");

            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success(),
                "makensis failed for {mode} with {}:\n{stdout}\n{}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );

            let installer = mode_output_dir.join(installer_name);
            let bytes = fs::read(&installer).expect("the installer was not produced");
            assert!(!bytes.is_empty(), "the installer is empty");
            assert!(
                stdout.contains("x86-unicode"),
                "expected a Unicode installer for {mode}:\n{stdout}"
            );
            assert!(
                bytes
                    .windows(expected_manifest.len())
                    .any(|window| window == expected_manifest),
                "the {mode} installer manifest does not contain {:?}",
                String::from_utf8_lossy(expected_manifest)
            );
        }
    }
}
