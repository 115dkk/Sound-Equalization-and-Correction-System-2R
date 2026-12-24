#!/usr/bin/env python3
"""Write (or check) the third-party notices that ship with the binaries.

MIT, BSD, Zlib, MPL-2.0 and the like ask for their copyright notice and licence
text in binary distributions too, and OFL-1.1 for its text beside every copy
of a font. Three files carry them, each for what its product links:

    apps/secs2r/THIRD-PARTY-NOTICES.txt      app, CLI, host service and shell
    bindings/python/THIRD-PARTY-NOTICES.txt  the wheel and sdist
    bindings/dotnet/THIRD-PARTY-NOTICES.txt  the NuGet package

They are generated and committed: tauri.conf.json, pyproject.toml and the
csproj name them, so a local build needs no extra step. CI runs ``--check``
and fails when a dependency changed without regenerating them:

    python3 .github/scripts/third_party_notices.py          # write
    python3 .github/scripts/third_party_notices.py --check  # compare

The crates come from ``cargo metadata`` for every platform the project ships
to, following normal dependencies only (build scripts and tests do not ship),
and their texts from the unpacked registry sources (``cargo fetch`` first).
The npm packages are the production dependencies in package-lock.json, read
from node_modules (``npm ci`` first). No tool is downloaded.

For ``MIT OR Apache-2.0`` and other choices, the project takes the first
licence of ``PREFERRED`` that the expression offers, so one text is enough.
A crate that packages no licence of its own gets the standard text with the
copyright notice of its repository (``UPSTREAM_COPYRIGHT``), or without one
there with the authors its manifest names. When it names nobody either, the
script stops: look the notice up and add it to the table.

The pure functions are unit-tested in ``test_third_party_notices.py``.
"""
from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

TARGETS = (
    "x86_64-pc-windows-msvc",
    "x86_64-unknown-linux-gnu",
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
)
PRODUCTS = {
    "apps/secs2r/THIRD-PARTY-NOTICES.txt": {
        "title": "SECS 2R",
        "roots": ("secs2r", "secs2r-cli", "secs2r-host", "secs2r-host-shell"),
        "screen": True,
    },
    "bindings/python/THIRD-PARTY-NOTICES.txt": {
        "title": "secs2r (Python)", "roots": ("secs-py",), "screen": False,
    },
    "bindings/dotnet/THIRD-PARTY-NOTICES.txt": {
        "title": "Secs2R (.NET)", "roots": ("secs-dotnet-sys",), "screen": False,
    },
}
UI = Path("apps/secs2r/ui")
# Code ported into our crates and the fonts the screen embeds.
FONT_LICENSES = ("LICENSE-Pretendard.txt", "OFL-Sarasa.txt", "OFL-Orbit.txt")

# The order in which a choice of licences is taken, with the words a packaged
# file's name carries for it.
PREFERRED = (
    ("MIT", ("mit",)),
    ("BSD-3-Clause", ("bsd",)),
    ("BSD-2-Clause", ("bsd",)),
    ("Zlib", ("zlib",)),
    ("ISC", ("isc",)),
    ("Apache-2.0", ("apache",)),
    ("BSL-1.0", ("boost", "bsl")),
    ("MPL-2.0", ("mpl",)),
)
LICENSE_FILE = re.compile(r"^(licen[cs]e|copying|copyright|unlicen[cs]e)", re.IGNORECASE)
NOTICE_FILE = re.compile(r"^notice", re.IGNORECASE)

MIT_TEXT = """Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE."""
BSD3_TEXT = """Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this
   list of conditions and the following disclaimer.
2. Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.
3. Neither the name of the copyright holder nor the names of its contributors
   may be used to endorse or promote products derived from this software
   without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE."""
