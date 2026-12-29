"""Rassemble les licences des bibliothèques incluses dans les programmes Windows."""
import json, pathlib, subprocess, sys

target = "x86_64-pc-windows-msvc"
meta = json.loads(subprocess.check_output(["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target]))
nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
seen, stack = set(), list(meta["workspace_members"])
while stack:
    k = stack.pop()
    if k not in seen:
        seen.add(k)
        # Bibliothèques réellement liées, sans les outils de compilation ni de test.
        stack += [d["pkg"] for d in nodes[k]["deps"] if any(x["kind"] is None for x in d["dep_kinds"])]
PREFIXES = ("LICENSE", "LICENCE", "COPYING", "NOTICE", "OFL", "UFL")
out = ["DirScope includes the following third-party components.\n"]
packages = sorted((p for p in meta["packages"] if p["id"] in seen and p["source"]), key=lambda p: p["name"])
for p in packages:
    folder = pathlib.Path(p["manifest_path"]).parent
    out.append(f"{'=' * 80}\n{p['name']} {p['version']} - {p['license'] or p['license_file']}\n{p['repository'] or ''}\n")
    texts = [f for f in sorted(folder.rglob("*")) if f.is_file() and f.name.upper().startswith(PREFIXES)]
    out += [f"--- {f.relative_to(folder).as_posix()}\n{f.read_text('utf-8', 'replace')}" for f in texts]
pathlib.Path(sys.argv[1]).write_text("\n".join(out), "utf-8")
print(len(packages), "composants")
