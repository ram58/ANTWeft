"""Writes the wheel for `antweft package`. Run by Antweft with the project's Python.

argv[1] is a JSON object:
  root     the project folder
  py_dir   .antweft/py: the built modules, the Go library and the `antweft` runtime package
  stubs    the generated .pyi files
  python   the project's own .py files, relative to root
  out      the folder to write the wheel into
  abi3     the modules use only the stable ABI: one wheel for every CPython from 3.11
Prints the wheel's path, then one "note: ..." line per thing the user should know.
"""

import base64
import hashlib
import json
import os
import re
import sys
import sysconfig
import zipfile

args = json.loads(sys.argv[1])
root = args["root"]
notes = []

# Name and version: the project's pyproject.toml if it says, else the folder name and 0.0.0.
name, version, requires = None, None, []
pyproject = os.path.join(root, "pyproject.toml")
if os.path.isfile(pyproject):
    import tomllib

    with open(pyproject, "rb") as f:
        project = tomllib.load(f).get("project", {})
    name, version = project.get("name"), project.get("version")
    requires = [d for d in project.get("dependencies", []) if isinstance(d, str)]
if not name:
    name = os.path.basename(os.path.normpath(root))
    notes.append(f"named `{name}` after the folder; set [project] name in pyproject.toml to choose")
if not version:
    version = "0.0.0"
    notes.append("version 0.0.0; set [project] version in pyproject.toml to choose")
dist = re.sub(r"[^A-Za-z0-9.]+", "_", re.sub(r"[-_.]+", "_", name)).strip("_") or "project"
if not re.fullmatch(r"[0-9]+(\.[0-9]+)*([.-]?(a|b|rc|post|dev)[0-9]*)*", version):
    sys.exit(f"error: version {version!r} isn't a valid Python version (e.g. 1.2.0)")

# Tags: built for exactly this Python (version, and free-threaded or not) and this platform.
py_major, py_minor = sys.version_info[:2]
free = bool(sysconfig.get_config_var("Py_GIL_DISABLED"))
py_tag = f"cp{py_major}{py_minor}"
abi_tag = py_tag + ("t" if free else "")
abi3 = bool(args.get("abi3"))
if abi3:
    py_tag, abi_tag = "cp311", "abi3"
plat = sysconfig.get_platform().replace("-", "_").replace(".", "_")


def macho(path):
    """(architectures, oldest macOS as (major, minor)) of a Mach-O file, thin or universal."""
    import struct

    with open(path, "rb") as f:
        data = f.read()
    cpus = {0x0100000C: "arm64", 0x01000007: "x86_64"}
    slices = []
    if data[:4] == b"\xca\xfe\xba\xbe":  # universal: big-endian header, then one entry per slice
        (n,) = struct.unpack_from(">I", data, 4)
        for i in range(n):
            _, _, off, size, _ = struct.unpack_from(">iiIII", data, 8 + 20 * i)
            slices.append(data[off:off + size])
    else:
        slices.append(data)
    archs, oldest = set(), (0, 0)
    for sl in slices:
        magic, cpu, _, _, ncmds, _, _ = struct.unpack_from("<IiiIIII", sl, 0)
        if magic != 0xFEEDFACF:
            raise SystemExit(f"error: {os.path.basename(path)} isn't a 64-bit Mach-O file")
        archs.add(cpus.get(cpu, f"cpu{cpu:#x}"))
        at = 32
        for _ in range(ncmds):
            cmd, size = struct.unpack_from("<II", sl, at)
            if cmd == 0x32:  # LC_BUILD_VERSION: platform, minos
                (v,) = struct.unpack_from("<I", sl, at + 12)
                oldest = max(oldest, (v >> 16, (v >> 8) & 0xFF))
            elif cmd == 0x24:  # LC_VERSION_MIN_MACOSX: version
                (v,) = struct.unpack_from("<I", sl, at + 8)
                oldest = max(oldest, (v >> 16, (v >> 8) & 0xFF))
            at += size
    return archs, oldest


