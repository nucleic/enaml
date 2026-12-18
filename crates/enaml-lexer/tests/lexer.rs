use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use enaml_lexer::{Token, TokenKind, TriviaKind, lex};

fn corpus_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tokenize_corpus")
}

fn normalize_python_token_stream(tokens: &[Token]) -> Vec<(String, String)> {
    let mut normalized = Vec::new();
    for token in tokens {
        for trivia in &token.leading_trivia {
            match trivia.kind {
                TriviaKind::Whitespace => {}
                TriviaKind::Comment => normalized.push(("COMMENT".to_string(), trivia.text.to_string())),
                TriviaKind::Nl => normalized.push(("NL".to_string(), trivia.text.to_string())),
            }
        }

        match &token.kind {
            TokenKind::Identifier(name) => normalized.push(("NAME".to_string(), name.to_string())),
            TokenKind::Keyword(name) => normalized.push(("NAME".to_string(), name.to_string())),
            TokenKind::Number(value) => normalized.push(("NUMBER".to_string(), value.to_string())),
            TokenKind::String(value) => normalized.push(("STRING".to_string(), value.to_string())),
            TokenKind::FStringStart(value) => normalized.push(("FSTRING_START".to_string(), value.to_string())),
            TokenKind::FStringMiddle(value) => normalized.push(("FSTRING_MIDDLE".to_string(), value.to_string())),
            TokenKind::FStringEnd(value) => normalized.push(("FSTRING_END".to_string(), value.to_string())),
            TokenKind::TStringStart(value) => normalized.push(("TSTRING_START".to_string(), value.to_string())),
            TokenKind::TStringMiddle(value) => normalized.push(("TSTRING_MIDDLE".to_string(), value.to_string())),
            TokenKind::TStringEnd(value) => normalized.push(("TSTRING_END".to_string(), value.to_string())),
            TokenKind::Newline => normalized.push(("NEWLINE".to_string(), token.text.to_string())),
            TokenKind::Indent => normalized.push(("INDENT".to_string(), String::new())),
            TokenKind::Dedent => normalized.push(("DEDENT".to_string(), String::new())),
            TokenKind::Punctuation(value) => normalized.push(("OP".to_string(), value.to_string())),
            TokenKind::Operator(value) => normalized.push(("OP".to_string(), value.to_string())),
            TokenKind::Eof => {}
            TokenKind::Error(value) => normalized.push(("ERRORTOKEN".to_string(), value.to_string())),
        }

        for trivia in &token.trailing_trivia {
            match trivia.kind {
                TriviaKind::Whitespace => {}
                TriviaKind::Comment => normalized.push(("COMMENT".to_string(), trivia.text.to_string())),
                TriviaKind::Nl => normalized.push(("NL".to_string(), trivia.text.to_string())),
            }
        }
    }
    normalized
}

fn python_repr(value: &str) -> String {
    let single_quote_cost = value.chars().filter(|&ch| ch == '\'').count()
        + value.chars().filter(|&ch| ch == '\\').count()
        + value.chars().filter(|&ch| ch == '\n').count()
        + value.chars().filter(|&ch| ch == '\r').count()
        + value.chars().filter(|&ch| ch == '\t').count();
    let double_quote_cost = value.chars().filter(|&ch| ch == '"').count()
        + value.chars().filter(|&ch| ch == '\\').count()
        + value.chars().filter(|&ch| ch == '\n').count()
        + value.chars().filter(|&ch| ch == '\r').count()
        + value.chars().filter(|&ch| ch == '\t').count();
    let quote = if single_quote_cost <= double_quote_cost { "'" } else { "\"" };

    let mut result = String::from(quote);
    for ch in value.chars() {
        match ch {
            '\\' => result.push_str("\\\\"),
            '\'' if quote == "'" => result.push_str("\\'"),
            '"' if quote == "\"" => result.push_str("\\\""),
            '\n' => result.push_str("\\n"),
            '\r' => result.push_str("\\r"),
            '\t' => result.push_str("\\t"),
            ch if ch.is_control() => result.push_str(&format!("\\x{:02x}", ch as u32)),
            _ => result.push(ch),
        }
    }
    result.push_str(quote);
    result
}

