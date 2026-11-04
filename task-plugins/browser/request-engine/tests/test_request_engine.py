"""Standard-library tests for the browser request engine's API path.

No Playwright, browser, GPU, model, external service or network required;
the test server binds a random local loopback port.
"""
import importlib.util
import json
from http.server import ThreadingHTTPServer
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import unittest


BASE = Path(__file__).resolve().parent.parent
SPEC = importlib.util.spec_from_file_location("velocity_request_engine", BASE / "request_engine.py")
engine = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(engine)
SERVER_SPEC = importlib.util.spec_from_file_location("velocity_fixture", BASE / "fixtures/mock_portal.py")
fixture = importlib.util.module_from_spec(SERVER_SPEC)
SERVER_SPEC.loader.exec_module(fixture)


class RequestEngineTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = ThreadingHTTPServer(("127.0.0.1", 0), fixture.Handler)
        cls.thread = threading.Thread(target=cls.server.serve_forever, daemon=True)
        cls.thread.start()
        cls.origin = f"http://127.0.0.1:{cls.server.server_port}"

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()
        cls.thread.join(timeout=3)

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.path = Path(self.tmp.name)
        self.recipe = json.loads((BASE / "fixtures/recipe.json").read_text())
        self.recipe["origin"] = self.origin
        self.input = self.path / "input.json"
        self.input.write_text(json.dumps({"month": "2026-10"}))
        self.recipe_file = self.path / "recipe.json"
        self.save_recipe()

    def tearDown(self):
        self.tmp.cleanup()

    def save_recipe(self):
        self.recipe_file.write_text(json.dumps(self.recipe))

    def test_two_step_api_workflow_is_verified(self):
        result = engine.run(self.recipe_file, {"month": "2026-10"}, self.origin, "api", False)
        self.assertEqual(result["status"], "VERIFIED")
        self.assertEqual(result["result"],
                         {"batch_id": "batch_oct2026", "orders": 17, "net_cents": 882000})
        self.assertEqual(len(result["step_events"]), 2)
        self.assertEqual(result["model_calls"], 0)

    def test_hybrid_prefers_api_without_launching_browser(self):
        result = engine.run(self.recipe_file, {"month": "2026-10"}, self.origin, "hybrid", False)
        self.assertEqual(result["mode_executed"], "api")
        self.assertEqual(result["status"], "VERIFIED")

    def test_wrong_origin_is_rejected(self):
        with self.assertRaisesRegex(engine.JobError, "authorized origin"):
            engine.run(self.recipe_file, {"month": "2026-10"},
                       "https://example.org", "api", False)

    def test_prohibits_writes_without_explicit_flag(self):
        self.recipe["steps"][0]["method"] = "POST"
        self.save_recipe()
        with self.assertRaisesRegex(engine.JobError, "allow-write"):
            engine.run(self.recipe_file, {"month": "2026-10"}, self.origin, "api", False)

    def test_unverified_results_fail(self):
        self.recipe["verify"]["orders"] = 999
        self.save_recipe()
        with self.assertRaisesRegex(engine.JobError, "verification failed"):
            engine.run(self.recipe_file, {"month": "2026-10"}, self.origin, "api", False)

    def test_redirect_and_origin_escape_rejected(self):
        for path in ("//example.org/v1", "/path#fragment", "anything", "/a\\b"):
            with self.subTest(path=path), self.assertRaises(engine.JobError):
                engine.allowed_url(self.origin, path)

    def test_mutating_hybrid_does_not_attempt_browser_fallback(self):
        self.recipe["steps"][0]["method"] = "POST"
        self.save_recipe()
        with self.assertRaisesRegex(engine.JobError, "possibly committed write"):
            engine.run(self.recipe_file, {"month": "2026-10"}, self.origin, "hybrid", True)

    def test_cli_creates_verified_output(self):
        out = self.path / "result.json"
        completed = subprocess.run([
            sys.executable, str(BASE / "request_engine.py"),
            "--recipe", str(self.recipe_file),
            "--input", str(self.input), "--allow-origin", self.origin,
            "--mode", "api", "--out", str(out)
        ], capture_output=True, text=True, timeout=20)
        self.assertEqual(completed.returncode, 0, completed.stderr)
        saved = json.loads(out.read_text())
        self.assertEqual(saved["status"], "VERIFIED")
        self.assertEqual(saved["result"]["net_cents"], 882000)


if __name__ == "__main__":
    unittest.main()
