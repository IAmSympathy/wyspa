import sys, glob, zlib, struct, base64, re, os
for f in sorted(glob.glob(os.path.join(sys.argv[1], "*.raw"))):
    w, h = map(int, re.search(r"-(\d+)x(\d+)\.raw$", f).groups())
    px = open(f, "rb").read(); rows = []
    for y in range(h):
        r = bytearray()
        for i in range(y * w * 4, (y + 1) * w * 4, 4):
            b, g, rr, a = px[i:i + 4]; k = 255 - a
            r += bytes((min(255, rr + 0x26 * k // 255), min(255, g + 0x2A * k // 255), min(255, b + 0x2E * k // 255)))
        rows.append(b"\0" + bytes(r))
    c = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    png = b"\x89PNG\r\n\x1a\n" + c(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + c(b"IDAT", zlib.compress(b"".join(rows), 9)) + c(b"IEND", b"")
    s = base64.b64encode(png).decode()
    print("PNG", os.path.basename(f)[:-4], len(s))
    for i in range(0, len(s), 4000): print("B64 " + s[i:i + 4000])
