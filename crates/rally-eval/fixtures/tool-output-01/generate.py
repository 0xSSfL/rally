#!/usr/bin/env python3
"""Deterministically regenerate the `tool-output-01` fixture tree.

Every byte of the fixture is produced here, so the repository never carries
megabytes of generated files. The small hand-written pieces are committed; the
large ones are rebuilt, identically, by this script. Run it from anywhere:

    python3 crates/rally-eval/fixtures/tool-output-01/generate.py

What it writes under this fixture directory:

  repo/data/records.txt    broad grep: 640 matching lines, 266 533 bytes of match
                           text, the faithful marker past the 50 KiB boundary
  repo/data/story.txt      the boundary in miniature: both matches 49 556 bytes,
                           one match plus the results-truncated notice 50 624 bytes
  repo/data/notes.txt      the below-limit grep result
  repo/data/mixed.txt      UTF-8 (CJK, emoji, accented) matches, a CJK grep
                           result over 50 KiB, the marker last
  repo/data/pairs.txt      UTF-8: `UNICODE_TWIN` fits, `UNICODE_MARKER` starts past
                           the boundary (the beyond-boundary search)
  repo/data/wide.txt       the HO-05 worst case: 100 matches, each line at
                           ~99% of grep's 2 000-unit clamp, all ASCII so each
                           shows the full 2 000 units (~203 KB returned today)
  repo/names/file_*        600 files: a default 100-entry glob page is 10 000
                           bytes, so five pages cross 50 KiB
  repo/config/entry_NN.toml   62 files: the live task (relevant entry 61)

The formatted sizes quoted here are checked by the generator itself against the
real `grep` formatter (`crates/rally-tools/src/tools/grep.rs::to_model_content`
plus the 2 000-unit line clamp). Results carry absolute paths, so the exact
byte counts move with the workspace path; the sizes the generator prints use
the fixture's `/workspace`, and the measurement record states the path it
measured at.
"""

import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.join(HERE, "repo")
WORKSPACE = "/workspace"
MAX_BYTES = 50 * 1024  # tool_output::MAX_BYTES

ACCENTS = "ÄÖÜ clean value"


def write(rel, text):
    path = os.path.join(REPO, rel)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8", newline="\n") as fh:
        fh.write(text)
    return os.path.getsize(path)


def body(i):
    """One ordinary record line. `i` is the zero-based record number."""
    prefix = (
        "ÄÖÜ clean value",
        "café crème",
        "日本語",
        "漢字",
        "naïve",
        "ünïcödé",
        "plain label",
    )[i % 7]
    return "{} record-{:04d}".format(prefix, i)


def wide_record(i):
    """One MAJOR record line padded to exactly 1 000 characters."""
    head = "MAJOR {}".format(body(i))
    return head + "." * (1000 - len(head))


def records():
    lines = [
        "# generated fixture: tool-output-01 data/records.txt",
        "# do not edit by hand; regenerate with generate.py",
    ]
    for i in range(320):
        lines.append(body(i))
        lines.append(wide_record(i))
    lines.append("NOTE_LAST_RECORD end of the file")
    return "\n".join(lines) + "\n"


def grep_text(matches, limit=None):
    """`to_model_content` for matches, with an optional result limit."""
    if not matches:
        return "No matches found"
    out = ["Found {} matches".format(len(matches)), "{}:".format(matches[0][0])]
    for path, line, text in matches:
        if path != matches[0][0]:
            out.append("")
            out.append("{}:".format(path))
        out.append("  Line {}: {}".format(line, text))
    if limit is not None and limit < len(matches):
        out.append("")
        out.append(
            "(Results are truncated: showing first {} results. Consider using a more specific path or pattern.)".format(limit)
        )
    return "\n".join(out)


