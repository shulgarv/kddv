"""Run from the repository root on the NixOS laptop, inside nix develop."""
import argparse
import os
import subprocess
import sys
import tempfile
from pathlib import Path

MANIFEST = ["--manifest-path", "native/Cargo.toml"]


def run(mode, root):
    env = dict(os.environ, XDG_CONFIG_HOME=str(root / "config"))
    for number in ("03", "04", "07"):
        env.pop(f"KDDV_N{number}_FIXTURES", None)

    def call(*args):
        subprocess.run(args, check=True, env=env)

    call("cargo", "fmt", *MANIFEST, "--check")
    test = ["cargo", "test", "--locked", *MANIFEST]
    if mode == "quick":
        call(*test)
        return
    if mode == "bench":
        call(*test, "--release", "large_", "--", "--ignored", "--nocapture",
             "--test-threads=1")
        return

    fixtures = root / "fixtures"
    fixtures.mkdir()
    for kind in ("import", "zip"):
        call(sys.executable, f"verification/make-{kind}-fixtures.py", str(fixtures))
    for direction in ("superior", "inferior"):
        call(sys.executable, "-m", "zipfile", "-c", str(fixtures / f"{direction}.zip"),
             str(fixtures / f"mpr-{direction}"))
    for number in ("03", "04", "07"):
        env[f"KDDV_N{number}_FIXTURES"] = str(fixtures)
    call(*test, "--release", "--", "--include-ignored", "--test-threads=1",
         "--show-output")


def revision():
    sha = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
    if subprocess.check_output(["git", "status", "--porcelain"]):
        raise SystemExit("Native check requires a clean working tree")
    return sha


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("quick", "full", "bench"))
    mode = parser.parse_args().mode
    if not any(line in ('ID=nixos', 'ID="nixos"')
               for line in Path('/etc/os-release').read_text().splitlines()):
        raise SystemExit("Run on the NixOS laptop only")
    sha = revision()
    print(f"Native {mode} {sha}", flush=True)
    try:
        with tempfile.TemporaryDirectory(prefix="kddv-check-") as tmp:
            run(mode, Path(tmp))
    except subprocess.CalledProcessError as error:
        print(f"Native {mode} FAILED {sha}", file=sys.stderr)
        return error.returncode
    if revision() != sha:
        raise SystemExit("Revision changed during verification")
    print(f"Native {mode} OK {sha}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
