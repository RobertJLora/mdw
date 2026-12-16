#!/usr/bin/env python3
"""Exercise the actual terminal protocol. Requires pyte and a release build."""

import fcntl
import os
import pty
import re
import select
import signal
import struct
import tempfile
import termios
import time
import unittest
from pathlib import Path
from typing import ClassVar

import pyte

ROOT = Path(__file__).resolve().parents[1]
EXE = Path(os.environ.get("TEST_MDW", ROOT / "target/release/mdw"))
END = b"\x1b[?2026l"


# pyte lacks SU/SD. MDW does both at the first row of the scroll region.
class Emulator(pyte.ByteStream):
    csi: ClassVar = dict(pyte.ByteStream.csi, S="delete_lines", T="insert_lines")


class Reader:
    def __init__(self, path, w=66, h=18, argv=None, **settings):
        self.path = path
        self.screen = pyte.Screen(w, h)
        self.stream = Emulator(self.screen)
        self.start = time.monotonic()
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            try:
                self.fd = 1
                self.size(w, h)
                env = {
                    k: v
                    for k, v in os.environ.items()
                    if not k.startswith(("MDW_", "REX_"))
                }
                env.update(
                    HOME=str(path.parent),
                    TERM="xterm-256color",
                    MDW_THEME="dark",
                    MDW_RESTORE="0",
                    MDW_IMAGES="0",
                )
                env.update(settings)
                os.execve(str(EXE), [str(EXE), *(argv or [str(path)])], env)
            finally:
                os._exit(127)
        self.pending = b""
        self.last = self.frame()
        self.ms = (time.monotonic() - self.start) * 1000

    def size(self, w, h):
        fcntl.ioctl(
            self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", h, w, w * 9, h * 19)
        )
        self.screen.resize(lines=h, columns=w)

    def recv(self, timeout):
        if not select.select([self.fd], [], [], max(timeout, 0))[0]:
            raise TimeoutError(
                f"no frame, terminal:\n{self.text}\n{self.pending[-500:]!r}"
            )
        data = os.read(self.fd, 262144)
        if not data:
            raise RuntimeError(f"child exited, {self.pending[-1000:]!r}")
        self.pending += data

    def frame(self, timeout=2):
        limit = time.monotonic() + timeout
        while END not in self.pending:
            self.recv(limit - time.monotonic())
        i = self.pending.index(END) + len(END)
        frame = self.pending[:i]
        self.pending = self.pending[i:]
        self.last = frame
        stripped = re.sub(
            rb"\x1b(?:_G.*?\x1b\\|\]8;;.*?\x1b\\)", b"", frame, flags=re.DOTALL
        )
        self.stream.feed(stripped)
        return frame

    @property
    def text(self):
        return "\n".join(s.rstrip() for s in self.screen.display)

    def until(self, what, timeout=2):
        limit = time.monotonic() + timeout
        while what not in self.text:
            self.frame(limit - time.monotonic())
        return self.text

    def press(self, keys):
        os.write(self.fd, keys.encode())
        self.frame()
        return self.text

    def close(self):
        if not self.pid:
            return
        try:
            os.write(self.fd, b"q")
            limit = time.monotonic() + 1
            while b"\x1b[?1049l" not in self.pending and time.monotonic() < limit:
                self.recv(limit - time.monotonic())
            self.reap()
        finally:
            # Release the master before waiting for a failed child with
            # unread frames. macOS can block tty close on a full buffer.
            os.close(self.fd)
            if self.pid:
                os.kill(self.pid, signal.SIGKILL)
                os.waitpid(self.pid, 0)
                self.pid = None

    def reap(self):
        for _ in range(100):
            pid, code = os.waitpid(self.pid, os.WNOHANG)
            if pid:
                self.pid = None
                assert code == 0, code
                return
            time.sleep(0.005)
        raise TimeoutError("failed to exit")


