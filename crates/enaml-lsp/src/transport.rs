use std::io::{BufRead, BufReader, Read, Write};

use lsp_types::{
    DidChangeTextDocumentParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams,
    InitializeParams, InitializedParams,
};
use serde_json::{Value, json};

use crate::protocol::{ProtocolError, ProtocolServer};

#[derive(Debug, Clone, PartialEq, Eq)]
enum FramingError {
    MissingSeparator,
    InvalidHeader(String),
    InvalidContentLength(String),
    BodyTooShort,
    Utf8(String),
}

impl std::fmt::Display for FramingError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingSeparator => write!(formatter, "missing header separator"),
            Self::InvalidHeader(line) => write!(formatter, "invalid header: {line}"),
            Self::InvalidContentLength(value) => {
                write!(formatter, "invalid Content-Length: {value}")
            }
            Self::BodyTooShort => write!(formatter, "body ended before Content-Length"),
            Self::Utf8(error) => write!(formatter, "body is not UTF-8: {error}"),
        }
    }
}

fn read_message<R: Read>(
    reader: &mut BufReader<R>,
) -> Result<Option<String>, FramingError> {
    let mut content_length: Option<usize> = None;
    let mut saw_header = false;

    loop {
        let mut line = String::new();
        let bytes = reader
            .read_line(&mut line)
            .map_err(|error| FramingError::InvalidHeader(error.to_string()))?;
        if bytes == 0 {
            if saw_header {
                return Err(FramingError::MissingSeparator);
            }
            return Ok(None);
        }

        saw_header = true;
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }

        let (name, value) = trimmed
            .split_once(':')
            .ok_or_else(|| FramingError::InvalidHeader(trimmed.to_string()))?;
        if name.eq_ignore_ascii_case("content-length") {
            let value = value.trim();
            let length = value
                .parse::<usize>()
                .map_err(|_| FramingError::InvalidContentLength(value.to_string()))?;
            if length == 0 {
                return Err(FramingError::InvalidContentLength(value.to_string()));
            }
            content_length = Some(length);
        }
    }

    let length = content_length
        .ok_or_else(|| FramingError::InvalidHeader("missing Content-Length".to_string()))?;
    let mut body = vec![0u8; length];
    reader
        .read_exact(&mut body)
        .map_err(|_| FramingError::BodyTooShort)?;
    let body = String::from_utf8(body)
        .map_err(|error| FramingError::Utf8(error.to_string()))?;
    Ok(Some(body))
}

fn write_message<W: Write>(writer: &mut W, message: &Value) -> std::io::Result<()> {
    let body = serde_json::to_vec(message).map_err(std::io::Error::other)?;
    write!(
        writer,
        "Content-Length: {}\r\n\r\n",
        body.len()
    )?;
    writer.write_all(&body)?;
    writer.flush()
}

fn id_for(message: &Value) -> Option<Value> {
    message.get("id").cloned()
}

fn is_notification(message: &Value) -> bool {
    message.get("id").is_none()
}

fn error_response(id: Option<Value>, code: i32, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message.into(),
        }
    })
}

fn protocol_error_response(id: Option<Value>, error: ProtocolError) -> Value {
    error_response(id, error.code, error.message)
}

