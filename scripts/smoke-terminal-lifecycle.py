#!/usr/bin/env python3
"""Linux PTY lifecycle: exit and EOF, parent-first cleanup, isolation and retry."""
import os
from pathlib import Path
import runpy
import select
import signal
import subprocess
import sys
import tempfile
import time

request = runpy.run_path(str(Path(__file__).with_name("smoke-terminal-runtime.py")))["request"]
fixture = r"""
import os, signal, sys, time
from pathlib import Path
signal.signal(signal.SIGHUP, signal.SIG_IGN)
r, w = os.pipe()
child = os.fork()
if child == 0:
    os.close(r)
    if sys.argv[1] == "separate":
        os.setsid()  # No longer ours. Deliberately keep this slave open.
    elif sys.argv[1] in ("parent-first", "redirected"):
        os.setpgid(0, 0)
        if sys.argv[1] == "redirected":
            # Closing the PTY does not itself prove a job has exited.
            with open(os.devnull, "rb+") as null:
                for target in (0, 1, 2):
                    os.dup2(null.fileno(), target)
    os.write(w, b"1")
    os.close(w)
    if sys.argv[1].startswith("late-fork-"):
        # The test opens this gate only after the leader was reaped.
        signal.alarm(20)
        while not Path("fork").exists():
            time.sleep(.01)
        if os.fork() == 0:
            os.setpgid(0, 0)
            if sys.argv[1] != "late-fork-pty":
                with open(os.devnull, "rb+") as null:
                    for target in (0, 1, 2):
                        os.dup2(null.fileno(), target)
            Path("grand.tmp").write_text(str(os.getpid()))
            Path("grand.tmp").rename("grand")
        elif sys.argv[1] == "late-fork-orphan":
            os._exit(0)
    if sys.argv[1] == "leave-late":
        deadline = time.monotonic() + 10
        while not Path("move").exists() and time.monotonic() < deadline:
            time.sleep(.025)
        os.setsid()
        Path("moved").touch()
    time.sleep(20)
    os._exit(0)
os.close(w)
assert os.read(r, 1) == b"1"
Path("child").write_text(str(child))
input()
os._exit(37)
"""


