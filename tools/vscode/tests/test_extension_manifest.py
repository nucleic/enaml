import json
import unittest
from pathlib import Path


EXTENSION_ROOT = Path(__file__).resolve().parents[1]


class ExtensionManifestTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.package = json.loads(
            (EXTENSION_ROOT / "package.json").read_text(encoding="utf-8")
        )
        cls.language = json.loads(
            (EXTENSION_ROOT / "language-configuration.json").read_text(
                encoding="utf-8"
            )
        )

    def test_enaml_language_registration(self):
        languages = self.package["contributes"]["languages"]
        enaml = next(language for language in languages if language["id"] == "enaml")
        self.assertIn(".enaml", enaml["extensions"])
        self.assertIn("Enaml", enaml["aliases"])
        self.assertEqual(
            enaml["configuration"],
            "./language-configuration.json",
        )

    def test_textmate_grammar_attachment(self):
        grammars = self.package["contributes"]["grammars"]
        enaml = next(grammar for grammar in grammars if grammar["language"] == "enaml")
        self.assertEqual(enaml["scopeName"], "source.enaml")
        grammar_path = EXTENSION_ROOT / enaml["path"].removeprefix("./")
        self.assertTrue(grammar_path.is_file())

    def test_conservative_language_configuration(self):
        self.assertEqual(self.language["comments"]["lineComment"], "#")
        self.assertIn(["(", ")"], self.language["brackets"])
        self.assertIn(["\"", "\""], self.language["autoClosingPairs"])
        self.assertIn("increaseIndentPattern", self.language["indentationRules"])


if __name__ == "__main__":
    unittest.main()
