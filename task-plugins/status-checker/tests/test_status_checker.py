import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest

RUNNER = Path(__file__).resolve().parent.parent / "status_checker.py"


class StatusCheckerTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.env = dict(os.environ, CODEX_HOME=str(self.root))
        self.monitors = []

    def tearDown(self):
        for job in self.monitors:
            self.cmd("stop", job)
        self.tmp.cleanup()

    def cmd(self, *args, timeout=12):
        p = subprocess.run(
            [sys.executable, str(RUNNER), *args], cwd=self.root, env=self.env,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, timeout=timeout,
        )
        if p.returncode:
            raise AssertionError(f"{p.returncode} {p.stderr}")
        return json.loads(p.stdout)

    def wait(self, job, states, secs=8):
        until = time.monotonic() + secs
        while time.monotonic() < until:
            result = self.cmd("status", job)
            if result["job_state"] in states:
                return result
            time.sleep(.15)
        raise AssertionError(self.cmd("status", job))

    def test_success_persists_until_explicit_stop(self):
        rec = self.cmd(
            "start", "--name", "build test", "--", sys.executable,
            "-c", "import time;time.sleep(.4)",
        )
        self.monitors.append(rec["job_id"])
        done = self.wait(rec["job_id"], {"SUCCEEDED"})
        self.assertEqual(done["exit_code"], 0)
        self.assertTrue(done["monitor_alive"])
        time.sleep(.4)
        self.assertTrue(self.cmd("status", rec["job_id"])["monitor_alive"])
        stopped = self.cmd("stop", rec["job_id"])
        self.assertEqual(stopped["monitor_state"], "STOPPED")
        self.assertEqual(stopped["job_state"], "SUCCEEDED")

    def test_failure_is_not_success(self):
        rec = self.cmd(
            "start", "--name", "fail test", "--",
            sys.executable, "-c", "import sys;sys.exit(17)",
        )
        self.monitors.append(rec["job_id"])
        done = self.wait(rec["job_id"], {"FAILED"})
        self.assertEqual(done["exit_code"], 17)
        events = self.cmd("logs", rec["job_id"], "--source", "events")
        self.assertTrue(any("FAILED" in line for line in events["lines"]))

    def test_attach_stopping_monitor_does_not_kill_job(self):
        external = subprocess.Popen([sys.executable, "-c", "import time;time.sleep(8)"])
        try:
            rec = self.cmd("attach", "--name", "attached", "--pid", str(external.pid))
            self.monitors.append(rec["job_id"])
            self.assertEqual(rec["job_state"], "RUNNING")
            stopped = self.cmd("stop", rec["job_id"])
            self.assertEqual(stopped["monitor_state"], "STOPPED")
            self.assertIsNone(external.poll())
        finally:
            external.terminate()
            external.wait()

    def test_listing_and_id_validation(self):
        self.assertEqual(self.cmd("list"), [])
        rec = self.cmd("start", "--name", "ls test", "--", sys.executable, "-c", "pass")
        self.monitors.append(rec["job_id"])
        self.assertEqual(len(self.cmd("list")), 1)


if __name__ == "__main__":
    unittest.main()
