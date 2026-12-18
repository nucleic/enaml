import json
import subprocess
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
EXE = ROOT / "target" / "debug" / "enaml-lsp.exe"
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


def test_milestone0_subprocess_smoke():
    if not EXE.is_file():
        return

    before = FIXTURE.read_text(encoding="utf-8")
    repaired = """enamldef MainWindow(Window):
    attr title: str
    Label:
        text := "hello"
    HGroup:
        pass
"""
    messages = [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}},
        {"jsonrpc": "2.0", "method": "initialized", "params": {}},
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
        {
            "jsonrpc": "2.0",
            "id": 2,
            "method": "textDocument/semanticTokens/full",
            "params": {
                "textDocument": {"uri": "file:///tmp/Main.enaml"}
            },
        },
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
        {
            "jsonrpc": "2.0",
            "id": 3,
            "method": "textDocument/semanticTokens/full",
            "params": {
                "textDocument": {"uri": "file:///tmp/Main.enaml"}
            },
        },
        {"jsonrpc": "2.0", "id": 4, "method": "shutdown", "params": None},
        {"jsonrpc": "2.0", "method": "exit", "params": None},
    ]
    data = b"".join(
        frame(json.dumps(message, separators=(",", ":")))
        for message in messages
    )

    process = subprocess.run(
        [str(EXE)],
        input=data,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        check=False,
    )

    assert process.returncode == 0
    assert process.stderr == b""
    frames = parse_frames(process.stdout)

    diagnostics = [
        frame for frame in frames
        if frame.get("method") == "textDocument/publishDiagnostics"
    ]
    assert diagnostics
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
