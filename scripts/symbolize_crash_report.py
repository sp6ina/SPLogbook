#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Mariusz Woźniak (SP6INA)
"""Offline symbolization of a SPLogbook crash report (D-36, STAGE-V141 #8).

A crash report (``crash_*.log``) written by the stripped release build contains the
runtime address of every stack frame (``N: 0x... - <unknown>``) and the runtime address of
a known function, the crash anchor ``splogbook::core::crash_report::crash_anchor``. The
debug symbols of the same build are an unpublished CI artifact:

* Linux  — ``SPLogbook-Linux-x86_64-symbols``: ``SPLogbook.debug`` (``objcopy
  --only-keep-debug``), ``COMMIT``.
* Windows — ``SPLogbook-Windows-x64-symbols``: ``SPLogbook.exe`` + ``SPLogbook.pdb``
  (keep them in the same directory) and ``SPLogbook.map`` (linker MAP file), ``COMMIT``.

The script finds the anchor's link-time address (``nm`` on the ``.debug`` file, or the MAP
file on Windows), computes the load bias (ASLR) ``runtime anchor - link-time anchor`` and
resolves every frame to ``function file:line`` with ``llvm-symbolizer`` (ELF or PE/PDB) or
``addr2line`` (ELF). Nothing is sent anywhere.

Usage::

    # Linux report
    python3 scripts/symbolize_crash_report.py crash_....log --symbols SPLogbook.debug

    # Windows report (SPLogbook.pdb next to SPLogbook.exe)
    python scripts/symbolize_crash_report.py crash_....log --symbols SPLogbook.exe \\
        --map SPLogbook.map

    # Only print the computed link-time addresses (no external tool needed)
    python3 scripts/symbolize_crash_report.py crash_....log --anchor-static 0x1234 --dry-run

Check that ``COMMIT`` in the symbols artifact equals ``commit:`` in the report: symbols of
another build give wrong results.

Requirements: Python 3.8+; ``llvm-symbolizer`` (``rustup component add llvm-tools`` or an
LLVM install) or GNU ``addr2line``/``nm`` (binutils) for ELF.
"""

from __future__ import annotations

import argparse
import re
import shutil
import struct
import subprocess
import sys
from pathlib import Path

ANCHOR_SYMBOL = "splogbook::core::crash_report::crash_anchor"
# Legacy Rust mangling of the anchor path (also used for MSVC targets).
ANCHOR_MANGLED_FRAGMENT = "12crash_report12crash_anchor"
FRAME_RE = re.compile(r"^\s*(\d+):\s+(0x[0-9a-fA-F]+)\s+-\s+(.*)$")
FIELD_RE = re.compile(r"^([a-z_]+):\s*(.*)$")


class CrashReport:
    """Fields and stack frames parsed from a crash report."""

    def __init__(self, fields: dict[str, str], frames: list[tuple[int, int, str]]):
        self.fields = fields
        self.frames = frames

    @property
    def anchor_address(self) -> int:
        value = self.fields.get("anchor_address")
        if not value:
            raise SystemExit("the report has no anchor_address (format 1 or newer required)")
        return int(value, 16)


def parse_report(text: str) -> CrashReport:
    fields: dict[str, str] = {}
    frames: list[tuple[int, int, str]] = []
    in_backtrace = False
    for line in text.splitlines():
        if in_backtrace:
            match = FRAME_RE.match(line)
            if match:
                frames.append((int(match.group(1)), int(match.group(2), 16), match.group(3).strip()))
            continue
        if line.strip() == "backtrace:":
            in_backtrace = True
            continue
        match = FIELD_RE.match(line)
        if match:
            fields.setdefault(match.group(1), match.group(2).strip())
    return CrashReport(fields, frames)


def anchor_from_map(map_text: str) -> int:
    """Link-time address (``Rva+Base``) of the anchor in an MSVC linker MAP file."""
    for line in map_text.splitlines():
        if ANCHOR_MANGLED_FRAGMENT not in line and "crash_report::crash_anchor" not in line:
            continue
        for token in line.split()[2:]:
            if re.fullmatch(r"[0-9a-fA-F]{8,16}", token):
                return int(token, 16)
    raise SystemExit("the crash anchor was not found in the MAP file")


