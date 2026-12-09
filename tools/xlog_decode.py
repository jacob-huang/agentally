#!/usr/bin/env python3
"""Decode Tencent mars .xlog files (as written by Ulanzi Studio) to text.

Handles the unencrypted block types: 0x08 (plain) and 0x09 (raw deflate),
plus legacy 0x03/0x04/0x05/0x06/0x07 when their crypt key field is zero.
zstd blocks (0x0A-0x0D) are reported and skipped (no stdlib zstd).

    xlog_decode.py FILE.xlog [--grep REGEX] > out.txt
"""
import re, struct, sys, zlib

PLAIN = {0x03, 0x06, 0x08}
DEFLATE = {0x05, 0x07, 0x09}
CHUNKED = {0x04}          # [u16 len][deflate] ... (old async format)
ZSTD = {0x0A, 0x0B, 0x0C, 0x0D}
KEY_LEN = {0x03: 4, 0x04: 4, 0x05: 4}  # everything newer: 64


def blocks(buf):
    i, n = 0, len(buf)
    while i < n:
        magic = buf[i]
        if magic not in PLAIN | DEFLATE | CHUNKED | ZSTD:
            i += 1
            continue
        klen = KEY_LEN.get(magic, 64)
        hlen = 1 + 2 + 1 + 1 + 4 + klen
        if i + hlen > n:
            break
        (length,) = struct.unpack_from("<I", buf, i + 5)
        end = i + hlen + length
        if length == 0 or end >= n + 1 or (end < n and buf[end] != 0x00):
            i += 1  # not a real header; resync
            continue
        yield magic, buf[i + hlen:end]
        i = end + 1


def decode(magic, data):
    if magic in PLAIN:
        return data
    if magic in DEFLATE:
        d = zlib.decompressobj(-zlib.MAX_WBITS)
        try:
            return d.decompress(data) + d.flush()
        except zlib.error:
            return b""
    if magic in CHUNKED:
        out, j = b"", 0
        d = zlib.decompressobj(-zlib.MAX_WBITS)
        while j + 2 <= len(data):
            (ln,) = struct.unpack_from("<H", data, j)
            try:
                out += d.decompress(data[j + 2:j + 2 + ln])
            except zlib.error:
                break
            j += 2 + ln
        return out
    return b"[zstd block skipped]\n"


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    pat = None
    if "--grep" in sys.argv:
        pat = re.compile(sys.argv[sys.argv.index("--grep") + 1])
    buf = open(sys.argv[1], "rb").read()
    out = sys.stdout
    for magic, data in blocks(buf):
        text = decode(magic, data).decode("utf-8", "replace")
        if pat:
            for line in text.splitlines():
                if pat.search(line):
                    out.write(line + "\n")
        else:
            out.write(text)


if __name__ == "__main__":
    main()
