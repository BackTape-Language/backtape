#!/usr/bin/env python3
"""Packs the release binaries as wheels, so that 'pip install backtape' puts `bt` on the PATH.

    dist/wheels.py VERSION ARCHIVES OUT     # ARCHIVES holds the release's bt-*.tar.gz and .zip
"""
import base64, hashlib, pathlib, sys, tarfile, zipfile

# The Linux binaries are static, so they run with either C library.
TAGS = {
    "bt-macos-arm64.tar.gz": "macosx_11_0_arm64",
    "bt-macos-x64.tar.gz": "macosx_10_12_x86_64",
    "bt-linux-x64.tar.gz": "manylinux_2_17_x86_64.manylinux2014_x86_64.musllinux_1_1_x86_64",
    "bt-linux-arm64.tar.gz": "manylinux_2_17_aarch64.manylinux2014_aarch64.musllinux_1_1_aarch64",
    "bt-windows-x64.zip": "win_amd64",
    "bt-windows-arm64.zip": "win_arm64",
}
ROOT = pathlib.Path(__file__).resolve().parent.parent
RAW = "https://raw.githubusercontent.com/BackTape-Language/backtape/main/"


def binary(archive):
    """The program inside an archive, and its file name."""
    if archive.suffix == ".zip":
        with zipfile.ZipFile(archive) as z:
            name = next(n for n in z.namelist() if n.rsplit("/", 1)[-1] == "bt.exe")
            return "bt.exe", z.read(name)
    with tarfile.open(archive) as t:
        member = next(m for m in t.getmembers() if m.name.rsplit("/", 1)[-1] == "bt")
        return "bt", t.extractfile(member).read()


def metadata(version):
    readme = (ROOT / "README.md").read_text(encoding="utf-8").replace('="assets/', f'="{RAW}assets/')
    return f"""Metadata-Version: 2.4
Name: backtape
Version: {version}
Summary: BackTape: a readable esolang with its own compiler and decompiler
Keywords: esolang,compiler,decompiler,language
License-Expression: BSD-3-Clause
License-File: LICENSE
Project-URL: Source, https://github.com/BackTape-Language/backtape
Project-URL: Try it, https://backtape-language.github.io/backtape/
Classifier: Programming Language :: Rust
Classifier: Topic :: Software Development :: Compilers
Requires-Python: >=3.8
Description-Content-Type: text/markdown

{readme}"""


def wheel(version, tag, name, program, out):
    info = f"backtape-{version}.dist-info"
    files = [
        (f"backtape-{version}.data/scripts/{name}", program, 0o755),
        (f"{info}/METADATA", metadata(version).encode(), 0o644),
        (f"{info}/WHEEL", f"Wheel-Version: 1.0\nGenerator: wheels.py\nRoot-Is-Purelib: false\n{''.join(f'Tag: py3-none-{t}{chr(10)}' for t in tag.split('.'))}".encode(), 0o644),
        (f"{info}/licenses/LICENSE", (ROOT / "LICENSE").read_bytes(), 0o644),
    ]
    record = "".join(
        f"{path},sha256={base64.urlsafe_b64encode(hashlib.sha256(data).digest()).rstrip(b'=').decode()},{len(data)}\n"
        for path, data, _ in files
    ) + f"{info}/RECORD,,\n"
    files.append((f"{info}/RECORD", record.encode(), 0o644))
    target = out / f"backtape-{version}-py3-none-{tag}.whl"
    with zipfile.ZipFile(target, "w", zipfile.ZIP_DEFLATED) as z:
        for path, data, mode in files:
            entry = zipfile.ZipInfo(path)
            entry.external_attr = (0o100000 | mode) << 16
            entry.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(entry, data)
    return target


if __name__ == "__main__":
    version, archives, out = sys.argv[1], pathlib.Path(sys.argv[2]), pathlib.Path(sys.argv[3])
    out.mkdir(parents=True, exist_ok=True)
    for archive, tag in TAGS.items():
        print(wheel(version, tag, *binary(archives / archive), out).name)
