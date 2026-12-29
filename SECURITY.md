# Security

## Reporting a vulnerability

Please do **not** open a public issue. Use **Security → Report a vulnerability** on this repository; the report stays private
until a fix is available. Anything that could delete the wrong file, bypass a protection or run unexpected code is in scope.

Only the latest release receives fixes.

## Checking a download

Only download DirScope from this repository's [Releases](https://github.com/braiion/DirScope/releases) page. Copies found
elsewhere are not ours.

Every release is built by GitHub from the public source, never on a personal computer. To check a file:

```powershell
# Must match the line in SHA256SUMS.txt
Get-FileHash dirscope-windows-x64.zip -Algorithm SHA256

# Proves that GitHub built this exact file from this repository
gh attestation verify dirscope-windows-x64.zip --repo braiion/DirScope
```

## How the project is protected

* Only the maintainer can write to this repository. Everyone else proposes changes, which the maintainer accepts or refuses.
* Releases are created as drafts: nothing is offered for download until the maintainer publishes it.
* Dependency versions are locked, and automated workflows run with the least rights they need.

## What the program does

DirScope makes no network request, collects nothing and installs nothing. Administrator rights are optional and only used to
read the NTFS file table; deletions made in that mode also run with those rights.

## AI connection

Nothing is shared unless you click **Share this analysis**. That writes one file on your PC,
`%LOCALAPPDATA%\DirScope\shared-analysis.bin`, which **Stop sharing** deletes. It stays there when DirScope is closed.

* The connector (`dirscope-cli mcp`) is started by your assistant, talks to it locally and opens no network connection. It only
  reads that file: it has no tool to scan, open, change or delete anything.
* The file holds names, sizes and dates, never contents. File names that look sensitive, and everything in folders such as
  `.ssh`, are replaced before the file is written. Recognition is imperfect, and folder names are not hidden.
* Your assistant sends what it reads to its provider, under that provider's terms.
* An assistant may have other tools of its own that can delete files. DirScope tells it not to, but cannot prevent it: check
  what you allow.
