#!/usr/bin/env python3
"""Prepare a Linux ELF by remapping verified, read-only ONNX source diagnostics.

The input is never modified. Paths outside the pinned upstream prefix are not
rewritten; the publication guard must still scan the resulting package.
"""
import argparse
from pathlib import Path
import re
import runpy
import struct

SOURCE = b'/home/' + b'runner/work/ort-artifacts/ort-artifacts/onnxruntime/'
DESTINATION = b'/build/agent/work/ort-artifacts/ort-artifacts/onnxruntime/'
SOURCE_SUFFIX = re.compile(rb'[A-Za-z0-9_./+\-]+\.(?:c|cc|cpp|h|hpp|inc|rs)')


def readonly_sections(data):
    if len(data) < 64 or data[:6] != b'\x7fELF\x02\x01':
        raise ValueError('Expected a 64-bit little-endian ELF executable')
    offset = struct.unpack_from('<Q', data, 40)[0]
    entry_size, count = struct.unpack_from('<HH', data, 58)
    if entry_size < 64 or not count or offset + count * entry_size > len(data):
        raise ValueError('Invalid ELF section table')
    sections = []
    for i in range(count):
        _, kind, flags, _, start, size, _, _, _, _ = struct.unpack_from('<IIQQQQIIQQ', data, offset + i * entry_size)
        # PROGBITS, allocated, not writable and not executable.
        if kind == 1 and flags & 2 and not flags & (1 | 4) and start + size <= len(data):
            sections.append((start, start + size))
    phoff = struct.unpack_from('<Q', data, 32)[0]
    phsize, phcount = struct.unpack_from('<HH', data, 54)
    if phsize < 56 or not phcount or phoff + phcount * phsize > len(data):
        raise ValueError('Invalid ELF program header table')
    safe, unsafe = [], []
    for i in range(phcount):
        kind, flags, start, _, _, size, _, _ = struct.unpack_from('<IIQQQQQQ', data, phoff + i * phsize)
        if kind != 1:
            continue
        if start + size > len(data):
            raise ValueError('Invalid ELF load segment')
        if flags & 4 and not flags & 3:
            safe.append((start, start + size))
        if flags & 3:
            unsafe.append((start, start + size))
    return sections, safe, unsafe


def validate_diagnostics(original):
    ranges, safe_loads, unsafe_loads = readonly_sections(original)
    if len(SOURCE) != len(DESTINATION):
        raise ValueError('Native mapping must preserve binary size')
    offsets = [match.start() for match in re.finditer(re.escape(SOURCE), original)]
    for start in offsets:
        end = original.find(b'\0', start + len(SOURCE), min(len(original), start + 1024))
        if end < 0 or not SOURCE_SUFFIX.fullmatch(original[start + len(SOURCE):end]):
            raise ValueError('Native prefix is not a terminated source filename')
        in_section = any(lo <= start and end < hi for lo, hi in ranges)
        in_safe_load = any(lo <= start and end < hi for lo, hi in safe_loads)
        overlaps_unsafe = any(start < hi and end >= lo for lo, hi in unsafe_loads)
        if not in_section or not in_safe_load or overlaps_unsafe:
            raise ValueError('Native path is outside exclusively read-only ELF data')
    return len(offsets)


def prepare(binary, output, network_only=False):
    original = binary.read_bytes()
    count = validate_diagnostics(original)
    prepared = original.replace(SOURCE, DESTINATION)
    guard = runpy.run_path(str(Path(__file__).with_name('check-publication.py')))
    if next(guard['user_path_violations'](prepared), None) is not None:
        raise ValueError('Other user profile paths remain in the prepared executable')
    if next(guard['violations'](prepared, guard['private_markers'](network_only)), None) is not None:
        raise ValueError('Private markers or network details remain in the prepared executable')
    with output.open('xb') as stream:
        stream.write(prepared)
    output.chmod(binary.stat().st_mode & 0o777)
    return count


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    parser.add_argument('--network-only', action='store_true')
    args = parser.parse_args()
    print(f'Prepared ELF: {prepare(args.binary, args.output, args.network_only)} native paths remapped')
