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

- Provider logo marks in
  `crates/rally-desktop/src-react/lib/providerLogo.ts` — path data from
  Simple Icons 16.35.0 (CC0-1.0) and Lobe Icons
  (`@lobehub/icons-static-svg`) 1.94.0 (MIT, Copyright (c) LobeHub;
  permission is granted to use, copy, modify, merge, publish, distribute,
  sublicense, and/or sell copies, provided this notice is included; the
  software is provided "as is", without warranty of any kind). See
  `docs/PROVIDER-LOGOS.md` for the per-mark provenance table. Brand marks
  remain trademarks of their owners.

Rust and JavaScript dependencies are declared in `Cargo.toml`/`Cargo.lock`
and the desktop package manifests; each dependency retains its own license.
