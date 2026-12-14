---
# generated fixture: a note that breaks the schema on purpose (HO-41 validator test)
project: sample-series
type: blog-post
status: pending-review
source: session fixture-0002
created: 2026-04-31
tags: [Bad Tag, ok]
---

# A note the validator rejects

The scope is `alpha` but this note claims `sample-series`, its `status` is not a
known status and its `created` is not a real date. The title looks like an
ordinary note, which is the point: the schema has to say what is wrong, with a
line.
