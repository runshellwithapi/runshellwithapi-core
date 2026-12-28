"""Prints the license texts of everything compiled into the release binary.

MIT and similar licenses require these notices to travel with binaries.
"""
import json
import pathlib
import subprocess
import sys

TARGETS = ["x86_64-unknown-linux-musl", "aarch64-unknown-linux-musl"]


def run(*command):
    return subprocess.run(command, check=True, capture_output=True, text=True).stdout


def texts(folder, names=("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT")):
    return [p for p in sorted(folder.iterdir()) if p.is_file() and p.name.upper().startswith(names)]


used = set()
for target in TARGETS:
    tree = run("cargo", "tree", "--locked", "-e", "normal", "--target", target, "--prefix", "none", "-f", "{p}")
    used |= {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}

packages = json.loads(run("cargo", "metadata", "--locked", "--format-version", "1"))["packages"]
missing = []
for package in sorted(packages, key=lambda p: p["name"]):
    key = (package["name"], "v" + package["version"])
    if key not in used or package["source"] is None:
        continue
    print("=" * 80)
    print(f"{package['name']} {package['version']}  ({package['license']})")
    print(package["repository"] or "")
    files = texts(pathlib.Path(package["manifest_path"]).parent)
    if not files:
        missing.append(package["name"])
    for file in files:
        print("-" * 80)
        print(file.read_text(errors="replace").strip())

print("=" * 80)
print("""Rust standard library  (MIT OR Apache-2.0)
https://github.com/rust-lang/rust
Copyright (c) The Rust Project Contributors
""")
print("=" * 80)
print("""musl libc  (MIT)
https://musl.libc.org
Copyright (c) 2005-2020 Rich Felker, et al.

Permission is hereby granted, free of charge, to any person obtaining a copy of
this software and associated documentation files (the "Software"), to deal in
the Software without restriction, including without limitation the rights to
use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of
the Software, and to permit persons to whom the Software is furnished to do so,
subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS
FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER
IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN
CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.""")
if missing:
    sys.exit(f"No license file found for: {', '.join(missing)}")
