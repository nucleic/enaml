use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use tower_lsp::lsp_types::TextDocumentContentChangeEvent;

use crate::database::AnalysisDatabase;
use crate::snapshot::DocumentSnapshot;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocumentStoreError {
    ClosedDocument,
    IncrementalChangeUnsupported,
}

impl std::fmt::Display for DocumentStoreError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ClosedDocument => write!(formatter, "document is closed"),
            Self::IncrementalChangeUnsupported => {
                write!(formatter, "incremental text changes are not implemented")
            }
        }
    }
}

impl std::error::Error for DocumentStoreError {}

#[derive(Debug, Clone)]
pub struct DocumentStore {
    documents: HashMap<String, DocumentSnapshot>,
    target_version: (u8, u8),
    database: Arc<Mutex<AnalysisDatabase>>,
}

impl Default for DocumentStore {
    fn default() -> Self {
        Self {
            documents: HashMap::new(),
            target_version: (3, 15),
            database: Arc::new(Mutex::new(AnalysisDatabase::default())),
        }
    }
}

impl DocumentStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_target_version(mut self, target_version: (u8, u8)) -> Self {
        self.target_version = target_version;
        self
    }

    pub fn set_target_version(&mut self, target_version: (u8, u8)) {
        self.target_version = target_version;
    }

    pub fn retarget_documents(
        &mut self,
        target_version: (u8, u8),
    ) -> Vec<(String, DocumentSnapshot)> {
        if self.target_version == target_version {
            return Vec::new();
        }
        self.target_version = target_version;
        let snapshots = self.documents.values().cloned().collect::<Vec<_>>();
        let mut retargeted = Vec::new();
        for snapshot in snapshots {
            let uri = snapshot.uri().to_string();
            if snapshot.target_version() == target_version {
                continue;
            }
            let version = snapshot.version();
            let text = snapshot.text().to_string();
            let retargeted_snapshot = DocumentSnapshot::new_in_database(
                self.database.clone(),
                &uri,
                version,
                text,
                target_version,
            );
            self.documents
                .insert(uri.clone(), retargeted_snapshot.clone());
            retargeted.push((uri, retargeted_snapshot));
        }
        retargeted
    }

    pub fn target_version(&self) -> (u8, u8) {
        self.target_version
    }

    pub fn snapshot(
        &self,
        uri: impl Into<String>,
        version: i64,
        text: impl Into<String>,
    ) -> DocumentSnapshot {
        DocumentSnapshot::new_in_database(
            Arc::clone(&self.database),
            uri,
            version,
            text,
            self.target_version,
        )
    }

    pub fn open_snapshot(&mut self, snapshot: DocumentSnapshot) -> bool {
        let uri = snapshot.uri().to_string();
        if let Some(current) = self.documents.get(&uri)
            && current.version() > snapshot.version()
        {
            return false;
        }
        self.documents.insert(uri, snapshot);
        true
    }

    pub fn change_snapshot(&mut self, snapshot: DocumentSnapshot) -> bool {
        let uri = snapshot.uri().to_string();
        if let Some(current) = self.documents.get(&uri)
            && current.version() >= snapshot.version()
        {
            return false;
        }
        if !self.documents.contains_key(&uri) {
            return false;
        }
        self.documents.insert(uri, snapshot);
        true
    }

    pub fn open(&mut self, uri: impl AsRef<str>, version: i32, text: impl Into<String>) -> bool {
        let uri = uri.as_ref();
        if let Some(current) = self.documents.get(uri)
            && current.version() > i64::from(version)
        {
            return false;
        }

        let snapshot = self.snapshot(uri, i64::from(version), text);
        self.documents.insert(uri.to_string(), snapshot);
        true
    }

    pub fn change(
        &mut self,
        uri: impl AsRef<str>,
        version: i32,
        changes: &[TextDocumentContentChangeEvent],
    ) -> Result<bool, DocumentStoreError> {
        let uri = uri.as_ref();
        let current = match self.documents.get(uri) {
            Some(current) => current,
            None => return Err(DocumentStoreError::ClosedDocument),
        };
        if current.version() >= i64::from(version) {
            return Ok(false);
        }

        if changes.is_empty() {
            return Ok(false);
        }

        let mut text = None;
        for change in changes {
            if change.range.is_some() {
                return Err(DocumentStoreError::IncrementalChangeUnsupported);
            }
            text = Some(change.text.clone());
        }

        let text = text.ok_or(DocumentStoreError::IncrementalChangeUnsupported)?;
        let snapshot = self.snapshot(uri, i64::from(version), text);
        self.documents.insert(uri.to_string(), snapshot);
        Ok(true)
    }

    pub fn close(&mut self, uri: impl AsRef<str>) -> bool {
        self.documents.remove(uri.as_ref()).is_some()
    }

    pub fn get(&self, uri: impl AsRef<str>) -> Option<&DocumentSnapshot> {
        self.documents.get(uri.as_ref())
    }

    pub fn contains(&self, uri: impl AsRef<str>) -> bool {
        self.documents.contains_key(uri.as_ref())
    }

    pub fn len(&self) -> usize {
        self.documents.len()
    }

    pub fn is_empty(&self) -> bool {
        self.documents.is_empty()
    }

    pub fn snapshots(&self) -> Vec<(String, DocumentSnapshot)> {
        self.documents
            .iter()
            .map(|(uri, snapshot)| (uri.clone(), snapshot.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::DocumentStore;
    use tower_lsp::lsp_types::TextDocumentContentChangeEvent;

    fn full_change(text: &str) -> TextDocumentContentChangeEvent {
        TextDocumentContentChangeEvent {
            range: None,
            range_length: None,
            text: text.to_string(),
        }
    }

    #[test]
    fn open_change_and_close_replace_parse_and_remove() {
        let mut store = DocumentStore::new();
        assert!(store.open("file:///Main.enaml", 1, "value <<"));
        assert_eq!(store.get("file:///Main.enaml").unwrap().text(), "value <<");

        assert!(
            store
                .change("file:///Main.enaml", 2, &[full_change("value << source\n")],)
                .unwrap()
        );
        assert_eq!(
            store.get("file:///Main.enaml").unwrap().text(),
            "value << source\n"
        );

        assert!(store.close("file:///Main.enaml"));
        assert!(!store.contains("file:///Main.enaml"));
        assert!(store.get("file:///Main.enaml").is_none());
    }

    #[test]
    fn out_of_order_open_and_change_are_ignored() {
        let mut store = DocumentStore::new();
        store.open("file:///Main.enaml", 5, "newest");
        assert!(!store.open("file:///Main.enaml", 4, "older"));
        assert_eq!(store.get("file:///Main.enaml").unwrap().text(), "newest");

        assert!(
            !store
                .change("file:///Main.enaml", 5, &[full_change("same")])
                .unwrap()
        );
        assert_eq!(store.get("file:///Main.enaml").unwrap().text(), "newest");
    }

    #[test]
    fn closed_document_cannot_be_changed_or_queried() {
        let mut store = DocumentStore::new();
        assert!(
            store
                .change("file:///Closed.enaml", 1, &[full_change("text")],)
                .is_err()
        );
        assert!(store.get("file:///Closed.enaml").is_none());
    }

    #[test]
    fn retargeting_reparses_the_same_document_identity() {
        let mut store = DocumentStore::new();
        store.open("file:///Main.enaml", 7, "type Alias = int\n");
        assert_eq!(
            store.get("file:///Main.enaml").unwrap().target_version(),
            (3, 15)
        );

        let retargeted = store.retarget_documents((3, 12));
        assert_eq!(retargeted.len(), 1);
        assert_eq!(retargeted[0].1.target_version(), (3, 12));
        assert_eq!(store.target_version(), (3, 12));
    }

    #[test]
    fn snapshots_share_cached_queries_for_equal_source() {
        let store = DocumentStore::new();
        let first = store.snapshot(
            "file:///First.enaml",
            1,
            "enamldef Main(Window):\n    pass\n",
        );
        let second = store.snapshot(
            "file:///Second.enaml",
            2,
            "enamldef Main(Window):\n    pass\n",
        );

        assert!(std::ptr::eq(first.parse(), second.parse()));
        assert!(std::ptr::eq(first.line_index(), second.line_index()));
        assert!(std::ptr::eq(first.analysis(), second.analysis()));
    }

    #[test]
    fn equal_source_shares_classification_signature() {
        let store = DocumentStore::new();
        let first = store.snapshot("file:///First.enaml", 1, "value = 1\n");
        let second = store.snapshot("file:///Second.enaml", 1, "value = 1\n");

        let first_signature = crate::semantic_tokens::semantic_classification_signature(&first);
        let second_signature = crate::semantic_tokens::semantic_classification_signature(&second);
        assert_eq!(first_signature, second_signature);
        assert!(std::ptr::eq(
            first.classification_signature().unwrap(),
            second.classification_signature().unwrap()
        ));
    }

    #[test]
    fn equal_source_shares_semantic_token_records() {
        let store = DocumentStore::new();
        let first = store.snapshot("file:///First.enaml", 1, "value = 1\n");
        let second = store.snapshot("file:///Second.enaml", 9, "value = 1\n");

        let first_tokens = crate::semantic_tokens::full_semantic_tokens(&first);
        let first_records = first.analysis().semantic_tokens().unwrap();
        let second_tokens = crate::semantic_tokens::full_semantic_tokens(&second);
        let second_records = second.analysis().semantic_tokens().unwrap();

        assert_eq!(first_tokens.data, second_tokens.data);
        assert_eq!(first_tokens.result_id.as_deref(), Some("1"));
        assert_eq!(second_tokens.result_id.as_deref(), Some("9"));
        assert!(std::ptr::eq(
            first_records.as_ptr(),
            second_records.as_ptr()
        ));
    }

    #[test]
    fn changed_source_invalidates_parse_and_analysis_but_not_other_files() {
        let store = DocumentStore::new();
        let original = store.snapshot("file:///Main.enaml", 1, "value = 1\n");
        let unrelated = store.snapshot("file:///Other.enaml", 1, "other = 2\n");
        let changed = store.snapshot("file:///Main.enaml", 2, "value = 3\n");

        assert!(std::ptr::eq(
            store
                .snapshot("file:///Other.enaml", 2, "other = 2\n")
                .analysis(),
            unrelated.analysis()
        ));
        assert!(!std::ptr::eq(original.parse(), changed.parse()));
        assert!(!std::ptr::eq(original.analysis(), changed.analysis()));
    }

    #[test]
    fn target_change_reuses_only_target_independent_queries() {
        let mut store = DocumentStore::new();
        let original = store.snapshot("file:///Main.enaml", 1, "value = 1\n");
        store.set_target_version((3, 12));
        let retargeted = store.snapshot("file:///Main.enaml", 2, "value = 1\n");

        assert!(std::ptr::eq(original.line_index(), retargeted.line_index()));
        assert!(!std::ptr::eq(original.parse(), retargeted.parse()));
        assert!(!std::ptr::eq(original.analysis(), retargeted.analysis()));
    }

    #[test]
    fn incremental_changes_are_explicitly_rejected() {
        let mut store = DocumentStore::new();
        store.open("file:///Main.enaml", 1, "text");
        let change = tower_lsp::lsp_types::TextDocumentContentChangeEvent {
            range: Some(tower_lsp::lsp_types::Range {
                start: tower_lsp::lsp_types::Position::new(0, 0),
                end: tower_lsp::lsp_types::Position::new(0, 1),
            }),
            range_length: None,
            text: "T".to_string(),
        };

        assert!(store.change("file:///Main.enaml", 2, &[change]).is_err());
    }
}
