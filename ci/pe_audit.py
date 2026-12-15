"""Inspect the shipping x64 image, including *delay* import descriptors, without executing it.

A floor check and an API review artifact are not proof of compatibility with a particular OS build.
"""
import json
from pathlib import Path
import struct
import sys

exe = Path(sys.argv[1])
b = exe.read_bytes()

def unpack(fmt, pos):
    return struct.unpack_from("<" + fmt, b, pos)

def integer(pos):
    return unpack("I", pos)[0]

def require(value, message):
    if not value:
        raise SystemExit(message)

pe = integer(0x3C)
require(b[:2] == b"MZ" and b[pe:pe+4] == b"PE\0\0", "Not a PE image")
machine, count = unpack("HH", pe + 4)
opt = pe + 24
require(machine == 0x8664 and unpack("H", opt)[0] == 0x20B, "Not x86_64 PE32+")
subsystem = unpack("HH", opt + 48)
os_version = unpack("HH", opt + 40)
sections = opt + unpack("H", pe + 20)[0]
entries = [unpack("IIII", sections + 40*i + 8) for i in range(count)]

def raw(rva):
    for size, start, disk, ptr in entries:
        if start <= rva < start + min(disk, size or disk):
            return ptr + rva - start
    raise ValueError(f"RVA outside sections: 0x{rva:X}")

def string(rva):
    start = raw(rva)
    return b[start:b.index(b"\0", start)].decode("ascii")

def imports(delay):
    index = 13 if delay else 1
    if integer(opt + 108) <= index:
        return {}
    rva, length = unpack("II", opt + 112 + index*8)
    if not rva:
        return {}
    result = {}
    step = 32 if delay else 20
    for at in range(raw(rva), raw(rva) + length, step):
        desc = unpack("8I" if delay else "5I", at)
        if not any(desc):
            break
        if delay:
            require(desc[0] & 1, "Unsupported delay-load descriptor format")
            dll, thunks = desc[1], desc[4]
        else:
            dll, thunks = desc[3], desc[0] or desc[4]
        symbols = result.setdefault(string(dll).lower(), [])
        cursor = raw(thunks)
        while True:
            value, = unpack("Q", cursor)
            if not value:
                break
            symbols.append(f"#{value & 0xffff}" if value >> 63 else string(value + 2))
            cursor += 8
    return result

normal, delay = imports(False), imports(True)
report = {"image":exe.name, "arch":"x64", "minimumOS":os_version, "subsystem":subsystem,
          "ordinary":normal, "delay":delay, "tested_on_17763":False}
print(json.dumps(report, indent=2, sort_keys=True))
require(normal, "No import directory")
require(max(os_version, subsystem) <= (10, 0), "PE declares OS newer than Windows 10")
for dll, symbols in list(normal.items()) + list(delay.items()):
    require(dll != "icu.dll", "Combined icu.dll is not present in 1809")
    require(not any(s in dll for s in ("webview", "msedge", "webengine", "webkit", "cef.dll")), dll)
    # Optional functions may be resolved at runtime after a capability check, not statically imported.
    recent = set(symbols) & {"GetMachineTypeAttributes",
                              "GetTempPath2W", "GetTempPath2A",
                              "SetThreadSelectedCpuSetMasks",
                              "GetThreadSelectedCpuSetMasks", "GetProcessDefaultCpuSetMasks"}
    require(not recent, f"Review APIs not guaranteed on unpatched build 17763: {dll} {recent}")
