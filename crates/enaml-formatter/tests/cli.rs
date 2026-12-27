use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_enaml-format")
}

fn temporary_directory() -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("enaml-formatter-{}-{unique}", std::process::id()))
}

#[test]
fn stdin_defaults_to_formatted_stdout() {
    let mut child = Command::new(binary())
        .arg("--stdin-filename=Main.enaml")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"enamldef Main(Window):\n    text<<model.title\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        output.stdout,
        b"enamldef Main(Window):\n    text << model.title\n"
    );
}

#[test]
fn stdin_preserves_crlf_newlines() {
    let mut child = Command::new(binary())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"value=1\r\nnext_value=2\r\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"value = 1\r\nnext_value = 2\r\n");
}

#[test]
fn check_diff_write_and_invalid_input_are_safe() {
    let directory = temporary_directory();
    let nested = directory.join("nested");
    fs::create_dir_all(&nested).unwrap();
    let source = directory.join("view.enaml");
    let nested_source = nested.join("helper.py");
    let invalid = directory.join("invalid.enaml");
    fs::write(&source, b"value=1\n").unwrap();
    fs::write(&nested_source, b"result=func(a=1)\n").unwrap();
    fs::write(&invalid, b"if value\n").unwrap();

    let checked = Command::new(binary())
        .arg("--check")
        .arg(&source)
        .output()
        .unwrap();
    assert_eq!(checked.status.code(), Some(1));
    assert_eq!(fs::read(&source).unwrap(), b"value=1\n");

    let diff = Command::new(binary())
        .arg("--diff")
        .arg(&source)
        .output()
        .unwrap();
    assert!(diff.status.success());
    assert!(String::from_utf8(diff.stdout).unwrap().contains("-value=1"));

    let invalid_write = Command::new(binary())
        .arg("--write")
        .arg(&invalid)
        .output()
        .unwrap();
    assert_eq!(invalid_write.status.code(), Some(2));
    assert_eq!(fs::read(&invalid).unwrap(), b"if value\n");

    let write = Command::new(binary())
        .arg("--write")
        .arg(&directory)
        .output()
        .unwrap();
    assert_eq!(
        write.status.code(),
        Some(2),
        "{}",
        String::from_utf8_lossy(&write.stderr)
    );
    assert_eq!(fs::read(&source).unwrap(), b"value=1\n");

    fs::remove_file(&invalid).unwrap();
    let write = Command::new(binary())
        .arg("--write")
        .arg(&directory)
        .output()
        .unwrap();
    assert!(write.status.success(), "{write:?}");
    assert_eq!(fs::read(&source).unwrap(), b"value = 1\n");
    assert_eq!(fs::read(&nested_source).unwrap(), b"result = func(a=1)\n");
    fs::remove_dir_all(directory).unwrap();
}
