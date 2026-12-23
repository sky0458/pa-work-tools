"""Compare small, synthetic PNGs from the isolated native Notes qualification."""
import pathlib
import struct
import sys
import zlib


def verify(path, expected_w, expected_h, samples):
    b = pathlib.Path(path).read_bytes()
    assert b.startswith(b"\x89PNG\r\n\x1a\n")
    i, payload, channels = 8, bytearray(), 0
    while i + 12 <= len(b):
        size, tag = struct.unpack_from(">I4s", b, i)
        data = b[i + 8:i + 8 + size]
        assert zlib.crc32(tag + data) == struct.unpack_from(">I", b, i + 8 + size)[0]
        i += 12 + size
        if tag == b"IHDR":
            w, h, bits, colour, method, filtered, interlace = struct.unpack(">IIBBBBB", data)
            assert (w, h, bits, method, filtered, interlace) == (expected_w, expected_h, 8, 0, 0, 0)
            channels = {2: 3, 6: 4}[colour]
        elif tag == b"IDAT":
            payload.extend(data)
        elif tag == b"IEND":
            break
    stride = expected_w * channels
    packed = zlib.decompress(payload)
    assert len(packed) == expected_h * (stride + 1)
    prev = bytearray(stride)
    for y in range(expected_h):
        offset = y * (stride + 1)
        mode = packed[offset]
        row = bytearray(packed[offset + 1:offset + 1 + stride])
        for x in range(stride):
            a = row[x - channels] if x >= channels else 0
            above = prev[x]
            c = prev[x - channels] if x >= channels else 0
            if mode == 0:
                break
            if mode == 1:
                prediction = a
            elif mode == 2:
                prediction = above
            elif mode == 3:
                prediction = (a + above) // 2
            else:
                assert mode == 4
                p = a + above - c
                prediction = min((a, above, c), key=lambda v: abs(p - v))
            row[x] = (row[x] + prediction) & 255
        for sx, sy, *expected in samples:
            if y == sy:
                actual = list(row[sx * channels:(sx + 1) * channels])
                if channels == 3:
                    actual.append(255)
                assert actual == expected, (sx, sy, expected, actual)
        prev = row


if __name__ == "__main__":
    args = list(map(int, sys.argv[2:]))
    assert (len(args) - 2) % 6 == 0
    verify(sys.argv[1], *args[:2], [args[i:i + 6] for i in range(2, len(args), 6)])
