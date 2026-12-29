# How DirScope works

## Overview

```
 drive or folder ──► engine ──► tree ──► views (tree, treemap, largest, unused, duplicates, search)
                    ntfs.rs    assemble.rs
                    walk.rs    tree.rs
```

| Path | Role |
|---|---|
| `crates/core/src/scan.rs` | Chooses the engine, runs several drives at once, reports progress |
| `crates/core/src/ntfs.rs` | Reads the NTFS Master File Table (MFT) |
| `crates/core/src/walk.rs` | Walks folders when the MFT is unavailable |
| `crates/core/src/assemble.rs`, `tree.rs` | Builds and stores the tree |
| `crates/core/src/advice.rs` | Unused items, protected places, sensitive names |
| `crates/core/src/dupes.rs` | Duplicates |
| `crates/core/src/treemap.rs` | Treemap layout and rendering |
| `crates/core/src/share.rs`, `crates/cli/src/mcp.rs` | Analysis shared with an AI, and its connector ([details](../SECURITY.md#ai-connection)) |
| `crates/core/src/lang.rs` | French and English texts, side by side in the code |
| `crates/core/src/sys.rs` | Windows and Linux services: volumes, Recycle Bin, deletion |
| `crates/gui`, `crates/cli` | Graphical interface (egui) and command line |

DirScope makes no network request and keeps no cache or log. It writes a small settings file (language, treemap shown
or not) in `%LOCALAPPDATA%\DirScope`, the CSV export, the analysis you choose to share with an AI, and the deletions you confirm. Searching for duplicates opens files, so on Windows it then
restores their last-access date.

## Scanning

**NTFS table.** On a whole NTFS drive, as administrator, DirScope opens the volume read-only and reads the MFT, which holds the
name, size and dates of every file. The table is cut into 4 MiB blocks shared between all CPU cores. On a mechanical disk,
reads happen one at a time while other cores decode.

**Folder walk.** Used for a single folder, other file systems, or without administrator rights. Each folder is a task shared
between threads. Links and junctions are never followed.

**Several drives.** Each drive has its own scan, and the results are merged under one root. Partitions of the same mechanical
disk are read one after the other. If one drive fails, the others still complete.

**Progress.** Exact with the MFT. For a folder walk of a whole drive it is estimated from the used space, and shown with `≈`.
Reading counts for 95 %; building the tree is the rest. The total weights each drive by its used space.

**Tree.** One 48-byte record per item in a single array, with names in a shared buffer. Siblings are contiguous and already
sorted by size, so opening a folder needs no computation.

## Unused items

The last sign of activity is the most recent of three dates: last access, modification, creation. A folder is as recent as its
most recent file. An unknown date counts as recent. Only items of at least 1 MiB are listed.

The index starts from age and is then corrected:

| Age | 3 months | 6 months | 1 year | 2 years | 3 years | 5 years |
|---|---|---|---|---|---|---|
| Base | 15 | 30 | 55 | 78 | 88 | 100 |

| Kind | Correction |
|---|---|
| Temporary file or cache | +20 |
| Installer or archive in Downloads | +10 |
| Software, application data, Git project | −10 |
| Personal or synchronised file | −15 |
| Looks sensitive, or contains system files | −25 more |

A folder made mostly of photos or documents is treated as personal, wherever it is stored.

A folder that contains software or a Git project is treated as one block: DirScope never suggests removing pieces of it.

The index is a sorting aid, **not** a statement that a file is useless.

## Protection

Protected items are never suggested and cannot be deleted from DirScope:

* Windows, Program Files, ProgramData, Recovery, Boot, the Recycle Bin, page and hibernation files;
* anything Windows marks as *system* (for a folder: system and hidden);
* user profile roots, `NTUSER` files, Microsoft and Store application data, the Windows template profile;
* organising folders themselves, such as Documents or Desktop. Their contents can be managed.

The check runs twice: when the item is displayed, then on the real path just before deletion, with links and short names
resolved. `SystemRoot`, `ProgramFiles` and `ProgramData` are honoured even when they were moved to another drive.

**Sensitive items** are recognised by extension (`.kdbx`, `.pem`, `.pfx`…) or by words in the name of a document (French and
English: *passport*, *facture*, *iban*, *password*…). Contents are never read for this.

## Deleting

| | Recycle Bin | Permanent |
|---|---|---|
| Confirmation | Always | Always |
| Extra checkbox | If sensitive | Always |
| Recoverable | Yes, until the bin is emptied | No |

A link or junction is removed without touching its target. Data is not overwritten.

## Duplicates

Files of at least 1 MiB are grouped by size, then by a hash of their first and last 16 KiB, then by a BLAKE3 hash of the full
content. Online-only files (OneDrive…) are skipped so that nothing is downloaded.

## Known limits

* A file with several names (hard link) counts once on disk. Removing only one name does not free the space.
* Files of a few hundred bytes live inside the MFT and count as 0 on disk in a direct read.
* A folder walk can overestimate compressed system files (about 8 % on `C:\Windows` in our test).
* No live monitoring: press `F5` after changes made elsewhere.
* The Windows Recycle Bin only accepts paths shorter than 260 characters.
* Not included: file recovery, cloud storage, WSL, permission analysis, reloading a saved scan. WinDirStat covers several of
  these.

## Tests

`cargo test` builds synthetic NTFS images, feeds random records to the parser, and checks sizes, links, protections and
deletion. On every change, continuous integration also compares both engines on a real Windows drive and verifies that nothing
is ever suggested inside Windows or Program Files.

The study of WinDirStat that guided the design is in [ANALYSE-WINDIRSTAT.md](ANALYSE-WINDIRSTAT.md) (in French).
