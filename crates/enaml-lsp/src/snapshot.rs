use enaml_lexer::decode_source_bytes;
use enaml_parser::{
    Parse, ParserDiagnostic, ParserOptions, parse, parse_with_options,
};

#[derive(Debug, Clone)]
pub struct DocumentSnapshot {
    uri: String,
    version: i64,
    text: String,
    parse: Parse,
    target_version: (u8, u8),
}

impl DocumentSnapshot {
    pub fn new(uri: impl Into<String>, version: i64, text: impl Into<String>) -> Self {
        Self::new_with_target_version(uri, version, text, (3, 15))
    }

    pub fn new_with_target_version(
        uri: impl Into<String>,
        version: i64,
        text: impl Into<String>,
        target_version: (u8, u8),
    ) -> Self {
        let text = text.into();
        let parse = if target_version == (3, 15) {
            parse(&text)
        } else {
            parse_with_options(
                &text,
                ParserOptions { target_version },
            )
        };
        Self {
            uri: uri.into(),
            version,
            text,
            parse,
            target_version,
        }
    }

    pub fn from_bytes(
        uri: impl Into<String>,
        version: i64,
        bytes: &[u8],
    ) -> Result<Self, String> {
        let decoded = decode_source_bytes(bytes).map_err(|error| error.to_string())?;
        Ok(Self::new(uri, version, decoded.text))
    }

    pub fn uri(&self) -> &str {
        &self.uri
    }

    pub fn version(&self) -> i64 {
        self.version
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn target_version(&self) -> (u8, u8) {
        self.target_version
    }

    pub fn parse(&self) -> &Parse {
        &self.parse
    }

    pub fn diagnostics(&self) -> &[ParserDiagnostic] {
        self.parse.diagnostics()
    }

    pub fn is_current(&self, version: i64) -> bool {
        self.version == version
    }

    pub fn replace(
        &self,
        uri: impl Into<String>,
        version: i64,
        text: impl Into<String>,
    ) -> DocumentSnapshot {
        DocumentSnapshot::new_with_target_version(
            uri,
            version,
            text,
            self.target_version,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::DocumentSnapshot;

    #[test]
    fn snapshots_unicode_text_and_rowan_parse() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            7,
            "enamldef MainWindow(Window):\n    text = \"héllo 😀\"\n",
        );

        assert_eq!(snapshot.uri(), "file:///tmp/Main.enaml");
        assert_eq!(snapshot.version(), 7);
        assert_eq!(
            snapshot.text(),
            "enamldef MainWindow(Window):\n    text = \"héllo 😀\"\n"
        );
        assert_eq!(snapshot.parse().text(), snapshot.text());
        assert_eq!(snapshot.diagnostics(), snapshot.parse().diagnostics());
        assert!(snapshot.is_current(7));
    }

    #[test]
    fn decodes_coding_cookie_before_snapshotting() {
        let mut bytes = b"# -*- coding: latin-1 -*-\ntext = \"caf\xe9\"\n".to_vec();
        let snapshot = DocumentSnapshot::from_bytes(
            "file:///tmp/cafe.enaml",
            3,
            &mut bytes,
        )
        .unwrap();

        assert_eq!(snapshot.text(), "# -*- coding: latin-1 -*-\ntext = \"café\"\n");
        assert_eq!(snapshot.parse().text(), snapshot.text());
    }

    #[test]
    fn replacement_is_an_owned_independent_snapshot() {
        let first = DocumentSnapshot::new("file:///tmp/Main.enaml", 1, "value <<");
        let second = first.replace(
            "file:///tmp/Main.enaml",
            2,
            "value << source\n",
        );

        assert_eq!(first.version(), 1);
        assert_eq!(first.text(), "value <<");
        assert_eq!(second.version(), 2);
        assert_eq!(second.text(), "value << source\n");
        assert_ne!(first.text(), second.text());
    }

    #[test]
    fn malformed_parse_retains_stable_diagnostics() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            9,
            "enamldef Broken(\n",
        );

        assert_eq!(snapshot.parse().text(), snapshot.text());
        assert!(snapshot.parse().has_errors());
        assert_eq!(snapshot.diagnostics().len(), snapshot.parse().diagnostics().len());
    }
}
