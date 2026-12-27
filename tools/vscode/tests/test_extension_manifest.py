import json
from pathlib import Path

import pytest


EXTENSION_ROOT = Path(__file__).resolve().parents[1]


@pytest.fixture(scope="module")
def package():
    return json.loads(
        (EXTENSION_ROOT / "package.json").read_text(encoding="utf-8")
    )


@pytest.fixture(scope="module")
def language():
    return json.loads(
        (EXTENSION_ROOT / "language-configuration.json").read_text(
            encoding="utf-8"
        )
    )


def test_enaml_language_registration(package):
    languages = package["contributes"]["languages"]
    enaml = next(language for language in languages if language["id"] == "enaml")
    assert ".enaml" in enaml["extensions"]
    assert "Enaml" in enaml["aliases"]
    assert enaml["configuration"] == "./language-configuration.json"


def test_textmate_grammar_attachment(package):
    grammars = package["contributes"]["grammars"]
    enaml = next(grammar for grammar in grammars if grammar["language"] == "enaml")
    assert enaml["scopeName"] == "source.enaml"
    grammar_path = EXTENSION_ROOT / enaml["path"].removeprefix("./")
    assert grammar_path.is_file()


def test_custom_semantic_tokens_map_to_textmate_scopes(package):
    mappings = package["contributes"]["semanticTokenScopes"]
    enaml = next(mapping for mapping in mappings if mapping["language"] == "enaml")
    scopes = enaml["scopes"]
    assert "keyword.control.python.enaml" in scopes["pythonKeyword"]
    assert "variable.language.self.enaml" in scopes["implicitSelf"]
    assert "variable.other.member.enaml" in scopes["attributeUse"]


def test_conservative_language_configuration(language):
    assert language["comments"]["lineComment"] == "#"
    assert ["(", ")"] in language["brackets"]
    assert ["\"", "\""] in language["autoClosingPairs"]
    assert "increaseIndentPattern" in language["indentationRules"]


def test_executable_path_setting(package):
    properties = package["contributes"]["configuration"]["properties"]
    setting = properties["enaml-lsp.path"]
    assert setting["type"] == "string"
    assert setting["default"] == ""


def test_language_client_dependency(package):
    assert package["dependencies"]["vscode-languageclient"].startswith("^9.")


def test_extension_uses_language_client_not_spawn():
    extension = (EXTENSION_ROOT / "extension.js").read_text(encoding="utf-8")
    assert "LanguageClient" in extension
    assert "vscode-languageclient/node" in extension
    assert "require(\"child_process\")" not in extension


def test_extension_reloads_process_configuration():
    extension = (EXTENSION_ROOT / "extension.js").read_text(encoding="utf-8")
    assert "readServerSettings(context)" in extension
    assert 'onDidChangeConfiguration' in extension
    assert 'event.affectsConfiguration("enaml-lsp.path")' in extension


def test_extension_configures_language_client_trace():
    extension = (EXTENSION_ROOT / "extension.js").read_text(encoding="utf-8")
    assert "setTrace(traceLevel(trace))" in extension
    assert "Trace.Verbose" in extension


def test_extension_host_acceptance_asserts_lsp_features():
    test = (EXTENSION_ROOT / "tests" / "extension_host.test.js").read_text(
        encoding="utf-8"
    )
    assert "getDiagnostics(document.uri)" in test
    assert "sendRequest" in test
    assert 'vscode.commands.getCommands(true)' in test
    assert "WorkspaceEdit" in test
    assert "_getActiveServerPid" in test
    assert "isProcessAlive" in test
    assert "isProcessAlive(firstPid)" in test
    assert "isProcessAlive(secondPid)" in test
    assert "enaml-lsp.restart" in test


def test_extension_host_configures_before_open_and_has_startup_race():
    runner = (EXTENSION_ROOT / "tests" / "run_extension_host.js").read_text(
        encoding="utf-8"
    )
    startup = (EXTENSION_ROOT / "tests" / "startup_race.test.js").read_text(
        encoding="utf-8"
    )
    assert "launchArgs: []" in runner
    assert "startup_race.test.js" in runner
    assert "executeCommand(\"enaml-lsp.restart\")" in startup
    assert "ENAML_LSP_STARTUP_RACE" in startup
    assert 'startup.state, "starting"' in startup
    assert "startup.startPending, true" in startup
    assert "_getLifecycleTransitions" in startup


def test_extension_serializes_startup_restart_and_dispose():
    extension = (EXTENSION_ROOT / "extension.js").read_text(encoding="utf-8")
    assert "lifecycle.startPromise" in extension
    assert "_serverProcess" not in extension
    assert "enaml/processInfo" in extension
    assert "enaml/processExit" in extension
    assert "_getLastChildExitCode" in extension
    assert "telemetry.pid === activeChildPid" in extension
    assert "const pendingStart = lifecycle.startPromise" in extension
    assert "markStartFailed" in extension
    assert "markDisposed" in extension
    assert "await lifecycle.startPromise" in extension


def test_trace_extra_environment_and_commands(package):
    properties = package["contributes"]["configuration"]["properties"]
    assert properties["enaml-lsp.trace"]["default"] == "messages"
    assert properties["enaml-lsp.extraEnvironment"]["default"] == {}

    commands = {
        command["command"] for command in package["contributes"]["commands"]
    }
    assert "enaml-lsp.restart" in commands
    assert "enaml-lsp.openLog" in commands


def test_dynamic_diagnostics_mode_setting(package):
    properties = package["contributes"]["configuration"]["properties"]
    setting = properties["enaml-lsp.diagnosticsMode"]
    assert setting["default"] == "normal"
    assert setting["enum"] == ["normal", "strict"]


def test_inlay_hints_setting_defaults_off(package):
    properties = package["contributes"]["configuration"]["properties"]
    setting = properties["enaml-lsp.inlayHints"]
    assert setting["type"] == "boolean"
    assert setting["default"] is False
