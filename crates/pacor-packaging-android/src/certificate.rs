//! What pacor can learn about the certificate an artifact carries.
//!
//! Shared by the two signers: APKs are signed with `apksigner` and Android App
//! Bundles with `jarsigner`, but the question they answer is the same — is this
//! artifact signed with a key that can actually be published?

/// The Android debug keystore's certificate subject.
///
/// An artifact signed with it cannot be published: Google Play rejects it, and a
/// later properly signed release cannot be installed over it. Flutter's own
/// project template points release builds at the debug keystore, which makes
/// this the default outcome for a project that never configured signing.
const DEBUG_CERTIFICATE_MARKER: &str = "CN=Android Debug";

/// What pacor could learn about who signed an artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Signer {
    /// Signed with the well-known Android debug certificate.
    Debug(String),

    /// Signed with some other certificate.
    Named(String),

    /// The signing tool could not verify the artifact (for example it is unsigned).
    Unverified(String),

    /// Nothing could be inspected: no tool, or no certificate in the output.
    Unknown,
}

impl Signer {
    /// Classifies a certificate subject read out of a signing tool.
    pub(super) fn from_subject(subject: String) -> Self {
        if is_debug_certificate(&subject) {
            Self::Debug(subject)
        } else {
            Self::Named(subject)
        }
    }
}

/// Whether a certificate subject belongs to the Android debug keystore.
pub(super) fn is_debug_certificate(subject: &str) -> bool {
    subject.contains(DEBUG_CERTIFICATE_MARKER)
}

/// The line that explains why a verification failed.
///
/// Both tools run on a JVM, which prints its own warnings before the verdict - on
/// JDK 21+, `apksigner verify` starts with `WARNING: A restricted method in
/// java.lang.System has been called`. Taking the first line verbatim reported that
/// warning as the reason the artifact does not verify, which sends the reader to the
/// JDK instead of to the APK. Warnings are skipped, and the first line is kept as a
/// fallback for output that carries nothing else.
pub(super) fn failure_reason(text: &str) -> Option<String> {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();

    lines
        .iter()
        .find(|line| !line.to_ascii_uppercase().starts_with("WARNING:"))
        .or_else(|| lines.first())
        .map(|line| (*line).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_debug_certificate_is_recognised() {
        assert!(is_debug_certificate("CN=Android Debug, O=Android, C=US"));
        assert!(!is_debug_certificate(
            "CN=My Upload Key, OU=Mobile, O=Example Ltd, C=CN"
        ));
    }

    #[test]
    fn subjects_are_classified() {
        assert_eq!(
            Signer::from_subject("CN=Android Debug, O=Android, C=US".to_string()),
            Signer::Debug("CN=Android Debug, O=Android, C=US".to_string())
        );
        assert_eq!(
            Signer::from_subject("CN=Upload".to_string()),
            Signer::Named("CN=Upload".to_string())
        );
    }

    /// Measured on JDK 21: `apksigner verify` writes four JVM warnings before its own
    /// verdict, so the first line said nothing about the APK.
    #[test]
    fn a_jvm_warning_is_not_reported_as_the_failure() {
        let output = "WARNING: A restricted method in java.lang.System has been called\n\
                      WARNING: java.lang.System::load has been called by com.android.apksig\n\
                      ERROR: Failed to load certificates from the APK, not signed\n";

        assert_eq!(
            failure_reason(output),
            Some("ERROR: Failed to load certificates from the APK, not signed".to_string())
        );
    }

    #[test]
    fn the_first_meaningful_line_summarises_tool_output() {
        assert_eq!(
            failure_reason("\n  jar is unsigned. \nmore\n"),
            Some("jar is unsigned.".to_string())
        );
        assert_eq!(failure_reason("   \n\n"), None);
    }

    /// Output that is nothing but a warning still has to say something.
    #[test]
    fn warnings_are_kept_when_there_is_nothing_else() {
        assert_eq!(
            failure_reason("WARNING: only this\n"),
            Some("WARNING: only this".to_string())
        );
    }
}
