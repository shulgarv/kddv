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
            stub.return_value = subprocess.CompletedProcess([], 0, stdout="")
            run(mode, Path(tmp))
            return stub.call_args_list

    def test_quick(self):
        calls = self.exercise("quick")
        self.assertEqual(len(calls), 2)
        self.assertEqual(calls[0].args[0], ("cargo", "fmt", "--check"))
        self.assertEqual(calls[-1].args[0], ("cargo", "test", "--quiet", "--locked"))

    def test_full(self):
        calls = self.exercise("full")
        self.assertEqual(len(calls), 6)
        self.assertNotIn("--manual-sync", calls[1].args[0])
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

    def test_manual(self):
        with patch("builtins.print"):
            calls = self.exercise("manual")
        self.assertEqual([Path(c.args[0][-1]).name for c in calls[-3:]],
                         ["mpr-inferior", "inferior.zip", "two-series"])
        self.assertTrue(all(c.args[0][0] == "nix" for c in calls[-3:]))

    def test_manual_sync(self):
        with patch("builtins.print"):
            fmt, generate, viewer = self.exercise("manual-sync")
        self.assertEqual(fmt.args[0][:2], ("cargo", "fmt"))
        self.assertEqual(generate.args[0][1], "verification/make-import-fixtures.py")
        self.assertEqual(generate.args[0][-1], "--manual-sync")
        root = Path(generate.args[0][2])
        self.assertEqual(viewer.args[0], ("nix", "run", ".", "--",
                                          str(root / "sync-two-dates")))
        self.assertEqual(Path(viewer.kwargs["env"]["XDG_CONFIG_HOME"]), root.parent / "config")
        self.assertFalse(root.exists())

    def workspace(self, relative):
        def simulate(args, *, check, env):
            if args[0] == "nix":
                config = Path(env["XDG_CONFIG_HOME"])
                target = config / relative
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(b"synthetic")

        with tempfile.TemporaryDirectory() as tmp, patch("subprocess.run", simulate), \
                patch("builtins.print") as output:
            run("manual-workspace", Path(tmp))
            return output.call_args.args[0]

    def test_workspace_shared_xdg(self):
        self.assertEqual(self.workspace("other/config"),
                         "N17l: profile=unchanged other_xdg_entries=1")

    def test_workspace_profile_change(self):
        for name in ("scroll.conf", "windows.conf", "nested/unexpected"):
            with self.subTest(name=name), self.assertRaisesRegex(SystemExit, "профиль KDDV"):
                self.workspace("kddv-native/" + name)
        with self.assertRaisesRegex(SystemExit, "рабочей папки"):
            self.workspace("kddv-native-workdir")

    def test_full_summary_and_failure(self):
        with tempfile.TemporaryDirectory() as tmp, patch("subprocess.run") as stub, \
                patch("builtins.print") as output:
            result = subprocess.CompletedProcess([], 0, stdout="noise\nN11A_LARGE ok\nN12A_LARGE ok\nN15G_BATCH ok\nN15G_STRESS ok\ntest result: ok")
            stub.return_value = result
            run("full", Path(tmp))
            self.assertEqual([c.args[0] for c in output.call_args_list],
                             ["test result: ok"])
            self.assertNotIn("--show-output", stub.call_args.args[0])
            output.reset_mock()
            detailed = Path(tmp) / "detailed"
            detailed.mkdir()
            run("full", detailed, details=True)
            self.assertIn("--show-output", stub.call_args.args[0])
            self.assertEqual([c.args[0] for c in output.call_args_list],
                             ["N11A_LARGE ok", "N12A_LARGE ok", "N15G_BATCH ok", "N15G_STRESS ok", "test result: ok"])
            result.returncode = 1
            result.stdout = "panic detail"
            (Path(tmp) / "retry").mkdir()
            with self.assertRaises(subprocess.CalledProcessError):
                run("full", Path(tmp) / "retry")
            self.assertNotIn("--show-output", stub.call_args.args[0])
            self.assertEqual(output.call_args.args[0], "panic detail")

    def test_failure_stops(self):
        with patch("subprocess.run", side_effect=subprocess.CalledProcessError(1, "stub")) as stub:
            with self.assertRaises(subprocess.CalledProcessError):
                run("full", Path("."))
            stub.assert_called_once()


if __name__ == "__main__":
    unittest.main()
