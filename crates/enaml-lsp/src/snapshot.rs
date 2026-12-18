use enaml_lexer::decode_source_bytes;
use enaml_parser::{Parse, ParserDiagnostic};
use std::sync::{Arc, Mutex, OnceLock};

use crate::{
    LineIndex,
    analysis::SnapshotAnalysis,
    database::{
        AnalysisDatabase, SourceProgram, line_index, parse_document, source_program, syntax_index,
    },
};

#[derive(Debug, Clone)]
pub struct DocumentSnapshot {
    uri: String,
    version: i64,
    text: String,
    target_version: (u8, u8),
    database: Arc<Mutex<AnalysisDatabase>>,
    source: SourceProgram,
    parse_result: Arc<OnceLock<Arc<Parse>>>,
    analysis_result: Arc<OnceLock<Arc<SnapshotAnalysis>>>,
    line_index_result: Arc<OnceLock<Arc<LineIndex>>>,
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
        Self::new_in_database(
            Arc::new(Mutex::new(AnalysisDatabase::default())),
            uri,
            version,
            text,
            target_version,
        )
    }

    pub(crate) fn new_in_database(
        database: Arc<Mutex<AnalysisDatabase>>,
        uri: impl Into<String>,
        version: i64,
        text: impl Into<String>,
        target_version: (u8, u8),
    ) -> Self {
        let text = text.into();
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text).to_string();
        let source = source_program(text.clone(), target_version);
        Self {
            uri: uri.into(),
            version,
            text,
            target_version,
            database,
            source,
            parse_result: Arc::new(OnceLock::new()),
            analysis_result: Arc::new(OnceLock::new()),
            line_index_result: Arc::new(OnceLock::new()),
        }
    }

    pub fn from_bytes(uri: impl Into<String>, version: i64, bytes: &[u8]) -> Result<Self, String> {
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
        self.parse_result
            .get_or_init(|| {
                let database = self
                    .database
                    .lock()
                    .expect("analysis database poisoned during parse");
                parse_document(
                    &*database,
                    Arc::clone(&self.source.text),
                    self.source.target_version,
                )
            })
            .as_ref()
    }

    pub fn analysis(&self) -> &SnapshotAnalysis {
        self.analysis_result
            .get_or_init(|| {
                let database = self
                    .database
                    .lock()
                    .expect("analysis database poisoned during analysis");
                syntax_index(
                    &*database,
                    Arc::clone(&self.source.text),
                    self.source.target_version,
                )
            })
            .as_ref()
    }

    pub fn line_index(&self) -> &LineIndex {
        self.line_index_result
            .get_or_init(|| {
                let database = self
                    .database
                    .lock()
                    .expect("analysis database poisoned during line indexing");
                line_index(&*database, Arc::clone(&self.source.text), ())
            })
            .as_ref()
    }

    pub fn classification_signature(&self) -> Option<&String> {
        self.analysis().classification_signature()
    }

    pub fn set_classification_signature(&self, signature: String) -> &String {
        self.analysis().set_classification_signature(signature)
    }

    pub(crate) fn with_database<T>(
        &self,
        query: impl FnOnce(&dyn salsa::Database, Arc<String>, (u8, u8)) -> T,
    ) -> T {
        let database = self
            .database
            .lock()
            .expect("analysis database poisoned during query");
        query(
            &*database,
            Arc::clone(&self.source.text),
            self.source.target_version,
        )
    }

    pub fn diagnostics(&self) -> &[ParserDiagnostic] {
        self.parse().diagnostics()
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
        DocumentSnapshot::new_in_database(
            self.database.clone(),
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
        let bytes = b"# -*- coding: latin-1 -*-\ntext = \"caf\xe9\"\n".to_vec();
        let snapshot = DocumentSnapshot::from_bytes("file:///tmp/cafe.enaml", 3, &bytes).unwrap();

        assert_eq!(
            snapshot.text(),
            "# -*- coding: latin-1 -*-\ntext = \"café\"\n"
        );
        assert_eq!(snapshot.parse().text(), snapshot.text());
    }

    #[test]
    fn snapshot_analysis_is_cached_and_iterates_once() {
        let source = (0..1000)
            .map(|index| format!("enamldef View{index}(Window):\n    pass\n"))
            .collect::<String>();
        let snapshot = DocumentSnapshot::new("file:///tmp/Large.enaml", 1, source);
        let cloned = snapshot.clone();

        assert!(std::ptr::eq(snapshot.analysis(), cloned.analysis()));
        assert!(std::ptr::eq(snapshot.parse(), cloned.parse()));
        assert!(std::ptr::eq(snapshot.line_index(), cloned.line_index()));
        assert_eq!(snapshot.analysis().declaration_count(), 1000);
        assert_eq!(
            snapshot.analysis().token_iteration_count(),
            snapshot.analysis().tokens().len()
        );
        let counters = snapshot.analysis().symbol_table().construction_counters;
        assert_eq!(counters.red_roots_constructed, 1);
        assert_eq!(counters.node_passes, 1);
        assert_eq!(counters.token_passes, 1);
    }

    #[test]
    fn replacement_is_an_owned_independent_snapshot() {
        let first = DocumentSnapshot::new("file:///tmp/Main.enaml", 1, "value <<");
        let second = first.replace("file:///tmp/Main.enaml", 2, "value << source\n");

        assert_eq!(first.version(), 1);
        assert_eq!(first.text(), "value <<");
        assert_eq!(second.version(), 2);
        assert_eq!(second.text(), "value << source\n");
        assert_ne!(first.text(), second.text());
    }

    #[test]
    fn leading_bom_is_removed_before_rowan_and_position_conversion() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/bom.enaml",
            12,
            "\u{feff}enamldef Main(Window):\r\n    attr title: str\r\n",
        );
        assert_eq!(
            snapshot.text(),
            "enamldef Main(Window):\r\n    attr title: str\r\n"
        );
        assert_eq!(snapshot.parse().text(), snapshot.text());
        assert!(!snapshot.text().starts_with('\u{feff}'));
    }

    #[test]
    fn malformed_parse_retains_stable_diagnostics() {
        let snapshot = DocumentSnapshot::new("file:///tmp/Main.enaml", 9, "enamldef Broken(\n");

        assert_eq!(snapshot.parse().text(), snapshot.text());
        assert!(snapshot.parse().has_errors());
        assert_eq!(
            snapshot.diagnostics().len(),
            snapshot.parse().diagnostics().len()
        );
    }

    #[test]
    fn bom_pep263_unicode_and_crlf_inputs_round_trip() {
        let bom_utf8 = [
            0xef, 0xbb, 0xbf, b'e', b'n', b'a', b'm', b'l', b'd', b'e', b'f', b' ', b'M', b'a',
            b'i', b'n', b'(', b'W', b'i', b'n', b'd', b'o', b'w', b')', b':', b'\r', b'\n', b' ',
            b' ', b'a', b't', b't', b'r', b' ', b't', b'i', b't', b'l', b'e', b':', b' ', b'\"',
            0xf0, 0x9f, 0x98, 0x80, b'\"', b'\r', b'\n',
        ];
        let snapshot =
            DocumentSnapshot::from_bytes("file:///tmp/bom.enaml", 10, &bom_utf8).unwrap();
        assert!(snapshot.text().starts_with("enamldef"));
        assert!(snapshot.text().contains('\r'));
        assert!(snapshot.text().contains('\n'));

        let pep263 = b"# -*- coding: latin-1 -*-\ntext = \"caf\xe9\"\n";
        let snapshot =
            DocumentSnapshot::from_bytes("file:///tmp/pep263.enaml", 11, pep263).unwrap();
        assert!(snapshot.text().contains("café"));
    }
}
