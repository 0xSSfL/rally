# rally-repomap

A token-budgeted repository map: a compact, ranked listing of a checkout's
definitions and signatures, cut to a budget. It is a library only; nothing in
the rally runtime is wired to it yet.

This is its own crate because parser grammars (`syn`, and tree-sitter grammars
if they are ever added) must not enter `rally-core` or `rally-git`, which every
other crate links against. The map is a pure function of a checkout, so it is
independently testable and reusable by the eval harness.

## API

```rust
use rally_repomap::{BuildOptions, build};

let options = BuildOptions {
    token_budget: 512,                    // default 1_024
    max_file_bytes: 1024 * 1024,           // default 1 MiB
    max_files: 10_000,                    // default
    cache_dir: Some(cache.into()),         // None disables the cache
};
let map = build(checkout, &options)?;

println!("{}", map.text);   // the rendered map
map.tokens;                // estimated tokens of `text` (<= budget)
map.entries;               // what made the cut, in rank order
map.files;                 // per-file status: parsed / unsupported / too large / parse error
map.languages;             // per-language totals
map.cache;                 // hits, misses, entries loaded/written
map.skipped_by_file_cap;    // files left out by max_files
```

Every public type is re-exported from the crate root: `BuildOptions`,
`RepoMap`, `MapEntry`, `FileStatus`, `LanguageReport`, `Language`, `Symbol`,
`SymbolKind`, `Extracted`, `ExtractError`, `CacheStats`, and `estimate_tokens`.

## What the map does

1. **Walk** the checkout with the `ignore` crate: hidden paths skipped,
   `.gitignore`/`.git/info/exclude` respected, symlinks not followed. Only files
   with a known source extension are considered; paths are sorted for
   determinism; `max_files` caps the set (the remainder is counted in
   `skipped_by_file_cap`).
2. **Extract** per file, after the `max_file_bytes` check:
   - Rust, with `syn`: module items and `impl` headers become displayed
     symbols; every named item (methods included) is indexed as a definition;
     every path segment used in the file (signatures, bodies, `use` trees) is a
     reference.
   - Any other language: an explicit `Unsupported` status. No tree-sitter
     grammar is a dependency of this workspace, so nothing else is parsed, and
     an unsupported file never fails the map.
   - A Rust file that does not parse is a `ParseError` status; the rest of the
     tree continues.
3. **Cache** each file's extraction by its SHA-256 content hash (see below).
4. **Rank**: build a file reference graph (an edge from a file to every file
   defining a name it references, weighted `1 / number of files defining that
   name`), then a 20-iteration PageRank pass with damping 0.85. Files that many
   files depend on rank higher; an empty graph ranks everyone equally.
5. **Render and cut**: files in rank order (score descending, path ascending),
   symbols in source order, each line `  <signature>` under a `<path>:` header.
   Symbols are appended while `estimate_tokens(text) <= token_budget`; the first
   symbol that does not fit ends the map. A budget of 0 gives an empty map.

`estimate_tokens` is `ceil(chars / 4)`: there is no tokenizer dependency, so it
is an estimate, not a provider count.

## Incremental cache

`cache_dir` holds one `repomap-cache.json`, keyed by relative path, storing the
file's SHA-256 and its extraction. A file is reused only when its hash matches,
so an edit re-parses exactly that file; vanished files are dropped on save. The
file records a schema and an extractor version, so a format change invalidates
all entries instead of mixing shapes. A missing, corrupt or foreign cache is an
empty cache, and a failed write is ignored: the cache may only save work, never
fail a map. Because the key is the content hash, a new git HEAD with unchanged
files costs no re-parse; there is no separate HEAD key.

## Supported languages (measured by the tests)

| Language | Status |
|---|---|
| Rust (`.rs`) | parsed (`syn`) |
| Python, TypeScript/JavaScript, Go, C/C++, Java, Ruby, Shell | walked and reported `Unsupported` |
| anything else | not walked (not source code) |

## Limitations

- Reference resolution is by short name, not module path: `use crate::a::Foo`
  and a local `Foo` both resolve to every file defining `Foo`, weighted down
  when there are many. Correct for typical layouts, noisy for very common names.
- No file-in-context boost (Aider's multiplicative boost for chat files): the
  component has no notion of a conversation yet.
- The cut is strict rank order: one long signature that does not fit ends the
  map rather than being skipped for a smaller lower-ranked one.
- Token counts are character-based estimates.
- Only Rust extraction is implemented; adding a language means adding an
  extractor and its grammar dependency to this crate, not to the runtime.

## Development

```sh
TMPDIR=/var/tmp/rally-tmp cargo test -p rally-repomap
```