fn handle_message(
    server: &mut ProtocolServer,
    message: Value,
) -> (Option<Value>, Option<Value>) {
    let id = id_for(&message);
    if message.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return (
            id.clone(),
            Some(error_response(id.clone(), -32600, "invalid JSON-RPC request")),
        );
    }

    let method = match message.get("method").and_then(Value::as_str) {
        Some(method) => method,
        None => {
            return (
                id.clone(),
                Some(error_response(id.clone(), -32600, "invalid JSON-RPC request")),
            );
        }
    };

    match method {
        "initialize" => match server.initialize(InitializeParams::default()) {
            Ok(result) => (
                id.clone(),
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": id.clone(),
                    "result": result,
                })),
            ),
            Err(error) => (
                id.clone(),
                Some(protocol_error_response(id.clone(), error)),
            ),
        },
        "initialized" => match server.initialized(InitializedParams {}) {
            Ok(_) => (id.clone(), None),
            Err(error) => (
                id.clone(),
                Some(protocol_error_response(id.clone(), error)),
            ),
        },
        "shutdown" => match server.shutdown() {
            Ok(_) => (
                id.clone(),
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": id.clone(),
                    "result": null,
                })),
            ),
            Err(error) => (
                id.clone(),
                Some(protocol_error_response(id.clone(), error)),
            ),
        },
        "textDocument/didOpen" => {
            if let Ok(params) =
                serde_json::from_value::<DidOpenTextDocumentParams>(
                    message.get("params").cloned().unwrap_or(json!({}))
                )
            {
                let _ = server.did_open(params);
            }
            (id.clone(), None)
        }
        "textDocument/didChange" => {
            if let Ok(params) =
                serde_json::from_value::<DidChangeTextDocumentParams>(
                    message.get("params").cloned().unwrap_or(json!({}))
                )
            {
                let _ = server.did_change(params);
            }
            (id.clone(), None)
        }
        "textDocument/didClose" => {
            if let Ok(params) =
                serde_json::from_value::<DidCloseTextDocumentParams>(
                    message.get("params").cloned().unwrap_or(json!({}))
                )
            {
                let _ = server.did_close(params);
            }
            (id.clone(), None)
        }
        "textDocument/semanticTokens/full" => {
            let uri = message
                .get("params")
                .and_then(|params| params.get("textDocument"))
                .and_then(|document| document.get("uri"))
                .and_then(Value::as_str);
            match uri.and_then(|uri| server.full_semantic_tokens(uri)) {
                Some(tokens) => (
                    id.clone(),
                    Some(json!({
                        "jsonrpc": "2.0",
                        "id": id.clone(),
                        "result": tokens,
                    })),
                ),
                None => (
                    id.clone(),
                    Some(error_response(
                        id.clone(),
                        -32602,
                        "document is not open",
                    )),
                ),
            }
        }
        "exit" => (id.clone(), None),
        _ => (
            id.clone(),
            Some(error_response(id.clone(), -32601, "method not found")),
        ),
    }
}