class TestPty(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.file = Path(tmp.name) / "reader.md"
        self.sample = "# On the ridge\n\n" + "\n\n".join(
            f"## Section {n:02d}\n\nPass {n:02d} has beautiful views."
            for n in range(1, 51)
        )
        self.file.write_text(self.sample)

    def launch(self, *args, **kwargs):
        self.r = Reader(self.file, *args, **kwargs)
        self.addCleanup(self.r.close)
        return self.r

    def test_reading_wheel_keeps_all_events(self):
        rows = "\n".join(f"Row {i:03d}" for i in range(120))
        content = f"```text\n{rows}\n```\n"
        self.file.write_text(content)
        r = self.launch(80, 36)
        y = next(i for i, line in enumerate(r.screen.display) if "Row 005" in line)
        r.press("\x1b[<65;10;12M" * 4)
        self.assertIn("Row 011", r.screen.display[y], r.text)
        r.press("\x1b[<64;10;12M" * 4)
        self.assertIn("Row 005", r.screen.display[y], r.text)

    def test_percent_follows_scroll_position(self):
        def percent():
            return re.search(r"(\d+)%", r.screen.display[-1])[1]

        rows = "\n".join(f"Row {i:03d}" for i in range(120))
        self.file.write_text(f"```text\n{rows}\n```\n")
        r = self.launch(80, 36)
        self.assertEqual(percent(), "0", r.text)
        r.press("\x1b[<65;10;12M" * 28)
        self.assertIn(percent(), ("48", "49", "50"), r.text)
        r.press("G")
        self.assertEqual(percent(), "100", r.text)
        r.press("\x1b[<64;10;12M")
        self.assertIn(percent(), ("97", "98"), r.text)
        r.press("g")
        self.assertEqual(percent(), "0", r.text)
        r.close()
        self.file.write_text("# One screen\n\nShort.\n")
        r = self.launch(80, 36)
        self.assertEqual(percent(), "100", r.text)

    def test_focus_restores_lost_frame_without_moving(self):
        r = self.launch(REX_BLOCK="block:test")
        r.press("/Pass 28\r")
        r.until("Pass 28 has")
        before = r.text
        # A remounted terminal can lose its visible cells even though the
        # reader still has every row cached. No scrolling or file edit.
        r.screen.reset()
        r.press("\x1b[O\x1b[I")
        self.assertEqual(r.text, before)
        self.assertIn(b"\x1b[?25l", r.last)
        self.assertFalse(select.select([r.fd], [], [], 0.25)[0])

    def test_same_size_winch_restores_lost_frame(self):
        r = self.launch(REX_BLOCK="block:test")
        r.press("G")
        before = r.text
        r.screen.reset()
        os.kill(r.pid, signal.SIGWINCH)
        r.frame()
        self.assertEqual(r.text, before)

    def test_rex_recovers_once_after_resize_settles(self):
        r = self.launch(REX_BLOCK="block:test")
        r.size(80, 31)
        r.frame()
        before = r.text
        self.assertIn("On the ridge", before)
        # Lose the first resized frame while the adjacent pane has focus.
        r.screen.reset()
        r.frame()
        self.assertEqual(r.text, before)
        self.assertFalse(r.pending)
        self.assertFalse(select.select([r.fd], [], [], 0.35)[0])

    def test_text_documents_leave_the_mouse_alone(self):
        r = self.launch()
        self.assertNotIn(b"\x1b[?1002h", r.last)

    def test_paint_search_anchor(self):
        r = self.launch()
        self.assertIn("On the ridge", r.text)
        original = r.text
        print(f"first frame {r.ms:.1f} ms")
        initial = len(r.last)
        r.press("j")
        self.assertLess(len(r.last), initial // 2)
        r.press("k")
        self.assertEqual(r.text, original)
        r.press("/Pass 28\r")
        r.until("Pass 28 has")
        r.press("\x1b")
        before = r.screen.display[:-1]
        temp = self.file.with_suffix(".tmp")
        temp.write_text("# Start\n\n" + "Something new.\n\n" * 50 + self.sample)
        start = time.monotonic()
        temp.replace(self.file)
        r.frame()
        print(f"atomic save to paint {(time.monotonic() - start) * 1000:.1f} ms")
        self.assertEqual(before, r.screen.display[:-1])
        r.size(31, 20)
        r.frame()
        self.assertIn("Pass 28", r.text)
        self.assertNotIn("Pass 01", r.text)
        r.press("G")
        self.assertIn("100%", r.text)
        self.file.write_text(self.sample + "\n\nA final sentence.")
        r.until("A final sentence.")
        r.press("g")
        self.assertIn("On the ridge", r.text)

    def test_task_navigation(self):
        self.file.write_text("# Plan\n\n- [ ] Water\n- [X] Food\n\n" + self.sample)
        r = self.launch()
        self.assertIn("Tasks", r.press("x"))
        r.press("1\r")
        r.until("Task updated")
        self.assertIn("- [x] Water\n- [X] Food", self.file.read_text())
        self.assertIn("Contents", r.press("t"))
        r.press("section 30")
        r.until("Pass 30")
        r.press("\r")
        self.assertIn("Section 30", r.text)
        self.assertNotIn("Contents", r.text)
        r.press("?")
        self.assertIn("Commands", r.text)
        r.press("focus\r")
        self.assertNotIn("reader.md", r.text)
        self.assertIn("reader.md", r.press("F"))
        self.assertIn("Live", r.press("w"))
        self.assertIn("100%", r.text)
        r.press("k")
        self.assertNotIn("Live", r.text)

    def test_task_selection_across_changes(self):
        self.file.write_text("# Plan\n\n- [ ] Water\n- [ ] Food\n\n" + self.sample)
        r = self.launch()
        r.press("x")
        r.press("\x1b[B")
        r.size(42, 22)
        r.frame()
        r.press("\r")
        r.until("Task updated")
        self.assertIn("- [ ] Water\n- [x] Food", self.file.read_text())
        r.press("x")
        r.press("\x1b[B")
        new = "# Plan\n\n- [ ] Socks\n- [ ] Water\n- [x] Food\n\n" + self.sample
        self.file.write_text(new)
        r.until("File changed")
        r.press("\r")
        self.assertEqual(self.file.read_text(), new)

    def test_repeated_replacements(self):
        r = self.launch()
        for i in range(10):
            updated = f"# Version {i:02d}\n\n" + self.sample
            temp = self.file.with_suffix(".tmp")
            temp.write_text(updated)
            if i % 2 == 0:
                temp.replace(self.file)
            else:
                self.file.write_text(updated)
            r.until(f"Version {i:02d}", timeout=0.45)
        r.press("G")
        for _ in range(2):
            self.file.write_text("")
            time.sleep(0.045)
            self.file.write_text(updated)
            time.sleep(0.16)
        self.assertIn("100%", r.press("G"))

    def test_find_wrapped_phrase(self):
        self.file.write_text(
            "# A short guide\n\nThe ridge above the monastery is quiet on Sundays.\n\nThe ridge  \nabove the monastery."
        )
        r = self.launch(18, 19)
        r.press("/ridge above the monastery\r")
        r.until("1/1")
        self.assertIn("above", r.text)
        self.assertIn("monastery", r.text)
        r.size(82, 16)
        r.frame()
        self.assertIn("1/1", r.text)
        self.assertIn("The ridge above the monastery is quiet", r.text)
        r.press("\x1b")

    def test_idle_edit_during_search(self):
        r = self.launch()
        r.press("/olive")
        self.assertIn("0/0", r.text)
        self.file.write_text(self.sample.replace("On the ridge", "olive trees"))
        r.until("1/1")
        self.assertIn("olive trees", r.text)
        r.press("\x1b")
        self.assertNotIn("1/1", r.text)
        self.assertFalse(select.select([r.fd], [], [], 0.2)[0])

    def test_restore_and_editor(self):
        editor = self.file.parent / "editor"
        editor.write_text('#!/bin/sh\nprintf "\\n\\nEdited\\n" >> "$1"\n')
        editor.chmod(0o700)
        r = self.launch(MDW_RESTORE="1", MDW_EDITOR=str(editor))
        r.press("G")
        r.press("e")
        r.until("Edited")
        r.close()
        r = self.launch(MDW_RESTORE="1")
        self.assertIn("Edited", r.text)
        self.assertIn("100%", r.text)

    def test_media(self):
        pic = ROOT / "examples/rose-pine-palette.png"
        self.file.write_text(
            f"# Gallery\n\n![Palette]({pic})\n\n## After\n\nPlain text"
        )
        r = self.launch(66, 30, MDW_IMAGES="1", MDW_IMG_MEDIUM="d")
        if b"\x1b_G" not in r.last:
            r.frame()
        self.assertIn(b"\x1b_G", r.last)
        self.assertIn("\U0010eeee".encode(), r.last)
        r.press("z")
        self.assertIn(b"\x1b_G", r.last)
        r.press("+")
        r.press("0")
        r.press("\x1b")
        self.assertIn("Gallery", r.text)
        self.file.write_text("# No images\n\nGoodbye")
        r.until("Goodbye")
        self.assertIn(b"\x1b[?1002l", r.last)

    def test_theme_and_focus(self):
        r = self.launch(MDW_THEME="light")
        self.assertIn(b"38;2;105;74;148", r.last)
        self.assertNotIn("reader.md", r.press("F"))
        self.assertIn("reader.md", r.press("F"))
        r.press("j")
        self.assertIn(b"\x1b[1S", r.last)
        self.assertNotIn(b"\x1b[2J", r.last)

    def test_document_anchors_on_insertion(self):
        r = self.launch()
        r.press("t")
        r.press("13\r")
        r.until("Section 12")
        self.assertIn("Section 12", r.screen.display[0])
        self.file.write_text("New paragraph.\n\n" * 80 + self.sample)
        r.frame()
        self.assertIn("Section 12", r.screen.display[0])

    def test_search_during_streaming(self):
        r = self.launch()
        r.press("w")
        for i in range(18):
            with self.file.open("a") as f:
                f.write(f"\n\nIncoming {i:02d}")
            time.sleep(0.005)
        r.until("Incoming 17")
        self.assertIn("100%", r.text)
        self.assertIn("Live", r.text)
        r.press("k")
        self.assertNotIn("Live", r.text)

    def test_pause_even_on_last_page(self):
        r = self.launch()
        r.press("w")
        self.assertIn("Live mode off", r.press("w"))
        before = r.screen.display[:-2]
        self.file.write_text(self.sample + "\n\nMore text.\n\n" * 20 + "Last arrival")
        r.press("r")
        self.assertEqual(before, r.screen.display[:-2])
        self.assertNotIn("Last arrival", r.text)
        self.assertIn("Last arrival", r.press("G"))
        with self.file.open("a") as f:
            f.write("\n\nStill here")
        r.until("Still here")

    def test_signal_cleanup(self):
        r = self.launch()
        os.kill(r.pid, signal.SIGTERM)
        r.close()
        self.assertIn(b"\x1b[?25h", r.pending)
        self.assertIn(b"\x1b[?1049l", r.pending)


if __name__ == "__main__":
    unittest.main(verbosity=2)
