import json
import os
import subprocess
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
EXE_SUFFIX = ".exe" if sys.platform == "win32" else ""
EXE = ROOT / "target" / "debug" / f"enaml-lsp{EXE_SUFFIX}"
FIXTURE = Path(__file__).with_name("milestone0.enaml")


def frame(body):
    encoded = body.encode("utf-8")
    return (
        f"Content-Length: {len(encoded)}\r\n\r\n".encode("ascii")
        + encoded
    )


def read_exit_telemetry(pid):
    temp_dir = os.environ.get("TEMP") or os.environ.get("TMP") or "/tmp"
    path = Path(temp_dir) / f"enaml-lsp-{pid}.exit.json"
    if not path.is_file():
        return None
    payload = json.loads(path.read_text(encoding="utf-8"))
    path.unlink(missing_ok=True)
    return payload


def parse_frames(output):
    frames = []
    offset = 0
    while offset < len(output):
        header_end = output.find(b"\r\n\r\n", offset)
        if header_end < 0:
            break
        header = output[offset:header_end].decode("ascii")
        length = None
        for line in header.split("\r\n"):
            if line.lower().startswith("content-length:"):
                length = int(line.split(":", 1)[1].strip())
        if length is None:
            break
        body_start = header_end + 4
        body = output[body_start:body_start + length]
        frames.append(json.loads(body))
        offset = body_start + length
    return frames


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
    body = stream.read(length)
    return json.loads(body)


def read_until_id(stream, request_id):
    while True:
        frame = read_frame(stream)
        if frame is None or frame.get("id") == request_id:
            return frame


def send_frame(stream, message):
    body = json.dumps(message, separators=(",", ":")).encode("utf-8")
    stream.write(f"Content-Length: {len(body)}\r\n\r\n".encode("ascii"))
    stream.write(body)
    stream.flush()


def decode_semantic_tokens(data):
    line = 0
    start = 0
    decoded = []
    for index in range(0, len(data), 5):
        delta_line, delta_start, length, token_type, modifiers = data[index:index + 5]
        line += delta_line
        start = delta_start if delta_line != 0 or index == 0 else start + delta_start
        decoded.append((line, start, length, token_type, modifiers))
    return decoded


