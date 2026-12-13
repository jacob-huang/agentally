#!/usr/bin/env python3
"""Licences of the Rust crates compiled into the given workspace packages,
for binary packages (several licences ask for their notice to ship with the
binaries).

    packaging/rust-licenses.py OUT TARGET PACKAGE...

TARGET is a Rust target triple (dependencies differ per platform). Run
after `cargo build`, so every crate's source is in Cargo's registry. Each
distinct licence text is written once, with the crates that use it.
"""
import json
import os
import subprocess
import sys

out_path, target, *roots = sys.argv[1:]
meta = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target]))
packages = {p["id"]: p for p in meta["packages"]}
nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
by_name = {p["name"]: p["id"] for p in meta["packages"] if p["source"] is None}

# Normal (not dev) dependencies of the roots, transitively. Build scripts
# and proc macros do not end up in the binaries but are counted anyway:
# simpler, and it errs on the side of notice.
seen, stack = set(), [by_name[r] for r in roots]
while stack:
    pid = stack.pop()
    if pid in seen:
        continue
    seen.add(pid)
    for dep in nodes[pid]["deps"]:
        if any(k["kind"] != "dev" for k in dep["dep_kinds"]):
            stack.append(dep["pkg"])

NAMES = ("license", "licence", "copying", "notice", "copyright", "unlicense")
texts = {}  # text -> list of "name version (licence)"
missing = []
for pid in sorted(seen, key=lambda i: (packages[i]["name"], packages[i]["version"])):
    p = packages[pid]
    if p["source"] is None:
        continue  # ours: MIT, in the package's copyright file
    crate = f'{p["name"]} {p["version"]} ({p.get("license") or "see text"})'
    root = os.path.dirname(p["manifest_path"])
    files = sorted(f for f in os.listdir(root)
                   if f.lower().startswith(NAMES) and os.path.isfile(os.path.join(root, f)))
    if p.get("license_file"):
        files.append(os.path.relpath(os.path.join(root, p["license_file"]), root))
    found = False
    for f in dict.fromkeys(files):
        try:
            with open(os.path.join(root, f), encoding="utf-8", errors="replace") as fh:
                text = fh.read().strip()
        except OSError:
            continue
        if text:
            texts.setdefault(text, []).append(f"{crate}: {f}")
            found = True
    if not found:
        missing.append(crate)

with open(out_path, "w", encoding="utf-8") as out:
    out.write("Rust crates compiled into agentally's programs, and their licences.\n"
              f"Target {target}; programs: {', '.join(roots)}.\n\n")
    for text, crates in sorted(texts.items(), key=lambda kv: kv[1][0]):
        out.write("=" * 78 + "\n")
        out.write("".join(f"{c}\n" for c in crates))
        out.write("-" * 78 + "\n")
        out.write(text + "\n\n")
    if missing:
        out.write("=" * 78 + "\nNo licence file in the crate; see its licence above:\n")
        out.write("".join(f"{c}\n" for c in missing))
n = len([i for i in seen if packages[i]["source"] is not None])
print(f"{out_path}: {n} crates, {len(texts)} licence texts, {len(missing)} without a file",
      file=sys.stderr)
