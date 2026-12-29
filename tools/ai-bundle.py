"""Fabrique dirscope-ai.mcpb, le fichier d'installation du connecteur pour Claude : python ai-bundle.py <dirscope-cli.exe> <sortie>"""
import json, pathlib, re, sys, zipfile

root = pathlib.Path(__file__).resolve().parent.parent
version = re.search(r'^version = "(.+)"', (root / "Cargo.toml").read_text("utf-8"), re.M)[1]
rust = (root / "crates/cli/src/mcp.rs").read_text("utf-8")
rust = rust[rust.index("fn tools()"):]
tools = [{"name": n, "description": d} for n, _, d in re.findall(r'tool\(\s*"(\w+)",\s*"([^"]+)",\s*"([^"]+)"', rust)]
assert len(tools) == rust.count(" tool(\n") + rust.count(' tool("'), "outil oublié"
manifest = {
    "manifest_version": "0.3",
    "name": "dirscope",
    "display_name": "DirScope",
    "version": version,
    "description": "Ask what takes up space on your disks. Reads only the analysis you share from DirScope.",
    "long_description": "Read-only access to the analysis you share from the DirScope window: names, sizes and dates, never file contents. It cannot delete anything.",
    "author": {"name": "braiion", "url": "https://github.com/braiion"},
    "homepage": "https://github.com/braiion/DirScope",
    "license": "GPL-3.0-or-later",
    "server": {
        "type": "binary",
        "entry_point": "server/dirscope-cli.exe",
        "mcp_config": {"command": "${__dirname}/server/dirscope-cli.exe", "args": ["mcp"], "env": {}},
    },
    "tools": tools,
    "compatibility": {"platforms": ["win32"]},
}
with zipfile.ZipFile(sys.argv[2], "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
    z.writestr("manifest.json", json.dumps(manifest, indent=2, ensure_ascii=False))
    z.write(sys.argv[1], "server/dirscope-cli.exe")
    z.write(root / "LICENSE", "LICENSE")
print(len(tools), "outils,", version)
