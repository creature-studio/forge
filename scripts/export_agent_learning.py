#!/usr/bin/env python3
"""Export explicitly labeled Forge Agent screen samples for offline training.

The runtime log stores sparse hashed features, never raw terminal text.
User feedback overrides an earlier native label for the same sample.
"""
from __future__ import annotations

import argparse
import json
import os
from collections import Counter
from pathlib import Path


def default_log() -> Path:
    root = Path(os.environ.get("FORGE_HOME", Path.home() / ".forge"))
    return root / "learning" / "observations.jsonl"


def read_records(path: Path) -> list[dict]:
    records: list[dict] = []
    for line_no, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        if not line.strip():
            continue
        try:
            record = json.loads(line)
        except json.JSONDecodeError as error:
            raise SystemExit(f"{path}:{line_no}: invalid JSON: {error}") from error
        if not isinstance(record, dict):
            raise SystemExit(f"{path}:{line_no}: expected a JSON object")
        records.append(record)
    return records


def merged_frames(log: Path):
    # The rotated file is older; process it first so later feedback in the
    # active log can override a native label from the earlier frame.
    paths = [log.with_name("observations.1.jsonl"), log]
    frames: dict[str, dict] = {}
    feedback: dict[str, str] = {}

    for path in paths:
        if not path.exists():
            continue
        for record in read_records(path):
            kind = record.get("type")
            sample_id = record.get("sample_id")
            if not isinstance(sample_id, str):
                continue
            if kind == "frame":
                frames[sample_id] = record
            elif kind == "feedback":
                label = record.get("label")
                if isinstance(label, str):
                    feedback[sample_id] = label

    for sample_id, frame in frames.items():
        if sample_id in feedback:
            yield dict(frame, label=feedback[sample_id], label_source="user")
        else:
            yield frame


def export(log: Path, output: Path) -> tuple[int, Counter, Counter]:
    # Read the logs before opening the destination, including on parse failure.
    frames = list(merged_frames(log))
    output.parent.mkdir(parents=True, exist_ok=True)
    label_counts: Counter = Counter()
    profile_counts: Counter = Counter()
    written = 0
    with output.open("w", encoding="utf-8") as stream:
        for frame in frames:
            sample_id = frame["sample_id"]
            label = frame.get("label")
            if not isinstance(label, str):
                continue
            source = frame.get("label_source") or "native"
            features = frame.get("features")
            if not isinstance(features, list) or not all(
                isinstance(value, int) and 0 <= value < 8192 for value in features
            ):
                continue
            row = {
                "schema": 1,
                "sample_id": sample_id,
                "session_id": frame.get("session_id"),
                "profile": frame.get("profile"),
                "revision": frame.get("revision"),
                "captured_at_ms": frame.get("captured_at_ms"),
                "height": frame.get("height"),
                "width": frame.get("width"),
                "prediction": frame.get("prediction"),
                "label": label,
                "label_source": source,
                "features": features,
            }
            stream.write(json.dumps(row, ensure_ascii=False, separators=(",", ":")) + "\n")
            label_counts[label] += 1
            profile_counts[str(row["profile"])] += 1
            written += 1
    return written, label_counts, profile_counts


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", type=Path, default=default_log())
    parser.add_argument("--output", type=Path, default=Path("target/agent-learning-labelled.jsonl"))
    args = parser.parse_args()
    if not args.input.exists() and not args.input.with_name("observations.1.jsonl").exists():
        raise SystemExit(f"No learning log found at {args.input}")
    count, labels, profiles = export(args.input, args.output)
    print(f"Exported {count} labeled samples to {args.output}")
    print("Labels:", dict(sorted(labels.items())))
    print("Profiles:", dict(sorted(profiles.items())))
    print("Unlabeled frames were excluded; user corrections override native labels.")


if __name__ == "__main__":
    main()