pub fn serve<R: Read, W: Write, L: Write>(
    reader: R,
    mut writer: W,
    mut log: L,
) -> i32 {
    let mut reader = BufReader::new(reader);
    let mut server = ProtocolServer::new();

    loop {
        let message = match read_message(&mut reader) {
            Ok(Some(message)) => message,
            Ok(None) => return 0,
            Err(error) => {
                let _ = writeln!(log, "enaml-lsp: {error}");
                let response = error_response(None, -32700, "parse error");
                let _ = write_message(&mut writer, &response);
                continue;
            }
        };

        let value = match serde_json::from_str::<Value>(&message) {
            Ok(value) => value,
            Err(error) => {
                let _ = writeln!(log, "enaml-lsp: malformed JSON: {error}");
                let _ = write_message(
                    &mut writer,
                    &error_response(None, -32700, "parse error"),
                );
                continue;
            }
        };

        let notification = is_notification(&value);
        let method = value
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        if method == "exit" {
            let exit_code = server.exit();
            return exit_code;
        }

        let (_id, response) = handle_message(&mut server, value.clone());
        if !notification
            && let Some(response) = response
        {
            let _ = write_message(&mut writer, &response);
        }

        if method == "textDocument/didOpen" || method == "textDocument/didChange" {
            let uri = value
                .get("params")
                .and_then(|params| params.get("textDocument"))
                .and_then(|document| document.get("uri"))
                .and_then(Value::as_str)
                .map(str::to_string);
            if let Some(uri) = uri
                && let Some(params) = server.publish_diagnostics(&uri)
            {
                let notification = json!({
                    "jsonrpc": "2.0",
                    "method": "textDocument/publishDiagnostics",
                    "params": params,
                });
                let _ = write_message(&mut writer, &notification);
            }
        } else if method == "textDocument/didClose" {
            if let Some(uri) = serde_json::from_value::<DidCloseTextDocumentParams>(
                value.get("params").cloned().unwrap_or(json!({})),
            )
            .ok()
            .map(|params| params.text_document.uri.to_string())
                && let Some(params) = server.clear_diagnostics(&uri)
            {
                let notification = json!({
                    "jsonrpc": "2.0",
                    "method": "textDocument/publishDiagnostics",
                    "params": params,
                });
                let _ = write_message(&mut writer, &notification);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::serve;

    fn frame(body: &str) -> Vec<u8> {
        let mut bytes = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
        bytes.extend_from_slice(body.as_bytes());
        bytes
    }

    fn read_response(output: &[u8]) -> serde_json::Value {
        let header_end = output
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .unwrap()
            + 4;
        let body = &output[header_end..];
        serde_json::from_slice(body).unwrap()
    }

    #[test]
    fn serves_initialize_and_shutdown_over_framed_stdio() {
        let mut input = Vec::new();
        input.extend(frame(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#));
        input.extend(frame(r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#));
        input.extend(frame(r#"{"jsonrpc":"2.0","id":2,"method":"shutdown","params":null}"#));
        input.extend(frame(r#"{"jsonrpc":"2.0","method":"exit","params":null}"#));

        let mut output = Cursor::new(Vec::new());
        let mut log = Vec::new();
        let exit_code = serve(Cursor::new(input), &mut output, &mut log);

        assert_eq!(exit_code, 0);
        let responses = String::from_utf8(output.into_inner()).unwrap();
        assert_eq!(responses.matches("Content-Length:").count(), 2);
        assert!(responses.contains("\"method\"") == false);
        assert!(log.is_empty());
    }

    #[test]
    fn malformed_json_is_reported_without_stdout_logging() {
        let input = frame("{");
        let mut output = Cursor::new(Vec::new());
        let mut log = Vec::new();

        let exit_code = serve(Cursor::new(input), &mut output, &mut log);

        assert_eq!(exit_code, 0);
        assert!(!log.is_empty());
        let response = read_response(output.get_ref());
        assert_eq!(response["error"]["code"], -32700);
    }

    #[test]
    fn unknown_method_returns_method_not_found() {
        let input = frame(r#"{"jsonrpc":"2.0","id":1,"method":"unknown"}"#);
        let mut output = Cursor::new(Vec::new());
        let mut log = Vec::new();

        let exit_code = serve(Cursor::new(input), &mut output, &mut log);

        assert_eq!(exit_code, 0);
        let response = read_response(output.get_ref());
        assert_eq!(response["id"], 1);
        assert_eq!(response["error"]["code"], -32601);
        assert!(log.is_empty());
    }

    #[test]
    fn exit_without_shutdown_returns_failure() {
        let input = frame(r#"{"jsonrpc":"2.0","method":"exit","params":null}"#);
        let mut output = Cursor::new(Vec::new());
        let mut log = Vec::new();

        let exit_code = serve(Cursor::new(input), &mut output, &mut log);

        assert_eq!(exit_code, 1);
        assert!(output.get_ref().is_empty());
    }

    #[test]
    fn document_notifications_publish_diagnostics() {
        let mut input = Vec::new();
        input.extend(frame(
            r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///tmp/Main.enaml","languageId":"enaml","version":1,"text":"value <<"}}}"#,
        ));
        input.extend(frame(
            r#"{"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":"file:///tmp/Main.enaml","version":2},"contentChanges":[{"text":"value << source"}]}}"#,
        ));
        input.extend(frame(
            r#"{"jsonrpc":"2.0","method":"textDocument/didClose","params":{"textDocument":{"uri":"file:///tmp/Main.enaml"}}}"#,
        ));
        input.extend(frame(r#"{"jsonrpc":"2.0","method":"exit","params":null}"#));

        let mut output = Cursor::new(Vec::new());
        let mut log = Vec::new();

        let exit_code = serve(Cursor::new(input), &mut output, &mut log);

        assert_eq!(exit_code, 1);
        let responses = String::from_utf8(output.get_ref().clone()).unwrap();
        assert_eq!(responses.matches("textDocument/publishDiagnostics").count(), 3);
        assert!(log.is_empty());
    }

    #[test]
    fn full_semantic_tokens_request_returns_relative_data() {
        let mut input = Vec::new();
        input.extend(frame(
            r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///tmp/Main.enaml","languageId":"enaml","version":1,"text":"enamldef Main(Window):\n    text << \"hello\"\n"}}}"#,
        ));
        input.extend(frame(
            r#"{"jsonrpc":"2.0","id":7,"method":"textDocument/semanticTokens/full","params":{"textDocument":{"uri":"file:///tmp/Main.enaml"}}}"#,
        ));
        input.extend(frame(r#"{"jsonrpc":"2.0","method":"exit","params":null}"#));

        let mut output = Cursor::new(Vec::new());
        let mut log = Vec::new();

        let exit_code = serve(Cursor::new(input), &mut output, &mut log);

        assert_eq!(exit_code, 1);
        assert!(log.is_empty());
        let responses = String::from_utf8(output.get_ref().clone()).unwrap();
        assert!(
            responses.contains("\"id\":7") &&
            responses.contains("\"result\":{\"data\":"),
            "{responses}"
        );
    }
}
