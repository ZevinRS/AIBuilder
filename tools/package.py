"""Builds the Windows download: a zip with the program, its editable prompts and all licenses.

Run from anywhere with `python tools/package.py`. The result goes in target/public.
"""
import json
import os
import pathlib
import re
import subprocess
import sys
import zipfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "target" / "public"
TARGET = "x86_64-pc-windows-msvc"


def cargo_home():
    return pathlib.Path(os.environ.get("CARGO_HOME", pathlib.Path.home() / ".cargo"))


def build():
    # The C runtime is built in, so nothing else has to be installed. Paths of this computer stay out of the program.
    flags = [
        "-Ctarget-feature=+crt-static",
        f"--remap-path-prefix={ROOT}=aibuilder",
        f"--remap-path-prefix={cargo_home()}=cargo",
        f"--remap-path-prefix={pathlib.Path.home()}=home",
    ]
    # The script engine is C++, whose compiler has its own option for this.
    env = dict(os.environ, CARGO_ENCODED_RUSTFLAGS="\x1f".join(flags), CL=f"/d1trimfile:{pathlib.Path.home()}\\")
    subprocess.run(["cargo", "build", "--release", "--locked", "-p", "aibuilder", "--target", TARGET, "--target-dir", str(OUT)], cwd=ROOT, env=env, check=True)
    exe = OUT / TARGET / "release" / "aibuilder.exe"
    data = exe.read_bytes().lower()
    home = str(pathlib.Path.home()).lower()
    for text in {home, home.replace("\\", "/")}:
        if text.encode() in data or text.encode("utf-16-le") in data:
            raise SystemExit("the program still contains the path of your home folder")
    return exe


def licenses():
    """The license texts of everything built into the program, which their terms ask to include."""
    run = lambda *a: subprocess.run(["cargo", *a], cwd=ROOT, check=True, capture_output=True, encoding="utf-8").stdout
    used = {tuple(l.split()[:2]) for l in run("tree", "-p", "aibuilder", "-e", "normal,build", "--target", TARGET, "--prefix", "none").splitlines() if l.strip()}
    texts, missing = {}, []
    for p in json.loads(run("metadata", "--format-version", "1", "--locked"))["packages"]:
        if p["source"] is None or (p["name"], "v" + p["version"]) not in used:
            continue
        folder = pathlib.Path(p["manifest_path"]).parent
        found = [f for f in sorted(folder.rglob("*")) if f.is_file() and re.match(r"(?i)(licen[cs]e|copying|notice|copyright|unlicense|ofl)", f.name) and f.suffix.lower() not in (".rs", ".html")]
        label = f"{p['name']} {p['version']} ({p['license'] or 'see text'}) {p['repository'] or ''}".strip()
        if not found:
            missing.append(label)
        for f in found:
            texts.setdefault(f.read_text(encoding="utf-8", errors="replace").strip(), []).append(label)
    out = ["AIBuilder includes the following open source software.\n"]
    for text, names in sorted(texts.items(), key=lambda t: t[1][0].lower()):
        out.append("=" * 80 + "\n" + "\n".join(sorted(set(names))) + "\n" + "-" * 80 + "\n" + text + "\n")
    if missing:
        mit = (ROOT / "LICENSE").read_text(encoding="utf-8").split("\n\n", 2)[2]
        out.append("=" * 80 + "\nThese ship no license file. Their stated licenses are in brackets. Where MIT is offered it is used, with the text\nbelow. The Apache License 2.0 is printed in full further up.\n" + "\n".join(sorted(missing)) + "\n" + "-" * 80 + "\nMIT License. Copyright (c) the authors of each project above.\n\n" + mit)
    return "\n".join(out)


def main():
    if sys.platform != "win32":
        raise SystemExit("the download can only be built on Windows")
    version = re.search(r'^version = "(.+?)"', (ROOT / "Cargo.toml").read_text(encoding="utf-8"), re.M)[1]
    exe = build()
    name = f"AIBuilder-{version}-windows-x64"
    path = OUT / f"{name}.zip"
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        z.write(exe, f"{name}/aibuilder.exe")
        z.write(ROOT / "LICENSE", f"{name}/LICENSE.txt")
        z.writestr(f"{name}/THIRD-PARTY-LICENSES.txt", licenses())
        for f in sorted((ROOT / "prompts").iterdir()):
            z.write(f, f"{name}/prompts/{f.name}")
    print(path, f"{path.stat().st_size / 1e6:.1f} MB")


main()