def pe_layout(exe: Path) -> tuple[int, list[int]]:
    """ImageBase and section virtual addresses of a PE32+ file (standard library only)."""
    data = exe.read_bytes()
    if data[:2] != b"MZ":
        raise SystemExit(f"{exe} is not a PE file")
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    if data[pe:pe + 4] != b"PE\0\0":
        raise SystemExit(f"{exe} has no PE signature")
    coff = pe + 4
    sections_count = struct.unpack_from("<H", data, coff + 2)[0]
    optional_size = struct.unpack_from("<H", data, coff + 16)[0]
    optional = coff + 20
    if struct.unpack_from("<H", data, optional)[0] != 0x20B:
        raise SystemExit(f"{exe} is not a 64-bit (PE32+) image")
    image_base = struct.unpack_from("<Q", data, optional + 24)[0]
    table = optional + optional_size
    virtual_addresses = [
        struct.unpack_from("<I", data, table + 40 * i + 12)[0] for i in range(sections_count)
    ]
    return image_base, virtual_addresses


def pdb_beside(exe: Path) -> Path:
    for candidate in (exe.with_suffix(".pdb"), exe.with_name(exe.stem.replace("-", "_") + ".pdb")):
        if candidate.is_file():
            return candidate
    raise SystemExit(f"no PDB next to {exe} (expected {exe.with_suffix('.pdb').name})")


def anchor_from_pdb(exe: Path) -> int:
    """Link-time address of the anchor from the PDB beside a PE file (``llvm-pdbutil``)."""
    tool = shutil.which("llvm-pdbutil")
    if not tool:
        raise SystemExit("llvm-pdbutil is required to read the anchor from a PDB (or use --map)")
    output = subprocess.run(
        [tool, "dump", "--symbols", str(pdb_beside(exe))],
        check=True,
        capture_output=True,
        text=True,
    ).stdout.splitlines()
    for index, line in enumerate(output):
        if "PROC32" in line and f"`{ANCHOR_SYMBOL}`" in line:
            for follow in output[index + 1:index + 3]:
                match = re.search(r"addr = ([0-9A-Fa-f]{4}):(\d+)", follow)
                if match:
                    image_base, sections = pe_layout(exe)
                    section = int(match.group(1), 16)
                    return image_base + sections[section - 1] + int(match.group(2))
    raise SystemExit(f"{ANCHOR_SYMBOL} was not found in the PDB")


def anchor_from_nm(symbols: Path) -> int:
    """Link-time address of the anchor in an ELF file (``nm``/``llvm-nm``)."""
    tool = shutil.which("llvm-nm") or shutil.which("nm")
    if not tool:
        raise SystemExit("nm or llvm-nm is required to read the anchor from an ELF file")
    output = subprocess.run(
        [tool, "--defined-only", "-C", str(symbols)],
        check=True,
        capture_output=True,
        text=True,
    ).stdout
    for line in output.splitlines():
        if ANCHOR_SYMBOL in line:
            return int(line.split()[0], 16)
    raise SystemExit(f"{ANCHOR_SYMBOL} was not found in {symbols}")


def link_time_addresses(report: CrashReport, anchor_static: int) -> list[tuple[int, int, int | None, str]]:
    """(index, runtime, link-time lookup address, original text) for every frame.

    Frames after the first hold return addresses; ``- 1`` points into the calling
    instruction, so the line is the call site and not the next statement.

    A frame below the load bias (``runtime < bias``) lies outside this binary (``ntdll.dll``,
    ``kernel32.dll``, ``libc.so.6``, ...): its lookup address is ``None`` and it is shown as
    ``<external>`` instead of passing a negative address to the symbolizer.
    """
    bias = report.anchor_address - anchor_static
    resolved = []
    for index, runtime, text in report.frames:
        static = runtime - bias
        lookup = static - 1 if index > 0 else static
        resolved.append((index, runtime, lookup if lookup >= 0 else None, text))
    return resolved


