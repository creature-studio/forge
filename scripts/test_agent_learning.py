import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from agent_learning_dataset import LABELS, prepare
from export_agent_learning import export, merged_frames
from train_agent_learning import metrics, train_candidate


def frame(i):
    label = LABELS[i % 5]
    return dict(type="frame", schema=1, profile="agent:a", session_id=str(i // 30),
                sample_id=str(i), label=label, label_source="native_osc",
                features=[i, 1000 + i % 5], prediction=label)


def write_log(path, rows):
    path.write_text("".join(json.dumps(row) + "\n" for row in rows))


class LearningTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.log = Path(temp.name) / "observations.jsonl"

    def test_feedback_across_rotation(self):
        write_log(self.log.with_name("observations.1.jsonl"), [frame(0)])
        write_log(self.log, [dict(type="feedback", sample_id="0", label="failed")])
        dest = self.log.with_name("out.jsonl")
        export(self.log, dest)
        self.assertEqual(json.loads(dest.read_text())["label"], "failed")
        self.assertEqual(next(merged_frames(self.log))["label_source"], "user")

    def test_quality_and_review(self):
        frames = [frame(1), dict(frame(2), features=[1001, 1]),
                  dict(frame(3), features=[]), dict(frame(4), features=[True]),
                  dict(frame(5), label_source="rules"), dict(frame(6), session_id=""),
                  dict(frame(7), label=None), dict(frame(8), prediction="idle"),
                  dict(frame(9), features=[8192]), dict(frame(10), features=list(range(50))),
                  dict(frame(15), features=list(range(51))), frame(20),
                  dict(frame(25), features=frame(20)["features"])]
        rows, pending, report = prepare(frames, set())
        self.assertEqual(len(rows), 3)
        self.assertEqual(len(pending), 1)
        self.assertEqual(report["excluded"], dict(conflict=2, invalid=5, unlabeled=1,
                                                  similar=1, duplicate=1))
        self.assertEqual([r["reason"] for r in report["review"]],
                         ["conflict", "conflict", "native_disagreement", "unlabeled_priority_state"])

    def test_gates(self):
        frames = [frame(i) for i in range(300)]
        self.assertIn("need_300_new", prepare(frames[:-1], set())[2]["blockers"])
        for row in frames:
            row["session_id"] = row["label"]
        blockers = prepare(frames, set())[2]["blockers"]
        self.assertIn("need_10_sessions", blockers)
        for row in frames:
            if row["label"] != "failed":
                row["session_id"] = str(int(row["sample_id"]) // 20)
        self.assertIn("no_class_covered_split_found", prepare(frames, set())[2]["blockers"])
        for row in frames:
            row.update(session_id="same", label="idle")
        blockers = prepare(frames, set())[2]["blockers"]
        self.assertIn("need_20_failed", blockers)
        self.assertIn("session_over_30_percent", blockers)

    def test_metrics_missing_prediction(self):
        result = metrics([frame(i) for i in range(5)], [None, *LABELS[1:]])
        self.assertEqual(result["accuracy"], .8)
        self.assertEqual(result["confusion"][0][-1], 1)
        self.assertEqual(result["macro_f1"], .8)

    def test_failed_write_leaves_no_candidate(self):
        rows, pending, report = prepare([frame(i) for i in range(300)], set())
        root = self.log.parent / "candidates"
        with patch("train_agent_learning.fit", return_value=(([0],)*4, 1, {})), \
                patch("train_agent_learning.evaluate", return_value={}), \
                patch("numpy.savez", side_effect=OSError), self.assertRaises(OSError):
            train_candidate(root, rows, pending, report)
        self.assertEqual(list(root.iterdir()), [])

    def test_end_to_end(self):
        import numpy as np

        write_log(self.log, [frame(i) for i in range(300)] +
                  [dict(frame(300), profile="agent:b"), dict(frame(301), label=None, features=[777])])
        original = self.log.read_bytes()
        cmd = [sys.executable, str(Path(__file__).with_name("train_agent_learning.py")),
               "--input", str(self.log)]
        audit = subprocess.check_output(cmd, text=True)
        self.assertEqual([json.loads(r)["effective"] for r in audit.splitlines()], [300, 1])
        self.assertFalse((self.log.parent / "candidates").exists())
        cmd.extend(["--train", "agent:a"])
        result = json.loads(subprocess.check_output(cmd, text=True))
        ids = sum(result["split"].values(), [])
        self.assertEqual(len(ids), 10)
        self.assertEqual(len(set(ids)), 10)
        self.assertEqual(result["uncertain"][0]["sample_id"], "301")
        candidate = Path(result["candidate"])
        with np.load(candidate / "weights.npz") as weights:
            self.assertEqual(weights["w"].shape, (8192, 32))
            self.assertEqual(weights["v"].shape, (32, 5))
        self.assertGreater(result["test"]["macro_f1"], .9)
        again = subprocess.run(cmd, capture_output=True, text=True)
        self.assertEqual(again.returncode, 2)
        self.assertEqual(json.loads(again.stdout)["new"], 0)
        self.assertEqual(self.log.read_bytes(), original)
        self.assertEqual(len(list(candidate.parent.iterdir())), 1)


if __name__ == "__main__":
    unittest.main()
