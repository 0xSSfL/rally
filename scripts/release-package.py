#!/usr/bin/env python3
"""Package rally release archives in the layout the updater expects.

This is the single place that knows the archive layout, so the workflows and a local
run cannot disagree with `crates/rally/src/release.rs`:

    archive_name()  rally-<tag>-<platform>.tar.gz   (.zip when the platform starts with "windows")
    binary_entry()  rally-<tag>-<platform>/rally    (rally.exe on Windows)

`release.rs::extract` looks the archive up by that exact name and the entry up by that
exact path, `rally-persistent-pty/src/binary.rs::tar_entries` strips one leading "./"
from tar member names (so they must not have one), and `rally-plugin/src/zip.rs` reads
the Windows zip with compression methods 0 (store) and 8 (deflate) only, taking the
sizes from the central directory.

Usage:
    scripts/release-package.py pack --platform <platform> --binary <path> --tag <tag> --out <dir>
    scripts/release-package.py sums --out <dir> [--merge]
    scripts/release-package.py verify --archive <path> --tag <tag> --platform <platform>

`sums` writes SHA256SUMS in `sha256sum` output format (`<64 hex><two spaces><name>`);
`--merge` keeps the entries already in the file that are not being written again, which
is how `release-glibc2.17.yml` adds its two archives to a release's existing four.

Python 3.8+, standard library only. Anything unexpected exits 1 with a message on stderr.
"""

import argparse
import hashlib
import io
import sys
import tarfile
import zipfile
from pathlib import Path

# The binary's mode inside the archive: it is installed and executed as-is.
EXEC_MODE = 0o755
# The inner directory and executable names are built from these; keep them identical to release.rs.
PREFIX = "rally-"
SUM_FILE = "SHA256SUMS"


def die(message):
    print("release-package: error: " + message, file=sys.stderr)
    sys.exit(1)


def archive_name(tag, platform):
    """`rally-<tag>-<platform>.tar.gz` (`.zip` on Windows) — release.rs::archive_name."""
    ext = "zip" if platform.startswith("windows") else "tar.gz"
    return "{}{}-{}.{}".format(PREFIX, tag, platform, ext)


def binary_entry(tag, platform):
    """`rally-<tag>-<platform>/rally` (`rally.exe` on Windows) — release.rs::binary_entry."""
    exe = "rally.exe" if platform.startswith("windows") else "rally"
    return "{}{}-{}/{}".format(PREFIX, tag, platform, exe)


def check_name(kind, value):
    """Reject a tag or platform that could escape the output directory or rename the entry."""
    if not value:
        die("--{} must not be empty".format(kind))
    if "/" in value or "\\" in value or value in (".", "..") or value.startswith("."):
        die("--{} {!r} is not a plain name".format(kind, value))
    if any(c.isspace() for c in value):
        die("--{} {!r} contains whitespace".format(kind, value))


def sha256_file(path):
    digest = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def write_tar_gz(path, entry, data):
    """A ustar archive with exactly one regular file, named `<dir>/<exe>` (no leading `./`)."""
    # USTAR_FORMAT keeps the header plain ustar, which is what binary.rs::tar_entries reads:
    # name at 0..100, kind byte 156 == b'0', optional ustar prefix at 345..500.
    info = tarfile.TarInfo(name=entry)
    info.size = len(data)
    info.mode = EXEC_MODE
    info.type = tarfile.REGTYPE
    # Fixed metadata: not required for correctness, but it keeps a rebuild comparable.
    info.mtime = 0
    info.uid = info.gid = 0
    info.uname = info.gname = ""
    with open(path, "wb") as raw, tarfile.open(
        fileobj=raw, mode="w:gz", format=tarfile.USTAR_FORMAT
    ) as tar:
        tar.addfile(info, io.BytesIO(data))


def write_zip(path, entry, data):
    """A zip with exactly one deflated entry, named `<dir>/<exe>` with forward slashes.

    `rally-plugin/src/zip.rs` is the reason for the constraints here: it accepts only
    compression methods 0 (store) and 8 (deflate), matches the entry name byte for byte,
    and reads the compressed/uncompressed sizes from the central directory. ZIP64 is
    refused (`allowZip64=False`) because that reader has no ZIP64 support.
    """
    info = zipfile.ZipInfo(filename=entry, date_time=(1980, 1, 1, 0, 0, 0))
    info.compress_type = zipfile.ZIP_DEFLATED
    info.create_system = 3  # Unix, so the mode below means something
    info.external_attr = EXEC_MODE << 16
    with zipfile.ZipFile(path, mode="w", compression=zipfile.ZIP_DEFLATED, allowZip64=False) as zf:
        zf.writestr(info, data)


def cmd_pack(args):
    check_name("tag", args.tag)
    check_name("platform", args.platform)
    binary = Path(args.binary)
    if not binary.is_file():
        die("--binary {} is not a file".format(binary))
    data = binary.read_bytes()
    if not data:
        die("--binary {} is empty".format(binary))

    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    entry = binary_entry(args.tag, args.platform)
    archive = out / archive_name(args.tag, args.platform)
    if archive.exists():
        archive.unlink()

    if args.platform.startswith("windows"):
        write_zip(archive, entry, data)
    else:
        write_tar_gz(archive, entry, data)

    print("packed {} ({} bytes, entry {})".format(archive, archive.stat().st_size, entry))
    return 0


