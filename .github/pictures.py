import base64, glob, os, re, struct, zlib
for f in sorted(glob.glob("shots/*.raw")):
    n = os.path.basename(f)
    w, h = map(int, re.search(r"-(\d+)x(\d+)\.raw$", n).groups())
    d = open(f, "rb").read()
    px = bytearray(len(d) // 4 * 3)
    px[0::3], px[1::3], px[2::3] = d[2::4], d[1::4], d[0::4]
    rows = b"".join(b"\0" + bytes(px[y * w * 3:(y + 1) * w * 3]) for y in range(h))
    c = lambda t, b: struct.pack(">I", len(b)) + t + b + struct.pack(">I", zlib.crc32(t + b))
    png = b"\x89PNG\r\n\x1a\n" + c(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + c(b"IDAT", zlib.compress(rows, 9)) + c(b"IEND", b"")
    print("PNG", n[:-4], base64.b64encode(png).decode())
