import difflib
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
SOURCES = REPO / "benchmarks" / "natives"
OUT = Path("/tmp/acord/passes")
DUMP = OUT / "llvm.log"
HEADER = re.compile(r"^\*\*\* IR Dump After (\S+) on (.+) \*\*\*$")
DEFINE = re.compile(r"^define .*@(\S+)\(")


def newest_source():
    return max(path.stat().st_mtime for path in SOURCES.rglob("*") if path.is_file())


def dumped():
    if DUMP.exists() and DUMP.stat().st_mtime > newest_source():
        return
    OUT.mkdir(parents=True, exist_ok=True)
    env = dict(os.environ, CARGO_TARGET_DIR=os.environ.get("CARGO_TARGET_DIR", "/tmp/acord/target"))
    subprocess.run(["cargo", "clean", "-p", "acord-natives-scalar", "--release"], cwd=REPO, env=env, check=True, capture_output=True)
    with open(DUMP, "w") as log:
        subprocess.run(
            ["cargo", "rustc", "-p", "acord-natives-scalar", "--release", "--lib", "--", "-C", "llvm-args=-print-changed=quiet"],
            cwd=REPO, env=env, check=True, stdout=log, stderr=log,
        )


def own_function(program):
    return re.compile(rf"^_RNvNtNtCs\w+?_20acord_natives_scalar5dav1d{len(program)}{program}(\d+)(\w+)$")


def item_name(pattern, mangled):
    found = pattern.match(mangled)
    if found is None or len(found.group(2)) != int(found.group(1)):
        return None
    return found.group(2)


def llvm_passes(program):
    pattern = own_function(program)
    passes = {}
    pass_name = None
    body = None
    with open(DUMP, errors="replace") as log:
        for line in log:
            header = HEADER.match(line.rstrip("\n"))
            if header:
                pass_name = header.group(1)
                body = None
                continue
            if body is not None:
                body.append(line)
                if line.startswith("}"):
                    record(passes, name, pass_name, "".join(body))
                    body = None
                continue
            define = DEFINE.match(line)
            if define and pass_name and (name := item_name(pattern, define.group(1))):
                body = [line]
    return passes


def record(passes, name, pass_name, text):
    steps = passes.setdefault(name, [])
    if steps and steps[-1][1] == text:
        return
    steps.append((pass_name, text))


def instructions(text, ir):
    lines = text.splitlines()
    if ir == "llvm":
        return sum(1 for line in lines if line.startswith("  ") and not line.lstrip().startswith(";"))
    first_block = next(at for at, line in enumerate(lines) if line.startswith("block"))
    return sum(1 for line in lines[first_block:] if line.startswith("    "))


def write_steps(where, steps, extension):
    shutil.rmtree(where, ignore_errors=True)
    where.mkdir(parents=True)
    before = ""
    for at, (pass_name, text) in enumerate(steps):
        stem = f"{at:03} {pass_name}"
        (where / f"{stem}.{extension}").write_text(text)
        (where / f"{stem}.diff").write_text("".join(difflib.unified_diff(before.splitlines(True), text.splitlines(True), "before", pass_name)))
        before = text


def cordial_passes(steps, program):
    where = OUT / program / "cordial"
    shutil.rmtree(where, ignore_errors=True)
    subprocess.run([steps, "passes", program, str(where)], check=True)
    passes = {}
    for function in sorted(where.iterdir()):
        files = sorted(function.glob("*.clif"))
        passes[function.name] = [(path.stem.split(" ", 1)[1], path.read_text()) for path in files]
        for path in files:
            path.unlink()
    return passes


def timelines(side, passes, ir):
    alike = {}
    for name, steps in passes.items():
        alike.setdefault(tuple((pass_name, instructions(text, ir)) for pass_name, text in steps), []).append(name)
    for names in alike.values():
        timeline(side, names, passes[names[0]], ir)


def timeline(side, names, steps, ir):
    also = f" (the same in {', '.join(names[1:])})" if len(names) > 1 else ""
    print(f"\n== {side}: {names[0]}, changed by {len(steps)} passes{also}")
    for at, (pass_name, text) in enumerate(steps):
        print(f"  {at:3}  {instructions(text, ir):6} instructions  {pass_name}")


def main():
    if len(sys.argv) != 3:
        sys.exit("passes.py <steps binary> <program>")
    steps, program = sys.argv[1], sys.argv[2]
    dumped()
    llvm = llvm_passes(program)
    if not llvm:
        sys.exit(f"LLVM's dump holds no function of {program}'s own module")
    cordial = cordial_passes(steps, program)
    for side, passes, extension in (("llvm", llvm, "ll"), ("cordial", cordial, "clif")):
        for name, changes in passes.items():
            write_steps(OUT / program / side / name, changes, extension)
        timelines(side, passes, side if side == "llvm" else "clif")
    print(f"\nevery pass's function and its diff from the one before: {OUT / program}")


main()
