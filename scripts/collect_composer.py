"""Local composer fixtures. No prompt is submitted."""
import argparse
import json
import tempfile
import time

from collect_grok_screens import collect
from test_forge_terminal_state_native_lifecycle import CODEX, OPENCODE, Fixture, fixture_env


def capture(mode, width, prompt):
    if mode == "grok":
        return collect(width, 36, prompt, composer=True)
    with tempfile.TemporaryDirectory(prefix="forge-classifier-cross-draft-",
                                     ignore_cleanup_errors=True) as d:
        f = Fixture(d, 36, width)
        try:
            oc = mode == "opencode"
            i = f.open("agent:"+mode, mode, OPENCODE if oc else CODEX,
                       ["--standalone"] if oc else [],
                       fixture_env(f, mode, "http://127.0.0.1:1"))

            def ready(s):
                t = s["terminal"]
                return not t["cursor_hidden"] and s["lines"][t["cursor"][0]].lstrip().startswith(
                    "┃" if oc else "›")

            _, ok = f.wait(i, ready, 20)
            if not ok:
                raise RuntimeError("composer did not appear")
            frames = []
            for key, phase in [(b"", "startup"), (b"a", "single"), ("中文".encode(), "wide"),
                               (b"\x15", "clear"), (prompt.encode(), "sentence"),
                               (b"\x01", "home"), (b"\x05", "end")]:
                if key:
                    f.rpc({"Input": {"id": i}}, key)
                time.sleep(1.4 if phase == "startup" else .55)
                s = f.snap(i)
                if phase == "single":
                    s, ok = f.wait(i, lambda v: v["terminal"]["cursor"][1] ==
                                   frames[0]["frame"]["terminal"]["cursor"][1]+1, 4)
                    if not ok:
                        raise RuntimeError("single character did not render")
                frames.append(dict(profile="agent:"+mode, width=width, phase=phase,
                                   frame=dict(lines=s["lines"], terminal=s["terminal"])))
            return frames
        finally:
            f.close()


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("out")
    p.add_argument("width", type=int)
    p.add_argument("--alternate", action="store_true")
    p.add_argument("agents", nargs="+", choices=["codex", "opencode", "grok"])
    args = p.parse_args()
    frames = []
    prompt = "Review docs/rust.md?" if args.alternate else "List five colors"
    for mode in args.agents:
        for sample in capture(mode, args.width, prompt):
            sample["prompt"] = prompt
            frames.append(sample)
    with open(args.out, "x") as out:
        json.dump(frames, out, ensure_ascii=False)
