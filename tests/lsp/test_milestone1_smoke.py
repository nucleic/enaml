import json
import os
import subprocess
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
EXE_SUFFIX = ".exe" if sys.platform == "win32" else ""
EXE = ROOT / "target" / "debug" / f"enaml-lsp{EXE_SUFFIX}"
FIXTURE = Path(__file__).with_name("milestone1.enaml")
META = json.loads(Path(__file__).with_name("milestone1.json").read_text(encoding="utf-8"))


def send_frame(stream, message):
    body = json.dumps(message, separators=(",", ":")).encode("utf-8")
    stream.write(f"Content-Length: {len(body)}\r\n\r\n".encode("ascii"))
    stream.write(body)
    stream.flush()


def read_frame(stream):
    header = stream.readline()
    if not header:
        return None
    headers = {}
    while header not in (b"\r\n", b"\n"):
        if b":" in header:
            name, value = header.split(b":", 1)
            headers[name.decode("ascii").strip().lower()] = value.decode("ascii").strip()
        header = stream.readline()
    length = int(headers["content-length"])
    return json.loads(stream.read(length))


def read_until_id(stream, request_id):
    while True:
        frame = read_frame(stream)
        if frame is None:
            return None
        if frame.get("id") == request_id:
            return frame


def flatten_symbols(symbols):
    result = []
    for symbol in symbols:
        result.append(symbol)
        result.extend(flatten_symbols(symbol.get("children") or []))
    return result


def decode_semantic_tokens(data):
    line = 0
    start = 0
    decoded = []
    for index in range(0, len(data), 5):
        delta_line, delta_start, length, token_type, modifiers = data[index:index + 5]
        if delta_line != 0:
            line += delta_line
            start = delta_start
        else:
            start = delta_start if index == 0 else start + delta_start
        decoded.append((line, start, length, token_type, modifiers))
    return decoded


