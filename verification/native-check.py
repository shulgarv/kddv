"""Run from the repository root on the NixOS laptop, inside nix develop."""
import argparse
import os
import subprocess
import sys
import tempfile
from pathlib import Path

MANIFEST = ["--manifest-path", "native/Cargo.toml"]


def run(mode, root, *, details=False):
    env = dict(os.environ, XDG_CONFIG_HOME=str(root / "config"))
    for number in ("03", "04", "07"):
        env.pop(f"KDDV_N{number}_FIXTURES", None)

    def call(*args):
        subprocess.run(args, check=True, env=env)

    call("cargo", "fmt", *MANIFEST, "--check")
    test = ["cargo", "test", "--quiet", "--locked", *MANIFEST]
    if mode == "quick":
        call(*test)
        return
    if mode == "bench":
        call(*test, "--release", "large_", "--", "--ignored", "--nocapture",
             "--test-threads=1")
        return

    fixtures = root / "fixtures"
    fixtures.mkdir()
    if mode in ("manual-sync", "manual-workspace"):
        call(sys.executable, "verification/make-import-fixtures.py", str(fixtures), "--manual-sync")
        if mode == "manual-workspace":
            # Use only the temporary synthetic root for the two picker runs.
            folder = fixtures / "sync-two-dates"
            call(sys.executable, "-m", "zipfile", "-c", str(fixtures / "sync-two-dates.zip"),
                 folder)
            config = Path(env["XDG_CONFIG_HOME"])
            config.mkdir(exist_ok=True)
            workdir = config / "kddv-native-workdir"
            workdir.write_text(str(fixtures), encoding="utf-8")
            print("N17l: папка → F5 → ZIP | newer one 6/11 + older one 5/9", flush=True)
            call("nix", "run", ".#kddv-native")
            # XDG_CONFIG_HOME is shared with the launcher and desktop services.
            # Check both Native storage locations without logging paths or content.
            if (workdir.is_symlink() or not workdir.is_file()
                    or workdir.read_bytes() != str(fixtures).encode("utf-8")):
                raise SystemExit("N17l: изменён файл рабочей папки")
            profile = config / "kddv-native"
            if profile.is_symlink() or (profile.exists() and (
                not profile.is_dir() or any(profile.iterdir())
            )):
                raise SystemExit("N17l: временный профиль KDDV не пуст")
            outside = any(p not in (profile, workdir) for p in config.iterdir())
            print(f"N17l: profile=unchanged other_xdg_entries={int(outside)}")
            return
        print("V → 2 | S: newer one (6/11), newer two (2/3) | C → Enter", flush=True)
        call("nix", "run", ".#kddv-native", "--", str(fixtures / "sync-two-dates"))
        return
    for kind in ("import", "zip"):
        call(sys.executable, f"verification/make-{kind}-fixtures.py", str(fixtures))
    for direction in ("superior", "inferior"):
        call(sys.executable, "-m", "zipfile", "-c", str(fixtures / f"{direction}.zip"),
             str(fixtures / f"mpr-{direction}"))
    if mode == "manual":
        for case in ("mpr-inferior", "inferior.zip", "two-series"):
            print(f"Close the window to continue: {case}", flush=True)
            call("nix", "run", ".#kddv-native", "--", str(fixtures / case))
        return
    for number in ("03", "04", "07"):
        env[f"KDDV_N{number}_FIXTURES"] = str(fixtures)
    args = [*test, "--release", "--", "--include-ignored", "--test-threads=1"]
    # libtest already prints failing tests. Request successful output only for timings.
    if details:
        args.append("--show-output")
    # Leave compiler diagnostics on stderr. Never discard a failing test's output.
    result = subprocess.run(args, env=env, stdout=subprocess.PIPE, text=True)
    if result.returncode:
        print(result.stdout, file=sys.stderr)
        result.check_returncode()
    for line in result.stdout.splitlines():
        if line.startswith("test result:") or (
            details and line.startswith(("N11", "N12", "N14", "N15", "N16", "N17"))
        ):
            print(line)


def revision():
    sha = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
    if subprocess.check_output(["git", "status", "--porcelain"]):
        raise SystemExit("Native check requires a clean working tree")
    return sha


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("quick", "full", "bench", "manual", "manual-sync",
                                        "manual-workspace"))
    parser.add_argument("--details", action="store_true", help="include benchmark lines in full")
    args = parser.parse_args()
    mode = args.mode
    if args.details and mode != "full":
        parser.error("--details requires full")
    if not any(line in ('ID=nixos', 'ID="nixos"')
               for line in Path('/etc/os-release').read_text().splitlines()):
        raise SystemExit("Run on the NixOS laptop only")
    sha = revision()
    print(f"Native {mode} {sha}", flush=True)
    try:
        with tempfile.TemporaryDirectory(prefix="kddv-check-") as tmp:
            run(mode, Path(tmp), details=args.details)
    except subprocess.CalledProcessError as error:
        print(f"Native {mode} FAILED {sha}", file=sys.stderr)
        return error.returncode
    if revision() != sha:
        raise SystemExit("Revision changed during verification")
    status = "windows closed" if mode.startswith("manual") else "OK"
    print(f"Native {mode} {status} {sha}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