def check(host_bin, case):
    with tempfile.TemporaryDirectory(prefix="fg-life-") as directory:
        path = Path(directory) / "host.sock"
        host = subprocess.Popen([host_bin, str(path)], start_new_session=True)
        fds = []
        ids = set()

        def call(msg, data=b''):
            return request(path, msg, data)[0]

        def launch(args):
            info = call({"Create": {"program": sys.executable, "args": ["-u", "-c", *args],
                                    "cwd": directory, "rows": 24, "cols": 80}})["Created"]
            ids.add(info["id"])
            fds.append(os.pidfd_open(info["pid"]))
            return info["id"]

        def until(predicate):
            end = time.monotonic() + 5
            while not predicate():
                assert time.monotonic() < end, case
                time.sleep(.025)

        def query(cursor=None):
            return call({"Registry": {"after": cursor, "wait_ms": 400}})["Registry"]

        def ready(fd, ms=0):
            return bool(select.select([fd], [], [], ms / 1000)[0])

        def close(sid):
            call({"Terminate": {"id": sid}})
            ids.remove(sid)

        try:
            until(lambda: path.exists())
            peer = launch(["input()"])
            peer_fd = fds[-1]
            if case == "natural":
                sid = launch(["input(); raise SystemExit(37)"])
            else:
                sid = launch([fixture, case])
                until(lambda: (Path(directory) / "child").stat().st_size
                      if (Path(directory) / "child").exists() else False)
                job = int((Path(directory) / "child").read_text())
                fds.append(os.pidfd_open(job))
                job_fd = fds[-1]
            cursor = query()["cursor"]
            assert not query(cursor)["sessions"], "idle registry must not churn"
            call({"Input": {"id": sid}}, b"exit\n")
            until(lambda: any(i["id"] == sid and i["exit_code"] == 37 for i in call("List")["Sessions"]))
            if case == "natural":
                # Never create/remove another session between these observations.
                until(lambda: any(i["id"] == sid and i["archive_bytes"] is not None
                                  for i in call("List")["Sessions"]))
                update = query(cursor)
                assert update["cursor"] != cursor, "natural exit missed by registry"
                assert any(i["id"] == sid and i["exit_code"] == 37 and i["eof"]
                           for i in update["sessions"]), update
                # EOF and wait can race. Each can advance at most once.
                if update["cursor"]["revision"] == cursor["revision"] + 1:
                    update = query(update["cursor"])
                assert update["cursor"]["revision"] == cursor["revision"] + 2, update
                assert not query(update["cursor"])["sessions"], "repeat idle notification"
                close(sid)
            elif case.startswith("late-fork-"):
                owned_sid = os.getsid(job)
                (Path(directory) / "fork").touch()
                grand_file = Path(directory) / "grand"
                until(grand_file.exists)
                grand = int(grand_file.read_text())
                fds.append(os.pidfd_open(grand))
                grand_fd = fds[-1]
                assert os.getsid(grand) == owned_sid and os.getpgid(grand) == grand
                assert not ready(grand_fd)
                if case == "late-fork-orphan":
                    assert ready(job_fd, 1000)
                    until(lambda: any(i["id"] == sid and i["eof"] for i in call("List")["Sessions"]))
                    try:
                        close(sid)
                    except AssertionError as error:
                        assert "unverified" in str(error), error
                    else:
                        raise AssertionError("reported success without a live ownership witness")
                    assert not ready(grand_fd), "numeric SID alone must not authorize a kill"
                    assert any(i["id"] == sid for i in call("List")["Sessions"]), "retry record missing"
                    signal.pidfd_send_signal(grand_fd, signal.SIGKILL)
                    assert ready(grand_fd, 1000)
                close(sid)
                assert ready(job_fd) and ready(grand_fd), "late job still alive after close"
            elif case in ("separate", "leave-late"):
                if case == "leave-late":
                    # The job was ours when pinned, but no longer is.
                    (Path(directory) / "move").touch()
                    until(lambda: (Path(directory) / "moved").exists())
                try:
                    close(sid)
                except AssertionError as error:
                    assert "unverified" in str(error), error
                else:
                    raise AssertionError("claimed successful cleanup with slave still open")
                assert not ready(job_fd), "unowned session signalled"
                assert any(i["id"] == sid for i in call("List")["Sessions"]), "retry record missing"
                signal.pidfd_send_signal(job_fd, signal.SIGKILL)
                assert ready(job_fd, 1000)
                close(sid)
            else:
                assert not ready(job_fd), "detach or natural exit killed background job"
                if case == "redirected":
                    until(lambda: any(i["id"] == sid and i["eof"] for i in call("List")["Sessions"]))
                update = query(cursor)
                close(sid)
                assert ready(job_fd, 1000), "parent reaped but job still alive after close"
                assert any(i["id"] == sid and i["exit_code"] == 37 and i["eof"] == (case == "redirected")
                           for i in update["sessions"]), "incorrect exit/EOF snapshot"
            assert not ready(peer_fd), "unrelated session affected"
            assert [i["id"] for i in call("List")["Sessions"]] == [peer]
            close(peer)
            call("Shutdown")
            host.wait(timeout=5)
        finally:
            for fd in fds:
                try:
                    signal.pidfd_send_signal(fd, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                os.close(fd)
            if host.poll() is None:
                host.terminate()
                host.wait(timeout=5)


if __name__ == "__main__":
    failed = []
    for case in ("natural", "parent-first", "redirected", "separate", "leave-late",
                 "late-fork-pty", "late-fork-redirected", "late-fork-orphan"):
        try:
            check(sys.argv[1] if len(sys.argv) > 1 else "target/debug/examples/host", case)
        except Exception as exc:
            failed.append((case, repr(exc)))
            print("FAIL:", case, exc, flush=True)
        else:
            print("PASS:", case, flush=True)
    if failed:
        raise SystemExit(str(failed))