def test_milestone0_subprocess_smoke():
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
    assert EXE.is_file(), f"missing enaml-lsp executable: {EXE}"

    before = FIXTURE.read_text(encoding="utf-8")
    repaired = """enamldef MainWindow(Window):
    attr title: str
    Label:
        text := "hello"
    HGroup:
        pass
"""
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
    initialize = read_frame(process.stdout)
    assert initialize["id"] == 1
    assert "result" in initialize
    assert "semanticTokensProvider" in initialize["result"]["capabilities"]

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
                    "uri": "file:///tmp/Main.enaml",
                    "languageId": "enaml",
                    "version": 1,
                    "text": before,
                }
            },
        },
    )
    send_frame(
        process.stdin,
        {
            "jsonrpc": "2.0",
            "id": 2,
            "method": "textDocument/semanticTokens/full",
            "params": {
                "textDocument": {"uri": "file:///tmp/Main.enaml"}
            },
        },
    )
    frames = []
    while True:
        frame = read_frame(process.stdout)
        if frame is None:
            break
        frames.append(frame)
        if frame.get("id") == 2:
            break

    send_frame(
        process.stdin,
        {
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": {
                    "uri": "file:///tmp/Main.enaml",
                    "version": 2,
                },
                "contentChanges": [{"text": repaired}],
            },
        },
    )
    while True:
        frame = read_frame(process.stdout)
        if frame is None:
            break
        frames.append(frame)
        if (
            frame.get("method") == "textDocument/publishDiagnostics"
            and frame.get("params", {}).get("version") == 2
        ):
            break
    send_frame(
        process.stdin,
        {
            "jsonrpc": "2.0",
            "id": 3,
            "method": "textDocument/semanticTokens/full",
            "params": {
                "textDocument": {"uri": "file:///tmp/Main.enaml"}
            },
        },
    )
    while True:
        frame = read_frame(process.stdout)
        if frame is None:
            break
        frames.append(frame)
        if frame.get("id") == 3:
            break

    send_frame(
        process.stdin,
        {"jsonrpc": "2.0", "id": 4, "method": "shutdown"},
    )
    shutdown = read_until_id(process.stdout, 4)
    assert shutdown is not None
    assert shutdown["id"] == 4
    send_frame(
        process.stdin,
        {"jsonrpc": "2.0", "method": "exit", "params": None},
    )
    process.stdin.close()
    process.wait(timeout=10)

    stderr = process.stderr.read()
    assert process.returncode == 0, stderr
    assert stderr == b""

    diagnostics = [
        frame for frame in frames
        if frame.get("method") == "textDocument/publishDiagnostics"
    ]
    assert diagnostics, frames
    assert diagnostics[0]["params"]["version"] == 1
    assert diagnostics[0]["params"]["diagnostics"] == [
        {
            "range": {
                "start": {"line": 5, "character": 0},
                "end": {"line": 5, "character": 0},
            },
            "severity": 1,
            "code": "MissingToken",
            "source": "enaml",
            "message": "expected an indented block",
        }
    ]
    assert diagnostics[-1]["params"]["diagnostics"] == []

    semantic_responses = [
        frame for frame in frames
        if frame.get("id") in (2, 3)
    ]
    assert len(semantic_responses) == 2
    assert semantic_responses[0]["result"]["data"] == [
        0, 0, 8, 3, 0,
        0, 9, 10, 13, 1,
        0, 11, 6, 7, 0,
        1, 4, 4, 3, 0,
        0, 5, 5, 15, 1,
        0, 7, 3, 10, 0,
        1, 4, 5, 7, 0,
        1, 8, 4, 10, 0,
        0, 5, 2, 21, 0,
        1, 4, 6, 7, 0,
    ]
    assert semantic_responses[1]["result"]["data"] == [
        0, 0, 8, 3, 0,
        0, 9, 10, 13, 1,
        0, 11, 6, 7, 0,
        1, 4, 4, 3, 0,
        0, 5, 5, 15, 1,
        0, 7, 3, 10, 0,
        1, 4, 5, 7, 0,
        1, 8, 4, 10, 0,
        0, 5, 2, 21, 0,
        0, 3, 7, 1, 0,
        1, 4, 6, 7, 0,
        1, 8, 4, 4, 0,
    ]
    before_tokens = decode_semantic_tokens(
        semantic_responses[0]["result"]["data"]
    )
    assert before_tokens == [
        (0, 0, 8, 3, 0),
        (0, 9, 10, 13, 1),
        (0, 20, 6, 7, 0),
        (1, 4, 4, 3, 0),
        (1, 9, 5, 15, 1),
        (1, 16, 3, 10, 0),
        (2, 4, 5, 7, 0),
        (3, 8, 4, 10, 0),
        (3, 13, 2, 21, 0),
        (4, 4, 6, 7, 0),
    ]
    repaired_tokens = decode_semantic_tokens(
        semantic_responses[1]["result"]["data"]
    )
    assert repaired_tokens == [
        (0, 0, 8, 3, 0),
        (0, 9, 10, 13, 1),
        (0, 20, 6, 7, 0),
        (1, 4, 4, 3, 0),
        (1, 9, 5, 15, 1),
        (1, 16, 3, 10, 0),
        (2, 4, 5, 7, 0),
        (3, 8, 4, 10, 0),
        (3, 13, 2, 21, 0),
        (3, 16, 7, 1, 0),
        (4, 4, 6, 7, 0),
        (5, 8, 4, 4, 0),
    ]
    assert (0, 9, 10, 13, 1) in before_tokens
    assert (0, 20, 6, 7, 0) in before_tokens
    assert (2, 4, 5, 7, 0) in before_tokens


def test_milestone0_launch_contract_no_args_and_stdio():
    for arguments in ([], ["--stdio"]):
        process = subprocess.Popen(
            [str(EXE), *arguments],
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
        initialize = read_frame(process.stdout)
        assert initialize["id"] == 1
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
                        "uri": "file:///tmp/LaunchContract.enaml",
                        "languageId": "enaml",
                        "version": 1,
                        "text": "enamldef Launch(Window):\n    pass\n",
                    }
                },
            },
        )
        send_frame(
            process.stdin,
            {
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/semanticTokens/full",
                "params": {
                    "textDocument": {"uri": "file:///tmp/LaunchContract.enaml"}
                },
            },
        )
        while True:
            frame = read_frame(process.stdout)
            if frame is None:
                break
            if frame.get("id") == 2:
                assert "result" in frame
                break
        send_frame(
            process.stdin,
            {"jsonrpc": "2.0", "id": 3, "method": "shutdown"},
        )
        while True:
            shutdown = read_frame(process.stdout)
            if shutdown is None or shutdown.get("id") == 3:
                break
        assert shutdown["id"] == 3
        send_frame(
            process.stdin,
            {"jsonrpc": "2.0", "method": "exit", "params": None},
        )
        process.stdin.close()
        assert process.wait(timeout=10) == 0
        assert process.stderr.read() == b""
        telemetry = read_exit_telemetry(process.pid)
        assert telemetry["code"] == 0
        assert telemetry["reason"] == "shutdown"


