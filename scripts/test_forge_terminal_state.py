from io import BytesIO, StringIO
import contextlib
import json
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest import mock

import forge_terminal_state as classifier
import train_forge_terminal_state as bootstrap

class TerminalStateTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.model = bootstrap.fit()

    def test_seed_evaluation_and_reproducibility(self):
        second = bootstrap.fit()
        self.assertEqual(second.weights, self.model.weights)
        result = bootstrap.evaluate(second)
        self.assertEqual(result["validation"]["cases"], 150)
        self.assertEqual(result["validation"].get("false_idle", 0), 0)

    def test_no_readiness_claim_on_text_draft_conflict_or_eof(self):
        for lines in [
            ["here is a completed transcript"],
            ["› unsent command"],
            ["› Ask Codex to do anything", "esc to interrupt", "⣟ Generating..."],
            ["› Ask Codex to do anything", "Run this command?", "1. Allow once"],
        ]:
            result = classifier.render(self.model, {"lines": lines})
            self.assertNotEqual(result["state"], "idle", lines)
            self.assertTrue(result["advisory_only"])
        self.assertEqual(classifier.render(self.model, {"lines": [">"], "eof": True})["state"], "unknown")

    def test_verified_stream_is_incremental_and_separate(self):
        with tempfile.TemporaryDirectory() as d:
            active = Path(d) / "active.json"
            candidate = Path(d) / "candidate.json"
            self.model.save(active)
            before = active.read_bytes()
            different = classifier.Model.load(active)
            raw = json.dumps({"schema": 1, "features": classifier.feature_vector(["Run this command?", "1. Allow once"]),
                              "label":"blocked", "source":"native_verified"}).encode() + b"\n"
            summary = classifier.learn_stream(different, BytesIO(raw * 3), candidate, every=2)
            self.assertEqual(summary["samples"], 3)
            self.assertFalse(summary["auto_promoted"])
            self.assertEqual(classifier.Model.load(candidate).count, self.model.count + 3)
            self.assertEqual(active.read_bytes(), before)
            self.assertNotIn(b"Run this command", candidate.read_bytes())
            with self.assertRaisesRegex(ValueError, "verified"):
                classifier.learn_stream(different, BytesIO(raw.replace(b"native_verified", b"model_prediction")), candidate)

    def test_live_hints_debounce_and_drop_on_capture_error(self):
        ready = {"lines": ["› Ask Codex to do anything"], "eof": False}
        args = SimpleNamespace(model=classifier.DEFAULT_MODEL, forge="unused", session="test",
                               count=3, interval=1, all_samples=True)
        out = StringIO()
        with mock.patch.object(classifier, "capture", side_effect=[ready, ready, RuntimeError("gone")]), \
             mock.patch.object(classifier.time, "sleep"), contextlib.redirect_stdout(out):
            classifier.watch(args)
        actual = [json.loads(row) for row in out.getvalue().splitlines()]
        self.assertEqual([x["state"] for x in actual], ["unknown", "idle", "unknown"])
        self.assertTrue(all(x["advisory_only"] for x in actual))

if __name__ == "__main__":
    unittest.main()