if sys.platform == "darwin":
    # The tag says what the binaries need, not what this Python was built for: a universal2
    # Python builds arm64-only modules here, and the oldest macOS is the newest any file needs.
    archs, oldest = None, (10, 9)
    for dirpath, _, filenames in os.walk(args["py_dir"]):
        for fn in filenames:
            if fn.endswith((".so", ".dylib")):
                a, o = macho(os.path.join(dirpath, fn))
                archs = a if archs is None else archs & a
                oldest = max(oldest, o)
    if archs:
        arch = "universal2" if archs >= {"arm64", "x86_64"} else sorted(archs)[0]
        major, minor_os = oldest
        plat = f"macosx_{major}_{0 if major >= 11 else minor_os}_{arch}"
# Libraries a manylinux wheel may need from the system (PEP 600, the libraries every glibc
# distribution has); anything else must be inside the wheel.
MANYLINUX_LIBS = {
    "libc.so.6", "libm.so.6", "libdl.so.2", "librt.so.1", "libpthread.so.0", "libutil.so.1",
    "libnsl.so.1", "libresolv.so.2", "libgcc_s.so.1", "ld-linux-x86-64.so.2", "ld-linux-aarch64.so.1",
}


def elf_needs(path):
    """(libraries it needs, symbol versions it needs) of a 64-bit little-endian ELF file."""
    import struct

    with open(path, "rb") as f:
        data = f.read()
    if data[:4] != b"\x7fELF" or data[4] != 2 or data[5] != 1:
        raise SystemExit(f"error: {os.path.basename(path)} isn't a 64-bit little-endian ELF file")
    shoff, = struct.unpack_from("<Q", data, 0x28)
    shentsize, shnum = struct.unpack_from("<HH", data, 0x3A)
    sections = [struct.unpack_from("<IIQQQQIIQQ", data, shoff + i * shentsize) for i in range(shnum)]

    def string(sec, off):
        start = sections[sec][4] + off
        return data[start:data.index(b"\0", start)].decode()

    needed, versions = set(), set()
    for name, kind, _, _, off, size, link, _, _, entsize in sections:
        if kind == 6:  # SHT_DYNAMIC: DT_NEEDED entries
            for at in range(off, off + size, 16):
                tag, val = struct.unpack_from("<qQ", data, at)
                if tag == 1:
                    needed.add(string(link, val))
        elif kind == 0x6FFFFFFE:  # SHT_GNU_verneed: the versions each library must provide
            at = off
            while True:
                _, cnt, _, aux, nxt = struct.unpack_from("<HHIII", data, at)
                a = at + aux
                for _ in range(cnt):
                    _, _, _, vname, anext = struct.unpack_from("<IHHII", data, a)
                    versions.add(string(link, vname))
                    a += anext
                if not nxt:
                    break
                at += nxt
    return needed, versions


if plat.startswith("linux_"):
    # The tag is what the built files actually need, as auditwheel decides it: the newest
    # GLIBC_x.y symbol version any of them uses, and only libraries every distribution has.
    arch = plat[len("linux_"):]
    ours = set()
    for dirpath, _, filenames in os.walk(args["py_dir"]):
        ours.update(fn for fn in filenames if ".so" in fn)
    newest, musl, outside = (2, 5), False, set()
    for dirpath, _, filenames in os.walk(args["py_dir"]):
        for fn in filenames:
            if fn.endswith(".so") or ".so." in fn:
                needed, versions = elf_needs(os.path.join(dirpath, fn))
                for v in versions:
                    m = re.fullmatch(r"GLIBC_(\d+)\.(\d+)(?:\.\d+)?", v)
                    if m:
                        newest = max(newest, (int(m.group(1)), int(m.group(2))))
                for lib in needed:
                    if lib.startswith(("libc.musl", "ld-musl")):
                        musl = True
                    elif lib not in MANYLINUX_LIBS and lib not in ours:
                        outside.add(lib)
    if outside:
        notes.append(
            f"platform tag {plat}: the built files need {', '.join(sorted(outside))}, which isn't on every "
            "Linux, so this isn't a manylinux wheel (PyPI refuses it); build C++ with zig (the default), "
            "which links its C++ library in"
        )
    elif musl:
        plat = f"musllinux_1_2_{arch}"
    else:
        plat = f"manylinux_{newest[0]}_{newest[1]}_{arch}"
        if newest > (2, 17):
            notes.append(f"{plat}: the built files need glibc {newest[0]}.{newest[1]} or newer")
tag = f"{py_tag}-{abi_tag}-{plat}"
info = f"{dist}-{version}.dist-info"
wheel_path = os.path.join(args["out"], f"{dist}-{version}-{tag}.whl")

