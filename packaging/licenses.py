#!/usr/bin/env python3
"""Prints the licenses of everything that is compiled into the programs."""

import json
import pathlib
import struct
import subprocess
import zlib

TARGET = "x86_64-unknown-linux-gnu"
# Code some crates build from sources of their own, whose licenses are beside those sources.
BUILT_FROM = {"onig_sys": ["oniguruma/COPYING"]}
# The syntax definitions two-face carries, which name their licenses in a file of its own:
# syntect's dump, bincode in zlib, of { for_syntaxes: [License], for_themes: [License] } where
# License is { ty: u32, text: String, rel_path: String }.
LICENSE_TYPES = ["Sublime", "MIT", "BSD-2-Clause", "BSD-2-Clause-FreeBSD", "Unlicense",
                 "BSD-3-Clause", "Apache-2.0", "WTFPL"]


def syntaxes(folder):
    data = zlib.decompress((folder / "generated/acknowledgements_full.bin").read_bytes())
    at = 0

    def take(form):
        nonlocal at
        (value,) = struct.unpack_from(form, data, at)
        at += struct.calcsize(form)
        return value

    def text():
        nonlocal at
        length = take("<Q")
        at += length
        return data[at - length:at].decode()

    for _ in range(take("<Q")):
        kind, words, path = LICENSE_TYPES[take("<I")], text(), text()
        yield f"\n--- {path} ({kind})\n{words.strip()}"
metadata = json.loads(
    subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", TARGET]
    )
)
own = set(metadata["workspace_members"])
packages = {package["id"]: package for package in metadata["packages"]}

# What is only needed to build or to test is not in the programs.
used, todo = set(), list(own)
nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
while todo:
    name = todo.pop()
    if name in used:
        continue
    used.add(name)
    for dependency in nodes[name]["deps"]:
        if any(kind["kind"] is None for kind in dependency["dep_kinds"]):
            todo.append(dependency["pkg"])

print("Tern contains these libraries, under their own licenses.")
for package in sorted((packages[name] for name in used - own), key=lambda p: p["name"]):
    print(f"\n{'=' * 78}\n{package['name']} {package['version']}  ({package['license']})")
    if package["repository"]:
        print(package["repository"])
    folder = pathlib.Path(package["manifest_path"]).parent
    for path in sorted(folder.iterdir()):
        if path.is_file() and path.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE")):
            print(f"\n--- {path.name}\n{path.read_text(errors='replace').strip()}")
    for name in BUILT_FROM.get(package["name"], []):
        print(f"\n--- {name}\n{(folder / name).read_text(errors='replace').strip()}")
    if package["name"] == "two-face":
        print("\nIts syntax definitions:")
        for listed in syntaxes(folder):
            print(listed)
