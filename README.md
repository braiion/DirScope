<img src="crates/gui/assets/icon.png" width="88" alt="">

# DirScope

**A fast disk space analyzer that also tells you what you can probably do without, and warns you before you delete anything.**

Free, open source, no installer, no account, no telemetry, no network access. Written in Rust for Windows; it also builds on Linux.

[Download](https://github.com/braiion/DirScope/releases) · [How it works](docs/ARCHITECTURE.md) · [Security](SECURITY.md) · [Version française](README.fr.md)

![Main window](docs/images/results.png)

## Features

| | |
|---|---|
| **Fast scan** | Reads the NTFS file table (MFT) directly, using every CPU core. Falls back to walking folders when that is not possible. |
| **Several drives at once** | Tick the drives you want: they are scanned in parallel and merged into a single view, with live progress. |
| **Unused items** | Finds what has not been touched for 6 months to 5 years and gives each item an index from 1 to 100. |
| **Safety first** | Windows, Program Files and system files are locked. Items that look sensitive (payslips, IDs, passwords, keys) are flagged. |
| **Treemap** | Zoomable cushion treemap, coloured by file type. |
| **Duplicates** | Compared by content (BLAKE3), without downloading online-only files. |
| **Recycle Bin or permanent delete** | Always confirmed. Permanent deletion needs an extra checkbox every time. |
| **Ask an AI** | Optional: let Claude or another MCP assistant read the analysis you share and advise you. Read-only. |
| **And also** | Name search, largest files, file types, CSV export, light and dark themes, command line, English and French. |

![Unused items](docs/images/unused.png)

## Getting started

1. Download `dirscope-windows-x64.zip` from the [Releases](https://github.com/braiion/DirScope/releases) page and extract it.
2. Run `dirscope.exe`. For the fast scan, right-click it and choose **Run as administrator**: Windows only allows
   administrators to read the file table.
3. Tick one or more drives, or pick a folder.

The program is not code-signed yet, so SmartScreen may show a warning. You can [check that your download is
genuine](SECURITY.md#checking-a-download), or build it yourself.

| Shortcut | Action |
|---|---|
| `Ctrl+F` | Search by name |
| `F5` | Scan again |
| `Ctrl+M` | Show or hide the treemap |
| `Del` / `Shift+Del` | Recycle Bin / permanent delete |
| `Backspace`, `Esc`, arrows | Zoom out, clear selection, navigate |

### Ask an AI

![Ask an AI](docs/images/ai.png)

Click **AI** after a scan, share the analysis, then connect your assistant once:

* **Claude desktop app**: double-click `dirscope-ai.mcpb`, supplied with DirScope.
* **Any other [MCP](https://modelcontextprotocol.io) assistant**: copy the configuration shown in the window.

Then ask, for example, *“Look at my disk with DirScope: what is taking up space for nothing?”*

The assistant sees names, sizes and dates, never file contents, and only while you share an analysis. It cannot delete
anything through DirScope. What it reads is sent to its provider: file names that look sensitive are hidden first, but this is
not perfect and folder names stay visible. [Details](SECURITY.md#ai-connection)

### Command line

```
dirscope-cli C:\ D:\ --types --files
dirscope-cli C:\ --unused 365
dirscope-cli D:\Photos --dupes --csv report.csv
```

`dirscope-cli --help` lists every option. The command line never deletes anything.

## Performance

Measured on a GitHub Actions Windows Server machine, as administrator, on a `C:` drive with 1.24 million files, warm cache.
Same task for both: scan, then write a full CSV. Nine alternating runs.

| | DirScope | WinDirStat 2.9.3 |
|---|---|---|
| Time | 4.7 – 5.7 s | 9.3 – 11.4 s |

This is one machine, not a universal claim. On a cold cache the drive itself is the limit: 9 to 13 s there.
Reproduce it with `tools/compare-windows.ps1 -Part windirstat` in an administrator console.
Other tools, such as WizTree, have not been measured.

## Limits worth knowing

* Windows does not always record when a file is *opened*. A file you only read may then look unused; DirScope tells you when
  this is the case on your PC.
* Sensitive files are recognised by name and format, never by reading them. A passport scan named `IMG_2041.jpg` is not flagged.
* Without administrator rights, or on non-NTFS drives, the scan is slower and its percentage is an estimate.
* Permanent deletion frees the space but does not overwrite the data. It is not a secure erase.

The complete list is in [How it works](docs/ARCHITECTURE.md#known-limits).

## Building

Requires a recent stable [Rust](https://rustup.rs).

```
cargo build --release      # target/release/dirscope and dirscope-cli
cargo test --release
```

## Contributing

Bug reports and ideas are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md). Please report security problems
[privately](SECURITY.md).

## Credits

Created by [braiion](https://github.com/braiion) with [Claude](https://claude.com/claude-code), Anthropic's AI assistant, which
wrote the code under braiion's direction. This project is not affiliated with or endorsed by Anthropic.

Inspired by [WinDirStat](https://github.com/windirstat/windirstat), whose source code was studied before this independent
rewrite. DirScope is not affiliated with the WinDirStat team.

## License

[GPL-3.0-or-later](LICENSE). You may use, study, share and modify DirScope; redistributed versions must stay under the same
license. It is provided without any warranty: keep backups of what matters.