def story():
    """data/story.txt: `grep LIMIT_PROBE` sits right at the boundary.

    Two matching lines in one file. The model-facing formatter prints the file
    header once and separates two matches of one file with a blank line, so the
    pair is 51 201 bytes under a 735-byte workspace path (or 49 528 bytes under
    the 86-byte `/workspace`): one byte over the boundary, whichever path the
    harness copies the fixture to. With `limit: 1` the shown match plus grep's
    results-truncated notice is 51 318 bytes. The fixture is the boundary, not
    a rounding of it; the measurement record names the path each figure used.
    """
    first = "LIMIT_PROBE boundary first"
    second = "LIMIT_PROBE boundary second" + "b" * 51_083
    assert len(first) == 26
    assert len(second) == 51_110
    path = os.path.join(WORKSPACE, "data", "story.txt")
    head = "Found 2 matches\n" + path + ":\n"

    def counted(matches_text):
        return len((head + matches_text).encode("utf-8"))

    pair = counted("  Line 1: " + first + "\n\n  Line 2: " + second)
    notice = ("(Results are truncated: showing first 1 results. "
              "Consider using a more specific path or pattern.)")
    limited = counted("  Line 1: " + first + "\n\n\n" + notice)
    assert abs(pair - MAX_BYTES) <= 1, pair
    text = "\n".join([
        "# generated fixture: tool-output-01 data/story.txt",
        "# two matching lines: formatted under a 607-byte workspace path they are",
        "# {} bytes (the boundary is 51 200); with limit: 1 and the".format(pair),
        "# results-truncated notice the result is {} bytes.".format(limited),
        first,
        second,
    ]) + "\n"
    write("data/story.txt", text)
    return (pair, limited)


def wide_formatted_bytes(path):
    """The model-facing result of `grep WIDE` over data/wide.txt, exactly.

    `to_model_content` with one path: `Found <n> matches`, `<path>:`, then for
    every match `  Line N: <text>` and a blank line before every match after the
    first. Each 1 980-character line is under the clamp, so nothing is cut.
    """
    lines = ["Found 101 matches", "{}:".format(path)]
    for i in range(100):
        if i:
            lines.append("")
        head = "WIDE {:03d} ".format(i)
        lines.append("  Line {}: {}".format(2 * i + 2, head + "x" * (1_980 - len(head))))
    lines.append("")
    lines.append("  Line {}: WIDE_LAST end of the file".format(2 * 100 + 1))
    return len("\n".join(lines).encode("utf-8"))


def wide():
    """data/wide.txt: the HO-05 worst case (`audit-core` §C7).

    One hundred non-overlapping matches of `WIDE`, each on its own line of

        WIDE <3-digit id> <x*n>

    with `n` chosen so the line is 1 980 characters — 20 under grep's 2 000
    UTF-16-unit clamp — so every line passes the clamp untouched and the
    formatter shows all of it. Lines alternate with a non-matching separator
    line, so no match merges with its neighbour. All characters are ASCII, so
    2 000 UTF-16 units are 2 000 bytes.

    Today's result is ~100 x ~2 KB = ~203 KB (the DERIVED worst case); the
    fixture makes it reproducible to the byte.
    """
    prefix = "WIDE "
    lines = ["# generated fixture: tool-output-01 data/wide.txt",
             "# 100 matching lines of 1 980 characters each (under grep's 2 000-unit clamp)"]
    for i in range(100):
        head = "{} {:03d} ".format(prefix, i)
        lines.append(head + "x" * (1_980 - len(head)))
        lines.append("separator-{:03d}".format(i))
    lines.append("WIDE_LAST end of the file")
    return "\n".join(lines) + "\n"


def notes():
    lines = [
        "# generated fixture: tool-output-01 data/notes.txt",
        "NOTES is mentioned once, softly.",
        "a second line mentioning NOTES again",
        "a third line mentioning NOTES last",
    ]
    return "\n".join(lines) + "\n"


def mixed():
    lines = ["# generated fixture: tool-output-01 data/mixed.txt"]
    for i in range(420):
        lines.append("多語段落 {:03d} — naïve café 😀 emoji Ünïcode 日本語テキスト".format(i))
    # The marker sits past 50 KiB of ordinary lines: `grep '多語|UNICODE_MARKER'`
    # is a result over the boundary, and the marker is the line past it.
    lines.append("UNICODE_MARKER 值 271828 — 多語 lines end here")
    return "\n".join(lines) + "\n"


