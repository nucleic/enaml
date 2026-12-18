use enaml_parser::{Parse, ParserOptions, parse, parse_with_options};
use std::fmt;
use std::sync::Arc;

use crate::analysis::SnapshotAnalysis;
use crate::position::LineIndex;

#[salsa::db]
#[derive(Clone, Default)]
pub(crate) struct AnalysisDatabase {
    storage: salsa::Storage<Self>,
}

impl fmt::Debug for AnalysisDatabase {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AnalysisDatabase")
            .finish_non_exhaustive()
    }
}

#[salsa::db]
impl salsa::Database for AnalysisDatabase {}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct SourceProgram {
    pub(crate) text: Arc<String>,
    pub(crate) target_version: (u8, u8),
}

#[salsa::tracked(returns(clone), no_eq)]
pub(crate) fn parse_document(
    _db: &dyn salsa::Database,
    text: Arc<String>,
    target_version: (u8, u8),
) -> Arc<Parse> {
    Arc::new(if target_version == (3, 15) {
        parse(text.as_str())
    } else {
        parse_with_options(text.as_str(), ParserOptions { target_version })
    })
}

#[salsa::tracked(returns(clone))]
pub(crate) fn line_index(
    _db: &dyn salsa::Database,
    text: Arc<String>,
    _source_marker: (),
) -> Arc<LineIndex> {
    Arc::new(LineIndex::from_arc(text))
}

#[salsa::tracked(returns(clone), no_eq)]
pub(crate) fn syntax_index(
    db: &dyn salsa::Database,
    text: Arc<String>,
    target_version: (u8, u8),
) -> Arc<SnapshotAnalysis> {
    let parse = parse_document(db, Arc::clone(&text), target_version);
    let index = line_index(db, Arc::clone(&text), ());
    Arc::new(SnapshotAnalysis::build(&parse, &index))
}

pub(crate) fn source_program(text: String, target_version: (u8, u8)) -> SourceProgram {
    SourceProgram {
        text: Arc::new(text),
        target_version,
    }
}
