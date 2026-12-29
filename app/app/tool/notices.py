#!/usr/bin/env python3
"""Writes assets/notices.json: the licence texts of the Rust packages in the app's native file, for the page of licences.

    python app/tool/notices.py          writes it
    python app/tool/notices.py --check  fails when it is not what Cargo.lock has now

Flutter adds those of the Dart packages itself. No versions are in it, so that it changes with a text and not with a version.
"""

import json
import re
import subprocess
import sys
from pathlib import Path

APP = Path(__file__).resolve().parent.parent
TARGET = APP / "assets" / "notices.json"
NAMED = re.compile(r"(?i)(licen[cs]e|copying|notice|copyright|unlicense)")
OURS = re.compile(r"https://github\.com/(Boriken-Dev|jose-pr)/")


def shipped(metadata: dict) -> list[dict]:
    """The packages that the app's native file and batey-cli are built of, on any system; not those that only build or test."""
    packages = {each["id"]: each for each in metadata["packages"]}
    needs = {each["id"]: each["deps"] for each in metadata["resolve"]["nodes"]}
    todo = [id for id, each in packages.items() if each["name"] in ("batey-native", "batey-cli") and not each["source"]]
    seen = set(todo)
    while todo:
        for need in needs[todo.pop()]:
            if need["pkg"] not in seen and any(kind["kind"] is None for kind in need["dep_kinds"]):
                seen.add(need["pkg"])
                todo.append(need["pkg"])
    found = [packages[id] for id in seen if packages[id]["source"]]
    return sorted(found, key=lambda each: (each["name"], each["version"]))


def texts(package: dict) -> list[str]:
    """What its licence files say; of a choice of licences that has MIT, the MIT one alone."""
    folder = Path(package["manifest_path"]).parent
    files = [each for each in sorted(folder.iterdir()) if each.is_file() and NAMED.match(each.name)]
    choice = re.split(r"\s+OR\s+|\s*/\s*", package["license"] or "")
    mit = [each for each in files if re.search(r"(?i)mit", each.name)]
    if "MIT" in choice and mit:
        notes = [each for each in files if re.match(r"(?i)(notice|copyright)", each.name)]
        files = mit + [each for each in notes if each not in mit]
    said = []
    for each in files:
        lines = each.read_text("utf-8", errors="replace").replace("\f", "").splitlines()
        said.append("\n".join(line.rstrip() for line in lines).strip("\n"))
    if said:
        return said
    # A repository of ours has its one licence at its root, which a package of it does not carry.
    where = package["repository"] or package["homepage"]
    if OURS.match(package["source"].removeprefix("git+")):
        where = package["source"].removeprefix("git+").split("?")[0]
        package = {**package, "license": package["license"] or "MPL-2.0"}
    return [f"{package['license'] or 'No licence is named.'}\n\n{where or ''}".strip()]


def notices() -> str:
    command = ["cargo", "metadata", "--format-version", "1", "--locked", "--manifest-path", APP.parent / "Cargo.toml"]
    metadata = json.loads(subprocess.run(command, check=True, stdout=subprocess.PIPE).stdout)
    by_text: dict[str, tuple[str, set[str]]] = {}
    for package in shipped(metadata):
        for text in texts(package):
            by_text.setdefault(" ".join(text.split()), (text, set()))[1].add(package["name"])
    # Of texts that differ in their line breaks alone the first is kept.
    entries = [{"packages": sorted(names), "text": text} for text, names in by_text.values()]
    entries.sort(key=lambda entry: (entry["packages"], " ".join(entry["text"].split())))
    return json.dumps(entries, ensure_ascii=False, indent=1) + "\n"


def main() -> int:
    wanted = notices().encode()
    if "--check" in sys.argv[1:]:
        same = TARGET.is_file() and TARGET.read_bytes() == wanted
        print("notices.json is as Cargo.lock has it" if same else "notices.json is old: run app/tool/notices.py")
        return 0 if same else 1
    TARGET.write_bytes(wanted)
    print(f"{TARGET}: {len(wanted) // 1024} KB")
    return 0


if __name__ == "__main__":
    sys.exit(main())
