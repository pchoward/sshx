#!/usr/bin/env python3
"""Write latest.json (the auto-update manifest) for a release.

usage: update-manifest.py <dir with packages and .sig files> <tag> <base url> [notes file]

Each signed package becomes a platform entry. The updater looks for
"<os>-<arch>-<installer>" first, then "<os>-<arch>", so each OS also gets a
plain fallback key: it lets copies that can't self-update (the portable
.exe) still see that a new version exists.
"""
import datetime
import json
import pathlib
import sys

# (filename suffix, platform key, plain fallback key)
KINDS = [
    (".msi", "windows-x86_64-msi", "windows-x86_64"),
    ("_aarch64.app.tar.gz", "darwin-aarch64-app", "darwin-aarch64"),
    ("_x64.app.tar.gz", "darwin-x86_64-app", "darwin-x86_64"),
    (".AppImage", "linux-x86_64-appimage", "linux-x86_64"),
    (".deb", "linux-x86_64-deb", None),
]


def manifest(folder: pathlib.Path, tag: str, base_url: str, notes: str) -> dict:
    platforms: dict = {}
    for sig in sorted(folder.glob("*.sig")):
        package = sig.name[: -len(".sig")]
        if not (folder / package).is_file():
            raise SystemExit(f"{sig.name} has no package next to it")
        kind = next((k for k in KINDS if package.endswith(k[0])), None)
        if kind is None:
            raise SystemExit(f"Don't know which platform {package} is for")
        entry = {"signature": sig.read_text().strip(), "url": f"{base_url}/{package}"}
        platforms[kind[1]] = entry
        if kind[2]:
            platforms.setdefault(kind[2], entry)
    if not platforms:
        raise SystemExit("No signed packages (.sig files): is TAURI_SIGNING_PRIVATE_KEY set in CI?")
    return {
        "version": tag.removeprefix("v"),
        "notes": notes.strip(),
        "pub_date": datetime.datetime.now(datetime.timezone.utc).replace(microsecond=0).isoformat().replace("+00:00", "Z"),
        "platforms": platforms,
    }


if __name__ == "__main__":
    folder, tag, base = pathlib.Path(sys.argv[1]), sys.argv[2], sys.argv[3].rstrip("/")
    notes_file = pathlib.Path(sys.argv[4]) if len(sys.argv) > 4 else None
    notes = notes_file.read_text() if notes_file and notes_file.is_file() else ""
    json.dump(manifest(folder, tag, base, notes), sys.stdout, indent=2)
    print()