def format_lookup(lookup: int | None) -> str:
    return "<external>" if lookup is None else f"{lookup:#x}"


def symbolize(symbols: Path, addresses: list[int]) -> list[str]:
    """``function file:line`` (inlined frames joined with `` <- ``) for every address."""
    llvm = shutil.which("llvm-symbolizer")
    if llvm:
        output = subprocess.run(
            [llvm, f"--obj={symbols}", "--demangle", "--inlining", "--"]
            + [hex(a) for a in addresses],
            check=True,
            capture_output=True,
            text=True,
        ).stdout
        blocks = [b for b in output.strip("\n").split("\n\n")]
        results = []
        for block in blocks:
            lines = [l for l in block.splitlines() if l.strip()]
            pairs = [f"{lines[i]} {lines[i + 1]}" for i in range(0, len(lines) - 1, 2)]
            results.append(" <- ".join(pairs) if pairs else "??")
        return results + ["??"] * (len(addresses) - len(results))
    addr2line = shutil.which("addr2line")
    if not addr2line:
        raise SystemExit("llvm-symbolizer or addr2line is required (or use --dry-run)")
    results = []
    for address in addresses:
        output = subprocess.run(
            [addr2line, "-f", "-C", "-i", "-e", str(symbols), "--", hex(address)],
            check=True,
            capture_output=True,
            text=True,
        ).stdout.splitlines()
        pairs = [f"{output[i]} {output[i + 1]}" for i in range(0, len(output) - 1, 2)]
        results.append(" <- ".join(pairs) if pairs else "??")
    return results


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("report", type=Path, help="crash_*.log written by SPLogbook")
    parser.add_argument(
        "--symbols",
        type=Path,
        help="SPLogbook.debug (Linux) or SPLogbook.exe with SPLogbook.pdb beside it (Windows)",
    )
    parser.add_argument("--map", type=Path, help="SPLogbook.map from the Windows symbols artifact")
    parser.add_argument(
        "--anchor-static",
        help="link-time anchor address (hex) if it is already known",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="print link-time addresses only, without an external symbolizer",
    )
    args = parser.parse_args(argv)

    report = parse_report(args.report.read_text(encoding="utf-8", errors="replace"))
    if not report.frames:
        raise SystemExit("the report contains no stack frames with addresses")
    if args.anchor_static:
        anchor_static = int(args.anchor_static, 16)
    elif args.map:
        anchor_static = anchor_from_map(args.map.read_text(encoding="utf-8", errors="replace"))
    elif args.symbols and args.symbols.read_bytes()[:2] == b"MZ":
        anchor_static = anchor_from_pdb(args.symbols)
    elif args.symbols:
        anchor_static = anchor_from_nm(args.symbols)
    else:
        raise SystemExit("give --symbols, --map or --anchor-static")

    print(f"report:  version {report.fields.get('version', '?')}, commit {report.fields.get('commit', '?')}, "
          f"target {report.fields.get('target', '?')}")
    print(f"message: {report.fields.get('message', '?')}")
    print(f"location: {report.fields.get('location', '?')}")
    print(f"anchor:  runtime {report.anchor_address:#x}, link-time {anchor_static:#x}, "
          f"bias {report.anchor_address - anchor_static:#x}")
    frames = link_time_addresses(report, anchor_static)
    if args.dry_run or not args.symbols:
        for index, runtime, lookup, _ in frames:
            print(f"{index:4}: {runtime:#x} -> {format_lookup(lookup)}")
        return 0
    inside = [lookup for _, _, lookup, _ in frames if lookup is not None]
    names = iter(symbolize(args.symbols, inside) if inside else [])
    for index, runtime, lookup, _ in frames:
        name = "<external>" if lookup is None else next(names, "??")
        print(f"{index:4}: {runtime:#x} -> {format_lookup(lookup)}  {name}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