def test_milestone0_launch_contract_rejects_unsupported_arguments():
    process = subprocess.run(
        [str(EXE), "--unexpected"],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        check=False,
        timeout=10,
    )
    assert process.returncode != 0
    assert process.stdout == b""
    assert b"unsupported arguments" in process.stderr


def test_milestone0_exit_before_shutdown_is_nonzero():
    assert EXE.is_file()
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
    assert read_frame(process.stdout)["id"] == 1
    send_frame(
        process.stdin,
        {"jsonrpc": "2.0", "method": "exit", "params": None},
    )
    process.stdin.close()
    assert process.wait(timeout=10) == 1
    assert process.stderr.read() == b""
    telemetry = read_exit_telemetry(process.pid)
    assert telemetry["code"] == 1
    assert telemetry["reason"] == "exitWithoutShutdown"


def test_milestone0_malformed_executable_framing_terminates():
    malformed_payloads = (
        (b"Content-Length: nope\r\n\r\n{}", True),
        (b"Content-Type: application/json\r\n\r\n{}", True),
        (b"Content-Length: 100\r\n\r\n{}", True),
        (b"Content-Length: 0\r\n\r\n", False),
        (b"Content-Length: -1\r\n\r\n{}", True),
        (b"Content-Length: 2\r\nContent-Length: 3\r\n\r\n{}", True),
        (b"Content-Length: 999999999\r\n\r\n{}", True),
    )
    for payload, expects_parse_error in malformed_payloads:
        process = subprocess.Popen(
            [str(EXE)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        process.stdin.write(payload)
        process.stdin.close()
        assert process.wait(timeout=10) in (0, 1)
        response = read_frame(process.stdout)
        if expects_parse_error:
            assert response == {
                "jsonrpc": "2.0",
                "error": {"code": -32700, "message": "Parse error"},
                "id": None,
            }, payload
        else:
            assert response is None, payload


def test_milestone0_trailing_malformed_executable_data():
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
    assert read_frame(process.stdout)["id"] == 1
    process.stdin.write(b"trailing malformed data")
    process.stdin.close()
    response = read_frame(process.stdout)
    assert process.wait(timeout=10) in (0, 1)
    if response is not None:
        assert response.get("error", {}).get("code") == -32700


def test_milestone0_executable_unicode_crlf_and_coding_cookie():
    cargo = os.environ.get("CARGO", "cargo")
    subprocess.run(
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
        check=True,
    )
    sources = [
        "\ufeffenamldef Main(Window):\r\n",
        "# -*- coding: utf-8 -*-\r\nenamldef Main(Window):\r\n",
        "enamldef Main(Window):\r\n    attr name: str = \"Cafe\u0301 😀\"\r\n",
        "enamldef Main(Window):\n    attr name: str = \"😀e\u0301\"\n",
    ]
    for text in sources:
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
        assert read_frame(process.stdout)["id"] == 1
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
                        "uri": "file:///tmp/Unicode.enaml",
                        "languageId": "enaml",
                        "version": 1,
                        "text": text,
                    }
                },
            },
        )
        send_frame(
            process.stdin,
            {
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/semanticTokens/full",
                "params": {
                    "textDocument": {"uri": "file:///tmp/Unicode.enaml"}
                },
            },
        )
        while True:
            response = read_frame(process.stdout)
            if response is None:
                break
            if response.get("id") == 2:
                assert "result" in response
                break
        send_frame(
            process.stdin,
            {"jsonrpc": "2.0", "id": 3, "method": "shutdown"},
        )
        while True:
            shutdown = read_frame(process.stdout)
            if shutdown is None:
                break
            if shutdown.get("id") == 3:
                break
        assert shutdown is not None
        assert shutdown["id"] == 3
        send_frame(
            process.stdin,
            {"jsonrpc": "2.0", "method": "exit", "params": None},
        )
        process.stdin.close()
        assert process.wait(timeout=10) == 0
        assert process.stderr.read() == b""