MPL_TEXT = """This Source Code Form is subject to the terms of the Mozilla Public License,
v. 2.0. A copy of the MPL is at https://mozilla.org/MPL/2.0/, and the source of
this package at the address above."""
STANDARD_TEXT = {"MIT": MIT_TEXT, "BSD-3-Clause": BSD3_TEXT, "MPL-2.0": MPL_TEXT}

# The notice in the licence file of repositories whose crates leave that file
# out of their package (read 2026-12-22). libappindicator-sys names no
# repository; its notice is the one libappindicator packages. faer's is on its
# GitHub mirror, sarah-quinones/faer-rs.
UPSTREAM_COPYRIGHT = {
    "https://codeberg.org/sarah-quinones/faer": "Copyright (c) 2026 sarah quiñones el kazdadi",
    "https://crates.io/crates/libappindicator-sys":
        "Copyright (c) 2017-2021 qDot\nCopyright (c) 2021 Tauri Apps Contributors",
    "https://github.com/Aleph-Alpha/ts-rs": "Copyright (c) 2020 Aleph Alpha GmbH",
    "https://github.com/HEnquist/realfft":
        "Copyright (c) 2020 Henrik Enquist and RealFFT contributors",
    "https://github.com/OpenByteDev/dlopen2":
        "Copyright (c) 2017 Szymon Wieloch\n"
        "Copyright (C) 2019 Ahmed Masud <ahmed.masud@saf.ai>\n"
        "Copyright (C) 2022 OpenByte <development.openbyte@gmail.com>",
    "https://github.com/dropbox/rust-alloc-no-stdlib": "Copyright (c) 2016 Dropbox, Inc.",
    "https://github.com/madsmtm/objc2": "Copyright 2026 Mads Marquart",
    "https://github.com/rustaudio/sample": "Copyright (c) 2016 RustAudio Developers",
    "https://github.com/sarah-ek/equator": "Copyright (c) 2023 sarah",
    "https://github.com/sarah-ek/nano-gemm": "Copyright (c) 2024 sarah el kazdadi",
    "https://github.com/sarah-quinones/pulp": "Copyright (c) 2021 sarah",
    "https://github.com/wravery/webview2-rs": "Copyright (c) 2021 Bill Avery",
}

# LICENSE.txt of the WebView2 SDK 1.0.3800.47 (the NuGet package
# Microsoft.Web.WebView2), whose WebView2LoaderStatic.lib webview2-com-sys
# packages and links into the Windows apps.
WEBVIEW2_TEXT = """Copyright (C) Microsoft Corporation. All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are
met:

   * Redistributions of source code must retain the above copyright
notice, this list of conditions and the following disclaimer.
   * Redistributions in binary form must reproduce the above
copyright notice, this list of conditions and the following disclaimer
in the documentation and/or other materials provided with the
distribution.
   * The name of Microsoft Corporation, or the names of its contributors
may not be used to endorse or promote products derived from this
software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
"AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE."""
# Licences of code a crate packages without their text.
ADDED_TEXTS = {"webview2-com-sys": [WEBVIEW2_TEXT]}

# The Tauri bundler puts this plugin into the deb and the AppImage
# (gstreamer-1.0/libgsttauriasset.so); no manifest of ours names it.
GSTREAMER_PLUGIN = {
    "name": "tauri-gstreamer-plugin",
    "version": "",
    "license": "MIT OR Apache-2.0",
    "url": "https://github.com/tauri-apps/tauri-gstreamer-plugin",
    "texts": [f"Copyright (c) 2017 - Present Tauri Apps Contributors\n\n{MIT_TEXT}"],
}


def chosen_license(expression: str) -> str:
    """The licence taken from an SPDX expression: the first of ``PREFERRED``
    when it offers a choice, else the expression itself (every part of an
    ``AND`` applies)."""
    expression = expression.replace("/", " OR ")
    if " AND " in expression or " OR " not in expression:
        return expression
    offered = {part.strip(" ()") for part in expression.split(" OR ")}
    for name, _ in PREFERRED:
        if name in offered:
            return name
    return expression


