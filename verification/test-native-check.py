"""Exercise orchestration with stub commands only; never start Cargo or Nix."""
import runpy
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

run = runpy.run_path(str(Path(__file__).with_name("native-check.py")))["run"]


class Check(unittest.TestCase):
    def exercise(self, mode):
        with tempfile.TemporaryDirectory() as tmp, patch("subprocess.run") as stub:
            run(mode, Path(tmp))
            return stub.call_args_list

    def test_quick(self):
        calls = self.exercise("quick")
        self.assertEqual(len(calls), 2)
        self.assertNotIn("--release", calls[-1].args[0])

    def test_full(self):
        calls = self.exercise("full")
        self.assertEqual(len(calls), 6)
        self.assertIn("--include-ignored", calls[-1].args[0])
        env = calls[-1].kwargs["env"]
        roots = {env[f"KDDV_N{n}_FIXTURES"] for n in ("03", "04", "07")}
        self.assertEqual(len(roots), 1)
        self.assertFalse(Path(roots.pop()).exists())

    def test_bench(self):
        args = self.exercise("bench")[-1].args[0]
        self.assertIn("--ignored", args)
        self.assertIn("--release", args)
        self.assertIn("large_", args)

    def test_failure_stops(self):
        with patch("subprocess.run", side_effect=subprocess.CalledProcessError(1, "stub")) as stub:
            with self.assertRaises(subprocess.CalledProcessError):
                run("full", Path("."))
            stub.assert_called_once()


if __name__ == "__main__":
    unittest.main()
