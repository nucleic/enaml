import json
import os
import subprocess
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
EXE_SUFFIX = ".exe" if sys.platform == "win32" else ""
EXE = ROOT / "target" / "debug" / f"enaml-lsp{EXE_SUFFIX}"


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
    body = stream.read(int(headers["content-length"]))
    return json.loads(body)


def read_until(stream, request_id=None, method=None):
    while True:
        frame = read_frame(stream)
        if frame is None:
            return None
        if request_id is not None and frame.get("id") == request_id:
            return frame
        if method is not None and frame.get("method") == method:
            return frame


def request(process, request_id, method, params):
    message = {
        "jsonrpc": "2.0",
        "id": request_id,
        "method": method,
    }
    if params is not None:
        message["params"] = params
    send_frame(process.stdin, message)
    response = read_until(process.stdout, request_id=request_id)
    assert response is not None
    assert "error" not in response, response
    return response["result"]


def notify(process, method, params):
    send_frame(
        process.stdin,
        {"jsonrpc": "2.0", "method": method, "params": params},
    )


def test_milestone2_executable_adversarial_transcript():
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
    request_id = 1
    try:
        request(
            process,
            request_id,
            "initialize",
            {
                "processId": None,
                "rootUri": None,
                "workspaceFolders": None,
                "capabilities": {},
            },
        )
        notify(process, "initialized", {})

        repeated_uri = "file:///tmp/M2Repeated.enaml"
        notify(
            process,
            "textDocument/didOpen",
            {
                "textDocument": {
                    "uri": repeated_uri,
                    "languageId": "enaml",
                    "version": 1,
                    "text": (
                        "enamldef ChildView(Label):\n"
                        "    text << model.title\n\n"
                        "enamldef MainA(Window):\n"
                        "    ChildView:\n"
                        "        pass\n"
                        "    ChildView:\n"
                        "        pass\n"
                    ),
                }
            },
        )
        diagnostics = read_until(process.stdout, method="textDocument/publishDiagnostics")
        missing = [
            item
            for item in diagnostics["params"]["diagnostics"]
            if item.get("code") == "MissingParentRequirement"
        ]
        assert [item["range"]["start"]["line"] for item in missing] == [4, 6]

        scope_uri = "file:///tmp/M2Scopes.enaml"
        original = "value = 1\nitem = 2\ndef f(value=value):\n    pass\nvalues = [item for item in item]\na = b = value\nprint(a)\nprint(b)\n"
        notify(
            process,
            "textDocument/didOpen",
            {
                "textDocument": {
                    "uri": scope_uri,
                    "languageId": "enaml",
                    "version": 1,
                    "text": original,
                }
            },
        )
        read_until(process.stdout, method="textDocument/publishDiagnostics")

        request_id += 1
        default_definition = request(
            process,
            request_id,
            "textDocument/definition",
            {
                "textDocument": {"uri": scope_uri},
                "position": {"line": 2, "character": 12},
            },
        )
        assert default_definition["range"]["start"]["line"] == 0

        request_id += 1
        iterable_definition = request(
            process,
            request_id,
            "textDocument/definition",
            {
                "textDocument": {"uri": scope_uri},
                "position": {"line": 4, "character": 27},
            },
        )
        assert iterable_definition["range"]["start"]["line"] == 1

        for name, line, character, declaration_character in (
            ("a", 6, 6, 0),
            ("b", 7, 6, 4),
        ):
            request_id += 1
            location = request(
                process,
                request_id,
                "textDocument/definition",
                {
                    "textDocument": {"uri": scope_uri},
                    "position": {"line": line, "character": character},
                },
            )
            assert location["range"]["start"]["line"] == 5, name
            assert location["range"]["start"]["character"] == declaration_character, name

            request_id += 1
            highlights = request(
                process,
                request_id,
                "textDocument/documentHighlight",
                {
                    "textDocument": {"uri": scope_uri},
                    "position": {"line": line, "character": character},
                },
            )
            assert len(highlights) == 2, name

        notify(
            process,
            "textDocument/didChange",
            {
                "textDocument": {"uri": scope_uri, "version": 2},
                "contentChanges": [
                    {
                        "text": original.replace(
                            "def f(value=value):",
                            "def f(value=value, other=value):",
                        )
                    }
                ],
            },
        )
        read_until(process.stdout, method="textDocument/publishDiagnostics")

        notify(
            process,
            "workspace/didChangeConfiguration",
            {"settings": {"targetVersion": [3, 14]}},
        )
        read_until(process.stdout, method="textDocument/publishDiagnostics")

        request_id += 1
        replaced_definition = request(
            process,
            request_id,
            "textDocument/definition",
            {
                "textDocument": {"uri": scope_uri},
                "position": {"line": 2, "character": 12},
            },
        )
        assert replaced_definition["range"]["start"]["line"] == 0

        request_id += 1
        shutdown = request(process, request_id, "shutdown", None)
        assert shutdown is None
        notify(process, "exit", None)
        process.stdin.close()
        assert process.wait(timeout=10) == 0
        assert process.stderr.read() == b""
    finally:
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=5)