def chosen_files(names: list[str], license_id: str) -> list[str]:
    """Which packaged licence files to quote for ``license_id``. A file named
    for the licence wins; without one every licence file is quoted. NOTICE
    files are always quoted (Apache-2.0 section 4d)."""
    notices = sorted(name for name in names if NOTICE_FILE.match(name))
    licenses = sorted(name for name in names if LICENSE_FILE.match(name))
    words = dict(PREFERRED).get(license_id, ())
    named = [name for name in licenses if any(word in name.lower() for word in words)]
    return (named or licenses) + notices


def package_url(package: dict) -> str:
    return package["repository"] or f"https://crates.io/crates/{package['name']}"


def standard_text(package: dict, license_id: str) -> str:
    """The licence of a crate that packages no text of its own."""
    if license_id not in STANDARD_TEXT:
        raise ValueError(f"{package['name']}: no licence file and no standard text for {license_id}")
    notice = UPSTREAM_COPYRIGHT.get(package_url(package).rstrip("/").removesuffix(".git"))
    if notice is None:
        names = (re.sub(r"\s*<[^>]*>", "", author) for author in package["authors"])
        holders = ", ".join(name for name in names if name)
        if not holders:
            raise ValueError("no licence file, no authors and no UPSTREAM_COPYRIGHT entry for "
                             f"{package['name']} ({package_url(package)})")
        notice = f"Copyright (c) {holders}"
    return f"{notice}\n\n{STANDARD_TEXT[license_id]}"


def normalized(text: str) -> str:
    """The text with \\n line ends, no trailing blanks and no outer blank lines."""
    lines = [line.rstrip() for line in text.replace("\ufeff", "").splitlines()]
    return "\n".join(lines).strip("\n")


def shipped(metadata: dict, roots: tuple[str, ...]) -> list[dict]:
    """Registry packages the roots link: normal dependencies, transitively."""
    packages = {package["id"]: package for package in metadata["packages"]}
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    names = {package["name"] for package in metadata["packages"]}
    missing = sorted(set(roots) - names)
    if missing:
        raise ValueError(f"no such workspace packages: {', '.join(missing)}")
    pending = [i for i, package in packages.items()
               if package["name"] in roots and package["source"] is None]
    seen: set[str] = set()
    while pending:
        current = pending.pop()
        if current in seen:
            continue
        seen.add(current)
        pending += [dep["pkg"] for dep in nodes[current]["deps"]
                    if any(kind["kind"] is None for kind in dep["dep_kinds"])]
    return [packages[i] for i in seen if packages[i]["source"] is not None]


def crate_entry(package: dict) -> dict:
    """Name, version, licence, address and quoted texts of one registry crate."""
    folder = Path(package["manifest_path"]).parent
    expression = package["license"] or ""
    license_id = chosen_license(expression)
    names = [path.name for path in folder.iterdir() if path.is_file()]
    if package.get("license_file"):
        names.append(package["license_file"])
    files = [name for name in dict.fromkeys(chosen_files(names, license_id))
             if (folder / name).is_file()]
    texts = [normalized((folder / name).read_text(encoding="utf-8", errors="replace"))
             for name in files]
    # faer packages only the licences of the code it took over.
    grants = "Permission is hereby granted" in " ".join(" ".join(texts).split())
    if not texts or (expression == "MIT" and not grants):
        texts.insert(0, standard_text(package, license_id))
    texts += ADDED_TEXTS.get(package["name"], [])
    return {
        "name": package["name"],
        "version": package["version"],
        "license": expression or "see the text below",
        "url": package_url(package),
        "texts": texts,
    }


