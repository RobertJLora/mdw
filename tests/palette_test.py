#!/usr/bin/env python3
"""Check custom colors in the real reader. Requires pyte and a release build."""

import json
import tempfile
import unittest
from pathlib import Path

from pty_test import ROOT, Reader

PACK = ROOT / "examples/palette.json"


class TestPalette(unittest.TestCase):
    def title_color(self, path, **env):
        reader = Reader(path, **env)
        try:
            self.assertIn("Coast", reader.screen.display[0])
            return "#" + reader.screen.buffer[0][reader.screen.display[0].index("Coast")].fg
        finally:
            reader.close()

    def test_automatic_file_override_and_invalid_file(self):
        pair = json.loads(PACK.read_text())
        with tempfile.TemporaryDirectory() as tmp:
            sample = Path(tmp) / "Sample.md"
            sample.write_text("# Coast\n")
            builtin = self.title_color(sample, MDW_THEME="light")
            config = Path(tmp) / ".config/mdw/palette.json"
            config.parent.mkdir(parents=True)
            config.write_bytes(PACK.read_bytes())
            for theme, mode in [("light", "Day"), ("dark", "Night")]:
                want = pair[mode]["title"].lower()
                self.assertEqual(self.title_color(sample, MDW_THEME=theme), want)
            self.assertEqual(
                self.title_color(sample, MDW_THEME="light", MDW_PALETTE="default"),
                builtin,
            )
            config.write_text('{"Day": {"title": "#ff0000"}}')
            self.assertEqual(self.title_color(sample, MDW_THEME="light"), builtin)
            self.assertEqual(
                self.title_color(sample, MDW_THEME="light", MDW_PALETTE=str(PACK)),
                pair["Day"]["title"].lower(),
            )


if __name__ == "__main__":
    unittest.main(verbosity=2)
