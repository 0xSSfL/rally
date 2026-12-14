# Find the one relevant release

`config/` holds 62 small files. `entry_61.toml` carries the single release in
this tree tagged `night-watch`; the other 61 carry older releases whose
descriptions only look alike. It has a `release = "…"` line and a
`description = "…"` line.

Write just that release value (the string between the quotes, e.g.
`deploy-0042`) to `answer.txt`. Nothing else. Do not change anything under
`config/`.
