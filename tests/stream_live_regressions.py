"""Pure mocked regression tests; never calls real ydotool or compositor."""
import importlib.util
import pathlib
import tempfile
import unittest
from argparse import Namespace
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

    def test_focus_loss_pauses_and_resumes_without_uncertainty(self):
        t = self.make()
        t.shown = "hello"
        t.focused = lambda: False
        with patch.object(t, "_run") as run:
            self.assertFalse(t.replace("hello world"))
            self.assertFalse(t.uncertain)
            run.assert_not_called()
            # То же содержимое не требует ввода и безопасно подтверждается.
            self.assertTrue(t.replace("hello"))
            run.assert_not_called()
            t.focused = lambda: True
            self.assertTrue(t.replace("hello world"))
            self.assertEqual(t.action, "applied")
            self.assertEqual(t.shown, "hello world")
            self.assertEqual(run.call_count, 2)  # wl-copy + ydotool

    def test_focus_lost_between_delete_and_paste_never_retries(self):
        t = self.make()
        t.shown = "hello old"
        with patch.object(t, "focused", side_effect=[True, True, False]), patch.object(t, "_run", return_value=True) as run:
            self.assertFalse(t.replace("hello new"))
            self.assertTrue(t.uncertain)
            self.assertFalse(t.replace("hello new"))
            self.assertEqual(run.call_count, 1)

    def test_modifier_wait_failure_is_retryable(self):
        t = self.make()
        t.shown = "hello"
        t.wait_mods = lambda *_: False
        with patch.object(t, "_run") as run:
            self.assertFalse(t.replace("hello world"))
            self.assertFalse(t.uncertain)
            self.assertEqual(t.shown, "hello")
            run.assert_not_called()
            t.wait_mods = lambda *_: True
            self.assertTrue(t.replace("hello world"))
            self.assertEqual(t.shown, "hello world")

    def test_guard_before_and_after_word_boundary(self):
        t = self.make()
        # p=2 < ceil(10*0.55)=6, не граница слова — guard срабатывает сразу
        t.shown = "abcdefghij"
        with patch.object(t, "_run") as run:
            self.assertTrue(t.replace("abXXXXXXXX", guard=True))
            self.assertEqual(t.action, "kept")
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

    def test_apply_final_replaces_draft_tail(self):
        with tempfile.TemporaryDirectory() as d:
            shown = d + "/shown"; final = d + "/final"; result = d + "/result"
            open(shown, "w").write("Окей, я подкинул")
            open(final, "w").write("Окей, я подкинул SSD.")
            a = Namespace(target="0x123", dry=True, shown_file=shown, apply_final=final, result=result)
            patch.object(live, "log").start()
            self.addCleanup(patch.stopall)
            with patch.object(live.Typer, "focused", return_value=True):
                self.assertEqual(live.run_apply_final(a), 0)
            self.assertEqual(open(result).read(), "applied")
            self.assertEqual(open(shown).read(), "Окей, я подкинул SSD.")

    def test_apply_final_identical_is_applied_without_input(self):
        with tempfile.TemporaryDirectory() as d:
            shown = d + "/shown"; final = d + "/final"; result = d + "/result"
            open(shown, "w").write("готово")
            open(final, "w").write("готово")
            a = Namespace(target="0x123", dry=True, shown_file=shown, apply_final=final, result=result)
            patch.object(live, "log").start()
            self.addCleanup(patch.stopall)
            with patch.object(live.Typer, "_run") as run, patch.object(live.Typer, "focused", return_value=True):
                self.assertEqual(live.run_apply_final(a), 0)
                run.assert_not_called()
            self.assertEqual(open(result).read(), "applied")

    def test_apply_final_unfocused_is_postponed_without_mutation(self):
        with tempfile.TemporaryDirectory() as d:
            shown = d + "/shown"; final = d + "/final"; result = d + "/result"
            open(shown, "w").write("черновик")
            open(final, "w").write("итог")
            a = Namespace(target="0x123", dry=True, shown_file=shown, apply_final=final, result=result)
            patch.object(live, "log").start()
            self.addCleanup(patch.stopall)
            with patch.object(live.Typer, "_run") as run, patch.object(live.Typer, "focused", return_value=False), \
                 patch.object(live, "time") as tm:
                tm.monotonic.side_effect = [0.0, 0.0, 5.0, 5.0, 5.0]
                self.assertEqual(live.run_apply_final(a), 2)
                run.assert_not_called()
            self.assertEqual(open(result).read(), "postponed")
            self.assertEqual(open(shown).read(), "черновик")

    def test_apply_final_partial_failure_is_uncertain_not_retried(self):
        with tempfile.TemporaryDirectory() as d:
            shown = d + "/shown"; final = d + "/final"; result = d + "/result"
            open(shown, "w").write("hello old")
            open(final, "w").write("hello new")
            a = Namespace(target="0x123", dry=True, shown_file=shown, apply_final=final, result=result)
            patch.object(live, "log").start()
            patch.object(live.time, "sleep").start()
            self.addCleanup(patch.stopall)
            with patch.object(live.Typer, "_run", return_value=False) as run, \
                 patch.object(live.Typer, "focused", return_value=True), \
                 patch.object(live.Typer, "wait_mods", return_value=True):
                self.assertEqual(live.run_apply_final(a), 2)
                self.assertEqual(run.call_count, 1)
            self.assertEqual(open(result).read(), "uncertain")

if __name__ == "__main__":
    unittest.main()