def test_milestone0_executable_normalized_bom_pep263_unicode_exact():
    sources = (
        (
            "bom",
            "\ufeffenamldef MainWindow(Window):\r\n"
            "    attr title: str\r\n",
            [
                (0, 0, 8, 3, 0),
                (0, 9, 10, 13, 1),
                (0, 20, 6, 7, 0),
                (1, 4, 4, 3, 0),
                (1, 9, 5, 15, 1),
                (1, 16, 3, 10, 0),
            ],
        ),
        (
            "pep263-crlf-unicode",
            "# -*- coding: utf-8 -*-\r\n"
            "enamldef MainWindow(Window):\r\n"
            "    attr name: str = \"A😀e\u0301\"\r\n",
            [
                (0, 0, 23, 0, 0),
                (1, 0, 8, 3, 0),
                (1, 9, 10, 13, 1),
                (1, 20, 6, 7, 0),
                (2, 4, 4, 3, 0),
                (2, 9, 4, 15, 1),
                (2, 15, 3, 10, 0),
                (2, 19, 1, 5, 0),
                (2, 21, 7, 1, 0),
            ],
        ),
    )
    for name, text, expected in sources:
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
        assert read_frame(process.stdout)["id"] == 1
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
                        "uri": f"file:///tmp/{name}.enaml",
                        "languageId": "enaml",
                        "version": 1,
                        "text": text,
                    }
                },
            },
        )
        send_frame(
            process.stdin,
            {
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/semanticTokens/full",
                "params": {
                    "textDocument": {"uri": f"file:///tmp/{name}.enaml"}
                },
            },
        )
        semantic = None
        while True:
            frame = read_frame(process.stdout)
            if frame is None:
                break
            if frame.get("id") == 2:
                semantic = frame
                break
        assert semantic is not None
        data = decode_semantic_tokens(semantic["result"]["data"])
        if expected is not None:
            assert data == expected
        else:
            assert False, "normalized fixture is missing exact expected tokens"

        send_frame(
            process.stdin,
            {"jsonrpc": "2.0", "id": 3, "method": "shutdown"},
        )
        while True:
            shutdown = read_frame(process.stdout)
            if shutdown is None or shutdown.get("id") == 3:
                break
        assert shutdown["id"] == 3
        send_frame(
            process.stdin,
            {"jsonrpc": "2.0", "method": "exit", "params": None},
        )
        process.stdin.close()
        assert process.wait(timeout=10) == 0


def test_milestone0_executable_bom_malformed_diagnostic_exact():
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
    assert read_frame(process.stdout)["id"] == 1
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
                    "uri": "file:///tmp/BomMalformed.enaml",
                    "languageId": "enaml",
                    "version": 1,
                    "text": "\ufeffenamldef Broken(\r\n",
                }
            },
        },
    )
    diagnostic = None
    while diagnostic is None:
        frame = read_frame(process.stdout)
        if frame is None:
            break
        if frame.get("method") == "textDocument/publishDiagnostics":
            diagnostic = frame
    assert diagnostic is not None
    assert diagnostic["params"]["diagnostics"][0]["range"] == {
        "start": {"line": 1, "character": 0},
        "end": {"line": 1, "character": 0},
    }
    send_frame(
        process.stdin,
        {"jsonrpc": "2.0", "id": 2, "method": "shutdown"},
    )
    while True:
        shutdown = read_frame(process.stdout)
        if shutdown is None or shutdown.get("id") == 2:
            break
    assert shutdown["id"] == 2
    send_frame(
        process.stdin,
        {"jsonrpc": "2.0", "method": "exit", "params": None},
    )
    process.stdin.close()
    assert process.wait(timeout=10) == 0


def test_milestone0_repeated_process_shutdown_cycles():
    for _ in range(3):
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
        assert read_frame(process.stdout)["id"] == 1
        send_frame(
            process.stdin,
            {"jsonrpc": "2.0", "id": 2, "method": "shutdown"},
        )
        assert read_until_id(process.stdout, 2)["id"] == 2
        send_frame(
            process.stdin,
            {"jsonrpc": "2.0", "method": "exit", "params": None},
        )
        process.stdin.close()
        assert process.wait(timeout=10) == 0
        assert process.stderr.read() == b""