def cmd_verify(args):
    check_name("tag", args.tag)
    check_name("platform", args.platform)
    archive = Path(args.archive)
    if not archive.is_file():
        die("--archive {} is not a file".format(archive))
    expected_name = archive_name(args.tag, args.platform)
    if archive.name != expected_name:
        die("{} is named {!r}, expected {!r}".format(archive, archive.name, expected_name))
    entry = binary_entry(args.tag, args.platform)

    if args.platform.startswith("windows"):
        try:
            with zipfile.ZipFile(archive) as zf:
                names = zf.namelist()
                if entry not in names:
                    die("{} has no {!r} entry (entries: {})".format(archive, entry, names))
                if names != [entry]:
                    die("{} must hold exactly one entry, {!r}; it holds {}".format(archive, entry, names))
                info = zf.getinfo(entry)
                if info.compress_type not in (0, 8):
                    die("{} entry {!r} uses compression method {}; zip.rs reads 0 and 8 only".format(
                        archive, entry, info.compress_type))
                if info.file_size <= 0:
                    die("{} entry {!r} is empty".format(archive, entry))
                if not (info.external_attr >> 16) & 0o111:
                    die("{} entry {!r} is not marked executable (external_attr {:#o})".format(
                        archive, entry, info.external_attr))
                payload = zf.read(entry)
        except zipfile.BadZipFile as e:
            die("{} is not a valid zip archive: {}".format(archive, e))
        method = info.compress_type
        size = len(payload)
    else:
        try:
            with tarfile.open(archive, mode="r:gz") as tar:
                members = tar.getmembers()
                found = [m for m in members if m.name == entry]
                if not found:
                    die("{} has no {!r} member (members: {})".format(
                        archive, entry, [m.name for m in members]))
                member = found[0]
                if not member.isreg():
                    die("{} member {!r} is not a regular file".format(archive, entry))
                if member.size <= 0:
                    die("{} member {!r} is empty".format(archive, entry))
                if not member.mode & 0o111:
                    die("{} member {!r} is not executable (mode {:#o})".format(
                        archive, entry, member.mode))
                if member.name.startswith("./"):
                    die("{} member {!r} has a leading ./".format(archive, entry))
                payload = tar.extractfile(member).read()
        except tarfile.TarError as e:
            die("{} is not a valid tar.gz archive: {}".format(archive, e))
        method = "ustar"
        size = len(payload)

    if len(payload) != size or size <= 0:
        die("{} entry {!r} has the wrong size".format(archive, entry))
    print("verified {}: {} bytes in {!r} ({})".format(archive, size, entry, method))
    return 0


def release_archives(out):
    """The release archives in `out`, sorted by name."""
    found = {}
    for pattern in ("rally-*.tar.gz", "rally-*.zip"):
        for path in out.glob(pattern):
            if path.is_file():
                found[path.name] = path
    return [found[name] for name in sorted(found)]


def parse_sums(path):
    """`{name: hash}` from an existing SHA256SUMS, refusing anything malformed."""
    entries = {}
    for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        line = line.strip()
        if not line:
            continue
        parts = line.split(None, 1)
        if len(parts) != 2:
            die("{}:{}: expected `<sha256>  <file>`, got {!r}".format(path, number, line))
        digest, name = parts[0], parts[1].strip()
        if name.startswith("*"):
            name = name[1:]
        if len(digest) != 64 or any(c not in "0123456789abcdefABCDEF" for c in digest):
            die("{}:{}: {!r} is not a sha256".format(path, number, digest))
        entries[name] = digest.lower()
    return entries


def cmd_sums(args):
    out = Path(args.out)
    if not out.is_dir():
        die("--out {} is not a directory".format(out))
    archives = release_archives(out)
    if not archives:
        die("no rally-*.tar.gz or rally-*.zip in {}".format(out))

    fresh = {path.name: sha256_file(path) for path in archives}
    entries = {}
    sums_path = out / SUM_FILE
    if args.merge:
        if not sums_path.is_file():
            die("--merge needs an existing {} in {}".format(SUM_FILE, out))
        # Keep every entry that this run is not rewriting (the other platforms' archives).
        entries = {name: digest for name, digest in parse_sums(sums_path).items() if name not in fresh}
    entries.update(fresh)

    # `sha256sum` output: the hash, two spaces, the bare file name (no directory, no `*`).
    text = "".join("{}  {}\n".format(entries[name], name) for name in sorted(entries))
    sums_path.write_text(text, encoding="utf-8")
    print("wrote {} with {} entries{}: {}".format(
        sums_path, len(entries), " (merged)" if args.merge else "", ", ".join(sorted(entries))))
    return 0


def main(argv=None):
    parser = argparse.ArgumentParser(
        prog="release-package.py",
        description="Package and verify rally release archives (release.rs layout).")
    sub = parser.add_subparsers(dest="command", required=True)

    pack = sub.add_parser("pack", help="write rally-<tag>-<platform>.tar.gz (or .zip)")
    pack.add_argument("--platform", required=True)
    pack.add_argument("--binary", required=True)
    pack.add_argument("--tag", required=True)
    pack.add_argument("--out", required=True)
    pack.set_defaults(func=cmd_pack)

    sums = sub.add_parser("sums", help="write SHA256SUMS for the archives in --out")
    sums.add_argument("--out", required=True)
    sums.add_argument("--merge", action="store_true",
                      help="keep entries for archives that are not in --out")
    sums.set_defaults(func=cmd_sums)

    verify = sub.add_parser("verify", help="check an archive has the expected entry")
    verify.add_argument("--archive", required=True)
    verify.add_argument("--tag", required=True)
    verify.add_argument("--platform", required=True)
    verify.set_defaults(func=cmd_verify)

    args = parser.parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