def npm_entries(lock: dict, modules: Path) -> list[dict]:
    """The production packages of package-lock.json, with their licence texts."""
    entries = []
    for path, package in lock["packages"].items():
        if not path or package.get("dev") or package.get("optional"):
            continue
        folder = modules.parent / path
        names = [item.name for item in folder.iterdir() if item.is_file()]
        files = chosen_files(names, chosen_license(package.get("license", "")))
        if not files:
            raise ValueError(f"{path} packages no licence file")
        name = path.rpartition("node_modules/")[2]
        entries.append({
            "name": name,
            "version": package["version"],
            "license": package.get("license", "see the text below"),
            "url": f"https://www.npmjs.com/package/{name}",
            "texts": [normalized((folder / file).read_text(encoding="utf-8")) for file in files],
        })
    return entries


def render(title: str, sections: list[tuple[str, list[dict]]]) -> str:
    """The notices file. A text shared by several packages is printed once,
    after the list of the packages it belongs to."""
    rule = "=" * 78
    out = [
        f"Third-party notices for {title}",
        "",
        "This product contains the packages below. Each keeps its own licence; the",
        "product as a whole is under the licence in its LICENSE file.",
        "",
        "Generated by .github/scripts/third_party_notices.py. Do not edit.",
    ]
    for heading, entries in sections:
        out += ["", rule, heading, rule]
        groups: dict[tuple[str, ...], list[dict]] = {}
        for entry in sorted(entries, key=lambda e: (e["name"], e["version"])):
            groups.setdefault(tuple(entry["texts"]), []).append(entry)
        for texts, members in groups.items():
            out.append("")
            out += [f"{e['name']} {e['version']} ({e['license']}) {e['url']}".rstrip()
                    for e in members]
            for text in texts:
                out += ["", text]
            out += ["", "-" * 78]
    return "\n".join(out) + "\n"


def _metadata(target: str, repo: Path) -> dict:
    result = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target],
        cwd=repo, check=True, capture_output=True, text=True, encoding="utf-8")
    return json.loads(result.stdout)


def _file_entry(name: str, url: str, license_id: str, path: Path) -> dict:
    return {"name": name, "version": "", "license": license_id, "url": url,
            "texts": [normalized(path.read_text(encoding="utf-8"))]}


def generate(repo: Path) -> dict[str, str]:
    metadata = [_metadata(target, repo) for target in TARGETS]
    ported = [
        _file_entry(f"Code ported into {path.parent.name}", "", "see the text below", path)
        for path in sorted(repo.glob("crates/*/THIRD_PARTY_LICENSES.txt"))
    ]
    files = {}
    for output, product in PRODUCTS.items():
        crates = {(p["name"], p["version"]): p
                  for data in metadata for p in shipped(data, product["roots"])}
        sections = [("Rust packages", [crate_entry(p) for p in crates.values()]),
                    ("Ported source code", ported)]
        if product["screen"]:
            lock = json.loads((repo / UI / "package-lock.json").read_text(encoding="utf-8"))
            fonts = repo / UI / "src/fonts"
            sections += [
                ("Screen packages", npm_entries(lock, repo / UI / "node_modules")),
                ("Fonts", [_file_entry(name.partition("-")[2].partition(".")[0], "", "OFL-1.1",
                                       fonts / name) for name in FONT_LICENSES]),
                ("Added by the Tauri bundler on Linux", [GSTREAMER_PLUGIN]),
            ]
        files[output] = render(product["title"], sections)
    return files


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--check", action="store_true",
                        help="fail when a committed file differs from what would be written")
    args = parser.parse_args(argv)
    repo = Path(__file__).resolve().parents[2]
    stale = []
    for name, text in generate(repo).items():
        path = repo / name
        if args.check:
            current = path.read_text(encoding="utf-8") if path.is_file() else ""
            if current != text:
                stale.append(name)
        else:
            path.write_text(text, encoding="utf-8", newline="\n")
        print(f"{name}: {len(text.encode('utf-8'))} bytes")
    if stale:
        print("::error::third-party notices are out of date: " + ", ".join(stale)
              + ". Run python3 .github/scripts/third_party_notices.py and commit the result.")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
