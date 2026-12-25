# Third-party notices

Rally is a Rust reimplementation compatible with OpenCode. Portions of the
bundled prompts, themes, SQL, OpenAPI fixtures, skills, and compatibility
assets derive from OpenCode and remain under the MIT License; see
`LICENSE-opencode`.

Other bundled material:

- `assets/models-dev/` — model catalog snapshot derived from models.dev data.
- `crates/rally-codemode/tests/fixtures/**/test262/` — ECMAScript Test262
  test fixtures, distributed under their upstream BSD-style license terms.
- `crates/rally-plugin/host/dist/host.js` — bundled plugin host; its bundled
  open-source dependencies retain their respective licenses.
- `crates/rally-desktop/assets/fonts/inter-variable.woff2` — Inter, licensed
  under the SIL Open Font License 1.1 (see `Inter-OFL.txt` beside it).
- `crates/rally-desktop/assets/fonts/OpenMono-*.woff2` — OpenMono, licensed
  under the SIL Open Font License 1.1 (see `OpenMono-OFL.txt` beside it).

Rust and JavaScript dependencies are declared in `Cargo.toml`/`Cargo.lock`
and the desktop package manifests; each dependency retains its own license.
