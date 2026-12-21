"""Publish or restore gungraun's named baseline and the plugins' linear memory."""

import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

memory = Path("target/bench-memory/memory_chart.plugin_chart_100000.txt")


def output(*args):
    return subprocess.check_output(args, text=True).strip()


def setup(sha):
    cpu = {}
    for line in Path("/proc/cpuinfo").read_text().splitlines():
        key, _, value = line.partition(":")
        if key.strip() in ("model name", "flags"):
            cpu.setdefault(key.strip(), value.strip())
    if not cpu.get("model name") or not cpu.get("flags"):
        raise ValueError("missing CPU model or flags")

    return {
        "sha": sha,
        "cpu": cpu,
        "image": os.environ["ImageOS"],
        "glibc": output("getconf", "GNU_LIBC_VERSION"),
        "rustc": output("rustc", "-vV"),
        "cargo": output("cargo", "--version"),
        "rustflags": os.environ.get("RUSTFLAGS", ""),
        "valgrind": output("valgrind", "--version"),
        "gungraun": output("gungraun-runner", "--version"),
        "setup": output("git", "ls-tree", "HEAD", "bench", ".cargo/config.toml",
                        "Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "scripts/bench-compare.sh",
                        "scripts/bench-baseline.py"),
    }


def inventory(folder):
    # Check the whole file list. A missing profile would make an old benchmark look new.
    files = {}
    for path in folder.rglob("*"):
        if path.is_file():
            with path.open("rb") as profile:
                files[str(path.relative_to(folder))] = hashlib.file_digest(profile, "sha256").hexdigest()
    for tool, kind in (("callgrind", "out"), ("dhat", "log")):
        if not any(Path(name).match(f"{tool}.*.{kind}.base@base") for name in files):
            raise ValueError(f"missing {tool} baseline")
    return files


def record(folder, profiles, seconds):
    folder.mkdir()
    manifest = {
        "setup": setup(output("git", "rev-parse", "HEAD")),
        "memory": int(memory.read_text()),
        "seconds": seconds,
        "profiles": inventory(profiles),
    }
    shutil.move(profiles, folder / "profiles")
    (folder / "manifest.json").write_text(json.dumps(manifest))


def restore(folder, profiles):
    start = time.monotonic()
    sha = os.environ["BASE"]
    repo = os.environ["GITHUB_REPOSITORY"]
    # A PR can upload an artifact with the same name. Select the workflow run first.
    runs = output("gh", "api", f"repos/{repo}/actions/workflows/ci.yml/runs"
                  f"?event=push&branch=main&head_sha={sha}&status=success")
    run = next((r for r in json.loads(runs)["workflow_runs"]
                if r["event"] == "push" and r["head_branch"] == "main"
                and r["head_sha"] == sha and r["conclusion"] == "success"
                and r["head_repository"]["full_name"] == repo), None)
    if not run:
        raise ValueError("no successful main push for the base")
    output("gh", "run", "download", str(run["id"]), "--repo", repo,
           "--name", "bench-base", "--dir", folder)
    os.environ.pop("GH_TOKEN", None)
    manifest = json.loads((folder / "manifest.json").read_text())
    for key, value in setup(sha).items():
        if manifest["setup"][key] != value:
            raise ValueError(f"different {key}")
    size, seconds = manifest["memory"], manifest["seconds"]
    if type(size) is not int or size <= 0 or type(seconds) is not int or seconds < 0:
        raise ValueError("invalid memory or duration")
    if inventory(folder / "profiles") != manifest["profiles"]:
        raise ValueError("incomplete or damaged profiles")

    shutil.move(folder / "profiles", profiles)
    memory.parent.mkdir(parents=True, exist_ok=True)
    memory.write_text(str(size))
    print(f"Reused main counts for {sha} (run {run['id']}). "
          f"Skipped base run (after compilation on main): {seconds} s. "
          f"Lookup and restore: {time.monotonic() - start:.1f} s.")


if __name__ == "__main__":
    mode, directory, target, *args = sys.argv[1:]
    if mode == "record":
        record(Path(directory), Path(target), int(args[0]))
    else:
        try:
            restore(Path(directory), Path(target))
        except (OSError, ValueError, KeyError, TypeError, subprocess.CalledProcessError) as error:
            print(f"Cannot reuse main counts: {error}", file=sys.stderr)
            print("No compatible main artifact." if not isinstance(error, ValueError)
                  else f"Cannot reuse main counts: {error}.")
            sys.exit(1)
