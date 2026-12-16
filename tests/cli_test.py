#!/usr/bin/env python3
"""Check the real CLI with disposable files and isolated terminal launchers."""

import os
import select
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
EXE = Path(os.environ.get("TEST_MDW", ROOT / "target/release/mdw")).resolve()


class TestCLI(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        home = Path(temp.name).resolve()
        self.bin = home / "bin"
        self.bin.mkdir()
        self.doc = home / "- A 'quoted' test & file.md"
        self.doc.write_text(
            "# Quiet reader\n\nA real document with a [link](https://example.com).\n"
        )
        # No live launchers or inherited reader options.
        self.env = {
            "HOME": str(home),
            "PATH": str(self.bin),
            "TERM": "xterm-256color",
            "MDW_THEME": "dark",
        }
        self.capture = home / "args"

    def stub(self, name):
        stub = self.bin / name
        stub.write_text('#!/bin/sh\nprintf "%s\\0" "$0" "$@" > "$HOME/args"\n')
        stub.chmod(0o700)

    def cli(self, *args, **env):
        return subprocess.check_output(
            [EXE, *args, self.doc], env={**self.env, **env}, timeout=3
        )

    def captured(self):
        raw = self.capture.read_bytes().decode().split("\0")
        self.capture.unlink()
        self.assertEqual(raw[-1], "")
        return [Path(raw[0]).name, *raw[1:-1]]

    def test_pipe_and_plain(self):
        styled = self.cli()
        self.assertIn(b"\x1b[", styled)
        self.assertIn(b"Quiet reader", styled)
        self.assertIn(b"\x1b]8;", styled)
        plain = self.cli("--plain")
        self.assertNotIn(b"\x1b", plain)
        self.assertEqual(plain, self.cli(NO_COLOR="1"))
        self.assertNotIn(b"\x1b]8;", self.cli(MDW_LINKS="0"))

    def test_literal_filename(self):
        out = subprocess.check_output(
            [EXE, "--plain", "--", self.doc.name],
            cwd=self.doc.parent,
            env=self.env,
            timeout=3,
        )
        self.assertIn(b"Quiet reader", out)

    def test_truncation(self):
        self.doc.write_text("# Abc 🪶 done\n")
        out = self.cli("--plain", MDW_MAX_BYTES="8").decode()
        self.assertIn("Truncated", out)
        self.assertNotIn("\ufffd", out)
        self.assertNotIn("done", out)

    def links(self, text, **env):
        self.doc.write_text(text)
        start = time.monotonic()
        out = subprocess.check_output(
            [sys.executable, "-I", ROOT / "lib/mdw/links.py", "list", self.doc],
            cwd=self.doc.parent,
            env={**self.env, "PATH": os.environ["PATH"], **env},
            timeout=6,
        ).decode()
        self.assertLess(time.monotonic() - start, 1)
        return [line.split("\t")[1:3] for line in out.splitlines()]

    def test_link_lookup(self):
        folder = self.doc.parent
        (folder / "README.md").write_text("Wrong file")
        spaced = folder / "Older README.md"
        spaced.write_text("Right file")
        link = "[tour](<Older README.md>)"
        self.assertEqual(self.links(link), [["ok", str(spaced)]])
        self.assertEqual(self.links("x" * 50 + "\n" + link, MDW_MAX_BYTES="40"), [])
        self.assertEqual(self.links("README.mdx", MDW_MAX_BYTES="9"), [])
        self.assertEqual(
            self.links(link, MDW_MAX_BYTES=str(2**64 - 1)), [["ok", str(spaced)]]
        )
        label = "[README.md and `[`](<Older README.md>)"
        self.assertEqual(self.links(label), [["ok", str(spaced)]])
        self.assertEqual(self.links("[" * 200_000), [])
        deep = folder / "notes/deep.md"
        deep.parent.mkdir()
        deep.write_text("Deep")
        self.assertEqual(
            self.links("[deep](deep.md)", MDW_LINK_ROOT="notes"), [["ok", str(deep)]]
        )

    def test_follow_stops_on_a_permanent_error(self):
        with subprocess.Popen(
            [EXE, "--plain", "--follow", self.doc],
            env=self.env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        ) as proc:
            try:
                self.assertTrue(select.select([proc.stdout], [], [], 2)[0])
                self.doc.unlink()
                self.doc.mkdir()
                self.assertEqual(proc.wait(timeout=5), 1)
            finally:
                proc.kill()

    def test_follow(self):
        with subprocess.Popen(
            [EXE, "--plain", "--follow", self.doc], env=self.env, stdout=subprocess.PIPE
        ) as proc:
            try:

                def read():
                    self.assertTrue(select.select([proc.stdout], [], [], 2)[0])
                    return os.read(proc.stdout.fileno(), 10000)

                self.assertIn(b"Quiet reader", read())
                other = self.doc.with_suffix(".tmp")
                other.write_text("# Next edition")
                other.replace(self.doc)
                self.assertIn(b"Next edition", read())
                # Some editors leave a gap before the new file appears.
                self.doc.unlink()
                time.sleep(0.3)
                self.doc.write_text("# Slow edition")
                self.assertIn(b"Slow edition", read())
            finally:
                proc.terminate()
                proc.wait(timeout=2)

    def test_launch_rex(self):
        self.stub("rex")
        for flag, cmd in [("--split", "split"), ("--window", "run")]:
            self.cli(flag, REX_BLOCK="block:reader")
            args = self.captured()
            self.assertEqual(args[:2], ["rex", cmd])
            self.assertIn("block:reader", args)
            self.assertIn("--focus=false", args)
            if cmd == "split":
                self.assertIn("--split=right", args)
            self.assertEqual(args[-3:], ["--", str(EXE), str(self.doc)])

    def test_ghostty_argument_boundaries(self):
        self.stub("osascript")
        for flag, mode in [("--split", "split"), ("--window", "window")]:
            self.cli(flag, TERM_PROGRAM="ghostty")
            args = self.captured()
            self.assertEqual(args[:2], ["osascript", "-e"])
            self.assertNotIn(self.doc.name, args[2])
            self.assertEqual(
                args[3:7], [mode, str(EXE), str(self.doc), str(self.doc.parent)]
            )
            self.assertIn("MDW_THEME=dark", args)


if __name__ == "__main__":
    unittest.main(verbosity=2)