# The `antweft` runtime package goes in its own wheel, which every project wheel depends on, so
# two projects installed together share it instead of overwriting each other's copy. Each
# project's library map is its own file in it, named after the project.
runtime_files = []
files = []  # (path in the wheel, bytes)
for dirpath, dirnames, filenames in os.walk(args["py_dir"]):
    dirnames[:] = sorted(d for d in dirnames if d != "__pycache__")
    for fn in sorted(filenames):
        if fn.endswith((".h", ".pyc")):
            continue
        full = os.path.join(dirpath, fn)
        rel = os.path.relpath(full, args["py_dir"]).replace(os.sep, "/")
        with open(full, "rb") as f:
            data = f.read()
        if rel == "antweft/_libraries.json":
            files.append((f"antweft/_libraries/{dist}.json", data))
        elif rel.startswith("antweft/"):
            runtime_files.append((rel, data))
        else:
            files.append((rel, data))
runtime_version = re.search(
    r'^__version__ = "([^"]+)"', dict(runtime_files).get("antweft/__init__.py", b"").decode(), re.M
)
runtime_version = runtime_version.group(1) if runtime_version else "0"
for stub in args["stubs"]:
    with open(stub, "rb") as f:
        files.append((os.path.basename(stub), f.read()))
for rel in args["python"]:
    with open(os.path.join(root, rel), "rb") as f:
        files.append((rel.replace(os.sep, "/"), f.read()))

requires_python = ">=3.11" if abi3 else f"=={py_major}.{py_minor}.*"
metadata = (
    f"Metadata-Version: 2.1\nName: {name}\nVersion: {version}\n"
    f"Requires-Python: {requires_python}\n"
    f"Requires-Dist: antweft-runtime=={runtime_version}\n"
    + "".join(f"Requires-Dist: {r}\n" for r in requires)
    + "Summary: Built by Antweft from Python, Rust, C and Go sources.\n"
)


def digest(data):
    d = base64.urlsafe_b64encode(hashlib.sha256(data).digest()).rstrip(b"=").decode()
    return f"sha256={d},{len(data)}"


def write_wheel(path, info, contents, wheel_text, metadata_text):
    contents = list(contents)
    contents.append((f"{info}/METADATA", metadata_text.encode()))
    contents.append((f"{info}/WHEEL", wheel_text.encode()))
    record = "".join(f"{p},{digest(d)}\n" for p, d in contents) + f"{info}/RECORD,,\n"
    contents.append((f"{info}/RECORD", record.encode()))
    tmp = path + ".partial"
    with zipfile.ZipFile(tmp, "w", zipfile.ZIP_DEFLATED) as z:
        for p, data in contents:
            zi = zipfile.ZipInfo(p, date_time=(2020, 1, 1, 0, 0, 0))  # reproducible
            zi.compress_type = zipfile.ZIP_DEFLATED
            # Native libraries and modules keep their execute bit; everything else is 644.
            mode = 0o755 if p.endswith((".so", ".dylib", ".pyd", ".dll")) else 0o644
            zi.external_attr = (0o100000 | mode) << 16
            z.writestr(zi, data)
    os.replace(tmp, path)


os.makedirs(args["out"], exist_ok=True)
write_wheel(
    wheel_path,
    info,
    files,
    f"Wheel-Version: 1.0\nGenerator: antweft\nRoot-Is-Purelib: false\nTag: {tag}\n",
    metadata,
)
runtime_info = f"antweft_runtime-{runtime_version}.dist-info"
runtime_path = os.path.join(args["out"], f"antweft_runtime-{runtime_version}-py3-none-any.whl")
write_wheel(
    runtime_path,
    runtime_info,
    runtime_files,
    "Wheel-Version: 1.0\nGenerator: antweft\nRoot-Is-Purelib: true\nTag: py3-none-any\n",
    f"Metadata-Version: 2.1\nName: antweft-runtime\nVersion: {runtime_version}\n"
    "Summary: The small runtime package (exceptions, library lookup) of programs built by Antweft.\n"
    "License: PolyForm-Noncommercial-1.0.0 (c) RCT; commercial use needs a licence from RCT: "
    "https://github.com/ram58/ANTWeft/blob/main/COMMERCIAL-LICENSE.md\n",
)
print(wheel_path)
print(runtime_path)
for n in notes:
    print("note:", n)
