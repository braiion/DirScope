# Contributing

Thank you for helping! French and English are both welcome.

## Reporting a bug or suggesting an idea

Open an issue with your Windows version, the DirScope version, and what you expected. **Hide personal file names** in
screenshots and CSV exports. Security problems go through [SECURITY.md](SECURITY.md).

## Proposing a change

1. For anything larger than a small fix, open an issue first.
2. Fork the repository, create a branch, and open a pull request.
3. Run `cargo test --release`, and add a test for the behaviour you change.

The maintainer reviews every pull request; nothing is merged automatically.

To keep the program safe, these need a clear justification:

* a new dependency, or any change to `Cargo.lock` that the pull request does not require;
* changes to `.github/`, to deletion (`sys.rs`) or to the protection rules (`advice.rs`);
* network access, telemetry, or binary files: these will be refused.

AI-assisted contributions are fine as long as you understand and have tested what you submit. Contributions are published under
GPL-3.0-or-later.
