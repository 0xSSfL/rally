# Contributing to Rally

Thanks for helping improve Rally. Issues, bug reports, documentation fixes,
and small focused pull requests are welcome.

## Before you start

- **Bug or small fix:** open an issue or send a pull request directly.
- **New feature or larger change:** open an issue first so the design can be
  agreed before code is written. This avoids duplicated or rejected work.
- **Security problem:** do not open a public issue. Follow
  [SECURITY.md](SECURITY.md) and report it privately.
- Read [AGENTS.md](AGENTS.md) for the repository workflow rules and
  [docs/BUILDING.md](docs/BUILDING.md) for build and test details.

## Development setup

Rally is developed and tested on Linux x86_64. You need Rust 1.88 or newer
(via [rustup](https://rustup.rs)), a C compiler (`gcc` or `clang`), and
CMake + libclang for the default build's native speech-to-text
(`cargo build -p rally --no-default-features` skips those two).

```sh
git clone https://github.com/0xSSfL/rally.git
cd rally
cargo build -p rally
./target/debug/rally --version
```

The desktop GUI and web UI have extra requirements; see
[docs/BUILDING.md](docs/BUILDING.md) and
[crates/rally-desktop/README.md](crates/rally-desktop/README.md).

## Making a change

1. Fork the repository and create a branch from `main`
   (for example `fix/transcript-order` or `feat/scheduler-export`).
2. Keep the change focused: one fix or feature per pull request.
3. Add or update tests for behaviour changes. A bug fix should include a
   test that fails without the fix where practical.
4. Run the relevant tests before pushing:

   ```sh
   cargo test --locked -p <crate-you-changed>
   cargo test --locked --workspace --no-fail-fast   # full suite, before a large PR
   ```

   Some tests are skipped unless optional upstream/Bun fixtures are present;
   see the Testing section of [docs/BUILDING.md](docs/BUILDING.md).
5. Update documentation when behaviour, commands, or configuration change.
6. Open a pull request against `main` describing what changed, why, and how
   you verified it (commands run and their results). Screenshots or a short
   recording help for GUI/TUI changes.

CI must pass before merge. `main` is protected: changes land through pull
requests, not direct pushes.

## Guidelines

- Match the style of the surrounding code. Format only the files you
  touched (`rustfmt <file>`); do not reformat the whole tree.
- Working features are on by default. Do not add experimental toggles or
  "coming soon" pages for unfinished work — ship it working or leave it out.
- Never commit secrets, credentials, personal data, private infrastructure
  details, or real user data in code, tests, issues, or pull requests.
  Use demo data in screenshots and fixtures.
- Do not weaken sandbox, permission, or credential-handling behaviour
  without discussing it in an issue first.
- Third-party code or assets must be licence-compatible and recorded in
  [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

## Reporting bugs

Use the bug report template and include: Rally version or commit, OS,
steps to reproduce, expected vs actual behaviour, and relevant logs with
secrets and personal paths removed.

By contributing, you agree that your contributions are licensed under the
[MIT License](LICENSE).
