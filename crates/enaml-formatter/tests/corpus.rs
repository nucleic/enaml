use enaml_formatter::format;
use std::fs;
use std::path::{Path, PathBuf};

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn collect_files(directory: &Path, extension: &str, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_files(&path, extension, files);
        } else if path.extension().and_then(|extension| extension.to_str()) == Some(extension) {
            files.push(path);
        }
    }
}

fn assert_corpus(directory: &str, extension: &str) {
    let root = repository();
    let mut files = Vec::new();
    collect_files(&root.join(directory), extension, &mut files);
    let mut failures = Vec::new();

    for path in files {
        let Ok(source) = fs::read_to_string(&path) else {
            continue;
        };
        let formatted = match format(&source) {
            Ok(formatted) => formatted,
            Err(error) => {
                failures.push(format!("{}: {error}", path.display()));
                continue;
            }
        };
        let reparsed = enaml_parser::parse(&formatted);
        if reparsed.has_errors() {
            failures.push(format!(
                "{}: formatted output did not parse: {:?}",
                path.display(),
                reparsed.diagnostics()
            ));
            continue;
        }
        match format(&formatted) {
            Ok(second) if second == formatted => {}
            Ok(_) => failures.push(format!("{}: not idempotent", path.display())),
            Err(error) => failures.push(format!("{}: second pass failed: {error}", path.display())),
        }
    }

    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn python_corpus_formats_and_is_idempotent() {
    assert_corpus("tests/core/parser/valid/python", "py");
}

#[test]
fn enaml_corpus_formats_and_is_idempotent() {
    assert_corpus("tests/core/parser/valid/enaml", "enaml");
}
