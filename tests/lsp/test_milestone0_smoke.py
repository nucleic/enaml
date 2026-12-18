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


def send_frame(stream, message):
    body = json.dumps(message, separators=(",", ":")).encode("utf-8")
    stream.write(f"Content-Length: {len(body)}\r\n\r\n".encode("ascii"))
    stream.write(body)
    stream.flush()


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
        {"jsonrpc": "2.0", "id": 4, "method": "shutdown", "params": None},
    )
    shutdown = read_frame(process.stdout)
    assert shutdown["id"] == 4
    send_frame(
        process.stdin,
        {"jsonrpc": "2.0", "method": "exit", "params": None},
    )
    process.stdin.close()
    process.wait(timeout=10)

    assert process.returncode == 0
    stderr = process.stderr.read()
    assert stderr == b""

    diagnostics = [
        frame for frame in frames
        if frame.get("method") == "textDocument/publishDiagnostics"
    ]
    assert diagnostics, frames
    assert diagnostics[0]["params"]["diagnostics"]
    assert diagnostics[-1]["params"]["diagnostics"] == []

    semantic_responses = [
        frame for frame in frames
        if frame.get("id") in (2, 3)
    ]
    assert len(semantic_responses) == 2
    assert all(
        response["result"]["data"] for response in semantic_responses
    )
