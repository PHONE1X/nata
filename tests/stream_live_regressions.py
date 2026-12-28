"""Pure mocked regression tests; never calls real ydotool or compositor."""
import importlib.util
import pathlib
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("live", pathlib.Path(__file__).resolve().parents[1] / "lib/stream_live.py")
live = importlib.util.module_from_spec(spec)
spec.loader.exec_module(live)

class Tests(unittest.TestCase):
    def make(self):
        t = live.Typer("0x123", dry=True)
        t.focused = lambda: True
        t.wait_mods = lambda *_: True
        self.addCleanup(patch.stopall)
        patch.object(live, "log").start()
        patch.object(live.time, "sleep").start()
        return t

    def test_partial_delete_failure_never_retries(self):
        t = self.make()
        t.shown = "hello old"
        with patch.object(t, "_run", return_value=False) as run:
            self.assertFalse(t.replace("hello new"))
            self.assertTrue(t.uncertain)
            self.assertFalse(t.replace("hello new"))
            self.assertFalse(t.clear())
            self.assertEqual(run.call_count, 1)

    def test_paste_failure_after_delete_never_retries(self):
        t = self.make()
        t.shown = "hello old"
        with patch.object(t, "_run", side_effect=[True, True, False]) as run:
            self.assertFalse(t.replace("hello new"))
            self.assertFalse(t.replace("hello new", guard=True))
            self.assertEqual(run.call_count, 3)

    def test_guard_after_word_boundary(self):
        t = self.make()
        t.shown = "a abcdefghij"
        with patch.object(t, "_run") as run:
            self.assertTrue(t.replace("a abcdefXYZ", guard=True))
            self.assertEqual(t.action, "kept")
            run.assert_not_called()

    def test_focus_loss_with_draft(self):
        t = self.make()
        t.shown = "hello"
        t.focused = lambda: False
        with patch.object(t, "_run") as run:
            self.assertFalse(t.replace("hello"))
            self.assertTrue(t.uncertain)
            t.focused = lambda: True
            self.assertFalse(t.replace("hello world"))
            run.assert_not_called()

    def test_focus_lost_during_clear(self):
        t = self.make()
        t.shown = "hello"
        with patch.object(t, "focused", side_effect=[True, False]), patch.object(t, "_run") as run:
            self.assertFalse(t.clear())
            run.assert_not_called()

    def test_missing_state_is_not_empty_recording(self):
        with tempfile.TemporaryDirectory() as d:
            self.assertEqual(live.read_state(d + "/missing"), ("missing", ""))

    def test_unknown_target_is_not_focused(self):
        self.assertFalse(live.Typer("").focused())

if __name__ == "__main__":
    unittest.main()