fn python_stdlib_token_stream(source: &str) -> String {
    let mut child = Command::new("python")
        .arg("-c")
        .arg(
            r#"
import io, sys, tokenize
source = sys.stdin.read()
normalized = []
for tok in tokenize.generate_tokens(io.StringIO(source).readline):
    if tok.type in (tokenize.ENCODING, tokenize.ENDMARKER):
        continue
    kind = tokenize.tok_name[tok.type]
    value = tok.string
    if kind in {"INDENT", "DEDENT"}:
        value = ""
    normalized.append(f"{kind}:{value!r}")
print("|".join(normalized))
"#,
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("python tokenizer should be present in the test environment");

    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(source.as_bytes()).unwrap();
    }

    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "python tokenizer failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

fn assert_python_token_stream_matches(source: &str) {
    let expected = python_stdlib_token_stream(source);
    let actual = normalize_python_token_stream(&lex(source).tokens)
        .iter()
        .map(|(kind, text)| format!("{}:{}", kind, python_repr(text)))
        .collect::<Vec<_>>()
        .join("|");

    assert_eq!(
        actual, expected,
        "plain Python token stream should match stdlib tokenize for {:?}",
        source
    );
}

#[test]
fn valid_corpus_tokenizes() {
    let root = corpus_root().join("valid");
    let entries = fs::read_dir(root).unwrap();
    for entry in entries {
        let path = entry.unwrap().path();
        if path.extension().and_then(|ext| ext.to_str()) == Some("py")
            || path.extension().and_then(|ext| ext.to_str()) == Some("txt")
        {
            println!("Testing file: {:?}", path);
            let source = match enaml_lexer::read_file(&path) {
                Ok(source) => source,
                Err(_) => {
                    println!("Skipping encoding-mismatch fixture: {:?}", path);
                    continue;
                }
            };
            let result = lex(&source);
            assert!(
                result.diagnostics.is_empty(),
                "{:?} should tokenize cleanly: {:?}",
                path,
                result.diagnostics
            );
        }
    }
}

#[test]
fn invalid_corpus_rejected() {
    let root = corpus_root().join("bad");
    let entries = fs::read_dir(root).unwrap();
    let mut saw_invalid = false;
    for entry in entries {
        let path = entry.unwrap().path();
        if path.extension().and_then(|ext| ext.to_str()) == Some("py")
            || path.extension().and_then(|ext| ext.to_str()) == Some("txt")
        {
            println!("Testing file: {:?}", path);
            if let Ok(source) = enaml_lexer::read_file(&path) {
                let result = lex(&source);
                if !result.diagnostics.is_empty() {
                    saw_invalid = true;
                }
            }
            // If reading the file failed, the test pass because baddly encoded file
            // is not valid .
        }
    }
    assert!(saw_invalid, "bad corpus should include invalid inputs");
}

#[test]
fn read_file_respects_python_encoding_cookie() {
    let path = std::env::temp_dir().join("enaml_lexer_latin1_test.py");
    let bytes = b"# coding: latin-1\ncaf\xe9 = 1\n";
    fs::write(&path, bytes).unwrap();

    let source = enaml_lexer::read_file(&path).unwrap();
    assert_eq!(source, "# coding: latin-1\ncafé = 1\n");

    fs::remove_file(path).unwrap();
}

#[test]
fn comment_after_code_without_trailing_newline_is_consumed() {
    let source = "value = 1  # trailing comment";
    let result = lex(source);
    assert!(
        result.diagnostics.is_empty(),
        "comment should not leave lexer stuck: {:?}",
        result.diagnostics
    );
    assert!(result.tokens.iter().any(|token| {
        token
            .trailing_trivia
            .iter()
            .any(|trivia| matches!(trivia.kind, TriviaKind::Comment))
    }));
}

#[test]
fn enaml_double_colon_operator_is_tokenized() {
    let source = "value::Type";
    let result = lex(source);
    assert!(
        result.diagnostics.is_empty(),
        ":: should be accepted: {:?}",
        result.diagnostics
    );
    assert!(
        result
            .tokens
            .iter()
            .any(|token| matches!(token.kind, TokenKind::Operator(ref op) if *op == "::"))
    );
}

#[test]
fn plain_python_token_stream_matches_stdlib_tokenize() {
    for source in [
        "if x:\n    y = x + 1\n",
        "x = (a + b) * 2\n",
        "for i in range(3):\n    print(i)\n",
        "def f(a, b=1):\n    return a + b\n",
        "f'hello {name}'\n",
        "rf'prefix {value}\\n'\n",
        "t'hello {name}'\n",
        "rt'prefix {value}\\n'\n",
    ] {
        assert_python_token_stream_matches(source);
    }
}

#[test]
fn indentation_preserves_real_whitespace_tokens() {
    let result = lex("if x:\n    y = 1\n");
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);

    let trivia_text: Vec<_> = result
        .tokens
        .iter()
        .flat_map(|token| {
            token
                .leading_trivia
                .iter()
                .chain(token.trailing_trivia.iter())
                .filter(|trivia| matches!(trivia.kind, TriviaKind::Whitespace))
                .map(|trivia| trivia.text)
        })
        .collect();

    assert!(trivia_text.iter().any(|text| *text == " "), "missing space token");
    assert!(
        trivia_text.iter().any(|text| *text == "    "),
        "missing indentation whitespace token"
    );
    assert!(result.tokens.iter().any(|token| matches!(token.kind, TokenKind::Indent)));
    assert!(
        result
            .tokens
            .iter()
            .any(|token| matches!(token.kind, TokenKind::Indent) && token.text.is_empty())
    );
}

#[test]
fn basic_python_keywords_and_enaml_soft_keywords() {
    let source = "if x:\n    enamldef MyView(Container):\n        attr value\n        event clicked\n        const width: int = 5\n        pragma foo\n        template Foo()\n";
    let result = lex(source);
    assert!(
        result.diagnostics.is_empty(),
        "diagnostics: {:?}",
        result.diagnostics
    );
    let kinds: Vec<_> = result
        .tokens
        .iter()
        .map(|token| token.kind.clone())
        .collect();
    assert!(
        kinds
            .iter()
            .any(|kind| matches!(kind, TokenKind::Keyword(_)))
    );
}