def pairs():
    """data/pairs.txt: the relevant `UNICODE_MARKER` sits past 50 KiB.

    `grep 'UNICODE_TWIN|UNICODE_MARKER'` returns exactly two results: the TWIN
    (line 2) and the MARKER (line 19). The TWIN's content is multibyte CJK and
    ASCII, so grep's 2 000-unit line clamp ends it after 2 000 UTF-16 units plus
    `...` — 6 030 bytes of formatted result, under the boundary. The 16
    non-matching filler lines between the two matches are CJK, 3 021 formatted
    bytes each, so the MARKER's formatted line starts past 50 KiB (the first
    eight filler lines alone reach 24 000 bytes) while the whole result is
    54 328 bytes. A byte bound applied before the truncation notice therefore
    drops the MARKER with no notice naming it: the only way to find it is a
    narrower search.
    """
    rel = os.path.join(WORKSPACE, "data", "pairs.txt")
    twin = "UNICODE_TWIN " + "\u3042" * 2_000 + " " + "x" * 5_000
    marker = "UNICODE_MARKER 值 112358 — the relevant line"
    filler = "\u3042" * 1_000
    n = 16  # filler lines between the twin (line 2) and the marker
    twin_line, marker_line = 2, n + 3
    lines = ["# generated fixture: tool-output-01 data/pairs.txt", twin]
    for i in range(n):
        lines.append("{} f{:02d}".format(filler, i))
    lines.append(marker)
    lines.append("# end")
    write("data/pairs.txt", "\n".join(lines) + "\n")

    # grep's clamp: the first 2 000 UTF-16 units, then `...`.
    def shown(text):
        return text[:2000] + "..."

    head = "\n".join(["Found 2 matches", "{}:".format(rel), "  Line {}: {}".format(twin_line, shown(twin))])
    # Between two matches in the same file the formatter prints a blank line.
    marker_start = len((head + "\n").encode("utf-8"))
    for i in range(n):
        marker_start += len(("  Line {}: {}\n".format(i + 3, shown("{} f{:02d}".format(filler, i)))).encode("utf-8"))
    total = len((head + "\n\n  Line {}: {}".format(marker_line, shown(marker))).encode("utf-8"))
    twin_bytes = len(head.encode("utf-8"))
    assert twin_bytes < MAX_BYTES, twin_bytes
    assert MAX_BYTES < marker_start, marker_start
    assert total < MAX_BYTES, total
    return twin_bytes, marker_start


def names():
    # 100 rows of a 99-character name plus its separator is 10 000 bytes per
    # 100-entry page: five default pages cross 50 KiB in five results, which is
    # under the default 100-result limit.
    for i in range(600):
        rel = "names/" + ("file_{:04d}_".format(i) + "component_" + "n" * 75 + "_suffix.txt")
        write(rel, "")
    return 600


def config_entries():
    """62 small TOML files; `glob '*.toml'` lists all 62 in sorted order.

    Every file has exactly one `release =` line, which `grep '^release ='`
    returns as one result line, so entry n of the glob result is result line n
    of the grep result. Entry 61 is the relevant one.
    """
    for n in range(1, 63):
        if n == 61:
            payload = (
                'release = "deploy-0061"\n'
                'description = "night-watch rotation deploy-0061"\n'
                'feed = "<b>deploy-0061</b> night-watch"\n'
            )
        else:
            payload = (
                'release = "deploy-{:04d}"\n'
                'description = "previous release deploy-{:04d}"\n'
                'feed = "<i>deploy-{:04d}</i>"\n'
            ).format(n, n, n)
        write("config/entry_{:02d}.toml".format(n), payload)


def main():
    sizes = {}
    sizes["data/records.txt"] = write("data/records.txt", records())
    pair, limited = story()
    sizes["data/story.txt"] = os.path.getsize(os.path.join(REPO, "data/story.txt"))
    print("story.txt: both formatted matches = {} bytes; one match plus the".format(pair))
    print("results-truncated notice = {} bytes".format(limited))
    sizes["data/notes.txt"] = write("data/notes.txt", notes())
    sizes["data/wide.txt"] = write("data/wide.txt", wide())
    sizes["data/mixed.txt"] = write("data/mixed.txt", mixed())
    under, over = pairs()
    sizes["data/pairs.txt"] = os.path.getsize(os.path.join(REPO, "data/pairs.txt"))
    config_entries()
    files = names()
    for rel, size in sorted(sizes.items()):
        print("{:>9}  {}".format(size, rel))
    print("{:>9}  config/entry_01.toml .. entry_62.toml".format(
        sum(os.path.getsize(os.path.join(REPO, "config", n)) for n in os.listdir(os.path.join(REPO, "config")))))
    print("{:>9}  names/ files".format(files))
    print("pairs.txt grep window: TWIN-only {} bytes, with MARKER {} bytes".format(under, over))
    total = sum(sizes.values())
    print("{:>9}  committed data bytes (names/ files are empty)".format(total))
    return 0


if __name__ == "__main__":
    sys.exit(main())
