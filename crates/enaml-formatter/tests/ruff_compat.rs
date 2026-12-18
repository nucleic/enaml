use enaml_formatter::format;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

const RUFF_VERSION: &str = "0.17.0";

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn ruff() -> Command {
    let mut command = Command::new("python");
    command.args(["-m", "ruff"]);
    command
}

#[test]
fn representative_python_semantics_match_pinned_ruff() {
    let version = ruff().arg("--version").output();
    let Ok(version) = version else {
        return;
    };
    assert!(version.status.success());
    assert_eq!(
        String::from_utf8(version.stdout).unwrap().trim(),
        format!("ruff {RUFF_VERSION}")
    );

    for relative in [
        "call.py",
        "expressions/binary_operators.py",
        "statements/if_statement.py",
        "function_def/basic_and_annotations.py",
        "function_def/variadic_parameters.py",
        "classes/keyword_bases.py",
        "advanced_decorators/subscription_decorator.py",
        "imports/relative_import_statement.py",
        "pattern_matching/class_match_args.py",
        "fstrings/simple_replacement.py",
    ] {
        let path = repository()
            .join("tests/core/parser/valid/python")
            .join(relative);
        let source = fs::read_to_string(&path).unwrap();
        let expected = ruff()
            .args([
                "format",
                "--stdin-filename",
                path.file_name().unwrap().to_str().unwrap(),
                "-",
            ])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn();
        let mut expected = expected.unwrap();
        use std::io::Write;
        expected
            .stdin
            .take()
            .unwrap()
            .write_all(source.as_bytes())
            .unwrap();
        let expected = expected.wait_with_output().unwrap();
        assert!(
            expected.status.success(),
            "{}: {}",
            path.display(),
            String::from_utf8_lossy(&expected.stderr)
        );
        assert_eq!(
            format(&source).unwrap(),
            String::from_utf8(expected.stdout).unwrap(),
            "{}",
            path.display()
        );
    }
}