def test_milestone1_executable_document_feature_transcript():
    cargo = os.environ.get("CARGO", "cargo")
    build = subprocess.run(
        [
            cargo,
            "build",
            "--manifest-path",
            str(ROOT / "Cargo.toml"),
            "-p",
            "enaml-lsp",
            "--bin",
            "enaml-lsp",
        ],
        cwd=ROOT,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        check=False,
    )
    assert build.returncode == 0, build.stderr.decode("utf-8", "replace")

    process = subprocess.Popen(
        [str(EXE)],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )

    send_frame(
        process.stdin,
        {
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "processId": None,
                "rootUri": None,
                "workspaceFolders": None,
                "capabilities": {},
            },
        },
    )
    initialize = read_until_id(process.stdout, 1)
    assert initialize["result"]["capabilities"]["documentSymbolProvider"] is True
    assert initialize["result"]["capabilities"]["selectionRangeProvider"] is True
    assert initialize["result"]["capabilities"]["foldingRangeProvider"] is True
    assert initialize["result"]["capabilities"]["documentHighlightProvider"] is True
    assert initialize["result"]["capabilities"]["semanticTokensProvider"]["range"] is True

    send_frame(
        process.stdin,
        {"jsonrpc": "2.0", "method": "initialized", "params": {}},
    )
    send_frame(
        process.stdin,
        {
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {
                    "uri": META["uri"],
                    "languageId": "enaml",
                    "version": 1,
                    "text": FIXTURE.read_text(encoding="utf-8"),
                }
            },
        },
    )

    send_frame(
        process.stdin,
        {
            "jsonrpc": "2.0",
            "id": 2,
            "method": "textDocument/documentSymbol",
            "params": {"textDocument": {"uri": META["uri"]}},
        },
    )
    symbols = read_until_id(process.stdout, 2)["result"]
    flat_symbols = flatten_symbols(symbols)
    assert len(symbols) == 1
    assert symbols[0]["name"] == "MainWindow"
    assert symbols[0]["kind"] == 5
    assert symbols[0]["range"] == {
        "start": {"line": 0, "character": 0},
        "end": {"line": 4, "character": 0},
    }
    for expected in META["symbols"]:
        actual = next(symbol for symbol in flat_symbols if symbol["name"] == expected["name"])
        assert actual["selectionRange"]["start"] == {
            "line": expected["selection_start"][0],
            "character": expected["selection_start"][1],
        }

    send_frame(
        process.stdin,
        {
            "jsonrpc": "2.0",
            "id": 3,
            "method": "textDocument/selectionRange",
            "params": {
                "textDocument": {"uri": META["uri"]},
                "positions": [{"line": 3, "character": 16}],
            },
        },
    )
    selection = read_until_id(process.stdout, 3)["result"][0]
    assert selection["range"]["start"]["line"] == 3
    assert selection["parent"] is not None
    parent = selection["parent"]
    assert parent["range"]["start"]["line"] in (2, 3)
    assert "parent" in parent

    send_frame(
        process.stdin,
        {
            "jsonrpc": "2.0",
            "id": 4,
            "method": "textDocument/foldingRange",
            "params": {"textDocument": {"uri": META["uri"]}},
        },
    )
    folds = read_until_id(process.stdout, 4)["result"]
    exact_folds = sorted(
        (fold["startLine"], fold["endLine"])
        for fold in folds
    )
    assert exact_folds == sorted(tuple(pair) for pair in META["folding"])

    send_frame(
        process.stdin,
        {
            "jsonrpc": "2.0",
            "id": 5,
            "method": "textDocument/documentHighlight",
            "params": {
                "textDocument": {"uri": META["uri"]},
                "position": {"line": 3, "character": 16},
            },
        },
    )
    highlights = read_until_id(process.stdout, 5)["result"]
    assert len(highlights) == 2
    write = META["highlight"]["write"]
    read = META["highlight"]["read"]
    assert any(
        item["range"]["start"] == {"line": write[0], "character": write[1]}
        and item["range"]["end"]["character"] == write[1] + write[2]
        and item["kind"] == 3
        for item in highlights
    ), highlights
    assert any(
        item["range"]["start"] == {"line": read[0], "character": read[1]}
        and item["range"]["end"]["character"] == read[1] + read[2]
        and item["kind"] == 2
        for item in highlights
    )

    send_frame(
        process.stdin,
        {
            "jsonrpc": "2.0",
            "id": 6,
            "method": "textDocument/semanticTokens/full",
            "params": {"textDocument": {"uri": META["uri"]}},
        },
    )
    full = read_until_id(process.stdout, 6)["result"]
    assert full["data"]
    assert len(full["data"]) % 5 == 0
    full_decoded = decode_semantic_tokens(full["data"])

    send_frame(
        process.stdin,
        {
            "jsonrpc": "2.0",
            "id": 7,
            "method": "textDocument/semanticTokens/range",
            "params": {
                "textDocument": {"uri": META["uri"]},
                "range": {
                    "start": {"line": 1, "character": 4},
                    "end": {"line": 3, "character": 17},
                },
            },
        },
    )
    ranged = read_until_id(process.stdout, 7)["result"]
    assert ranged["data"]
    assert len(ranged["data"]) % 5 == 0
    ranged_decoded = decode_semantic_tokens(ranged["data"])
    full_intersection = [
        token
        for token in full_decoded
        if token[0] > 1
        and token[0] < 3
        or (
            token[0] == 1
            and token[1] + token[2] > 4
        )
        or (
            token[0] == 3
            and token[1] < 17
        )
    ]
    assert ranged_decoded == full_intersection

    send_frame(
        process.stdin,
        {
            "jsonrpc": "2.0",
            "id": 8,
            "method": "textDocument/selectionRange",
            "params": {
                "textDocument": {"uri": META["uri"]},
                "positions": [{"line": 99, "character": 99}],
            },
        },
    )
    out_of_range = read_until_id(process.stdout, 8)["result"]
    assert out_of_range == []

    send_frame(
        process.stdin,
        {
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {
                    "uri": "file:///tmp/MalformedEOF.enaml",
                    "languageId": "enaml",
                    "version": 1,
                    "text": "def outer():\r\n    if True:\r\n        pass\r\n",
                }
            },
        },
    )
    send_frame(
        process.stdin,
        {
            "jsonrpc": "2.0",
            "id": 9,
            "method": "textDocument/foldingRange",
            "params": {"textDocument": {"uri": "file:///tmp/MalformedEOF.enaml"}},
        },
    )
    malformed_folds = read_until_id(process.stdout, 9)["result"]
    assert [(fold["startLine"], fold["endLine"]) for fold in malformed_folds] == [(0, 2), (1, 2)]

    send_frame(
        process.stdin,
        {
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": {"uri": META["uri"], "version": 2},
                "contentChanges": [{"text": "enamldef MainWindow(Window):\r\n    attr title: str\r\n"}],
            },
        },
    )
    send_frame(
        process.stdin,
        {
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": {"uri": META["uri"], "version": 3},
                "contentChanges": [{"text": "enamldef MainWindow(Window):\r\n    attr title: str\r\n    text << \"😀title\"\r\n"}],
            },
        },
    )
    send_frame(
        process.stdin,
        {
            "jsonrpc": "2.0",
            "id": 10,
            "method": "textDocument/semanticTokens/full",
            "params": {"textDocument": {"uri": META["uri"]}},
        },
    )
    latest = read_until_id(process.stdout, 10)["result"]
    assert latest["resultId"] == "3"
    assert latest["data"]

    send_frame(
        process.stdin,
        {
            "jsonrpc": "2.0",
            "id": 12,
            "method": "textDocument/semanticTokens/full",
            "params": {"textDocument": {"uri": META["uri"]}},
        },
    )
    send_frame(
        process.stdin,
        {"jsonrpc": "2.0", "method": "$/cancelRequest", "params": {"id": 12}},
    )
    cancelled = read_until_id(process.stdout, 12)
    if cancelled is not None:
        assert "error" not in cancelled or cancelled["error"].get("code") == -32800

    send_frame(process.stdin, {"jsonrpc": "2.0", "id": 13, "method": "shutdown"})
    assert read_until_id(process.stdout, 13)["id"] == 13
    send_frame(process.stdin, {"jsonrpc": "2.0", "method": "exit", "params": None})
    process.stdin.close()
    assert process.wait(timeout=10) == 0
