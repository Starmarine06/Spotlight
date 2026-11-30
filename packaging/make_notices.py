"""Writes THIRD-PARTY-NOTICES.txt: the licence texts of the open-source code linked into blinkseek.exe."""
import json
import subprocess
from pathlib import Path

root = Path(__file__).resolve().parent.parent

def run(*args):
    return subprocess.run(args, cwd=root, capture_output=True, text=True, check=True).stdout

meta = json.loads(run("cargo", "metadata", "--format-version", "1", "--filter-platform", "x86_64-pc-windows-msvc"))
packages = {p["id"]: p for p in meta["packages"]}
nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}

def is_macro(pid):
    return any("proc-macro" in t["kind"] for t in packages[pid]["targets"])

# Only what ends up in the program: normal dependencies, not build tools or compile-time macros.
linked, todo = set(), [meta["resolve"]["root"]]
while todo:
    for dep in nodes[todo.pop()]["deps"]:
        pid = dep["pkg"]
        if pid not in linked and not is_macro(pid) and any(k["kind"] is None for k in dep["dep_kinds"]):
            linked.add(pid)
            todo.append(pid)

def mit_text(folder):
    for pattern in ("LICENSE-MIT*", "license-mit*", "LICENSE", "LICENSE.md", "LICENSE*"):
        for file in sorted(folder.glob(pattern)):
            text = file.read_text(encoding="utf-8", errors="replace").strip()
            if "Permission is hereby granted" in text:
                return text
    raise SystemExit(f"No MIT licence text found in {folder}")

entries = {}
for pid in sorted(linked, key=lambda i: packages[i]["name"]):
    p = packages[pid]
    text = mit_text(Path(p["manifest_path"]).parent)
    entries.setdefault(text, []).append(f'{p["name"]} {p["version"]}')

std = Path(run("rustc", "--print", "sysroot").strip()) / "share" / "doc" / "rust"
std_file = next((f for f in (std / "LICENSE-MIT", std / "licenses" / "MIT.txt") if f.is_file()), None)
if std_file is None:
    raise SystemExit(f"Rust standard library licence not found under {std}")
std_text = std_file.read_text(encoding="utf-8").strip()
if "<copyright holders>" in std_text or "<year>" in std_text:
    std_text = std_text.replace("<year> <copyright holders>", "The Rust Project Contributors")
entries.setdefault(std_text, []).append("Rust standard library")

out = [
    "Third-party notices",
    "",
    "Blinkseek includes the open-source components below, used under the MIT licence.",
    "These notices apply to those components only, not to Blinkseek itself.",
]
for text, names in entries.items():
    out += ["", "=" * 72, ", ".join(names), "=" * 72, "", text]
(root / "packaging" / "THIRD-PARTY-NOTICES.txt").write_text("\n".join(out) + "\n", encoding="utf-8", newline="\r\n")
print("covered:", ", ".join(n for names in entries.values() for n in names))
