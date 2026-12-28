import http.server, math, struct, sys, wave, os, functools
d = sys.argv[1]; os.makedirs(d, exist_ok=True)
with wave.open(os.path.join(d, "a.wav"), "wb") as w:
    w.setnchannels(1); w.setsampwidth(2); w.setframerate(22050)
    w.writeframes(b"".join(struct.pack("<h", int(6000 * math.sin(i * 0.06))) for i in range(22050 * 60)))
for n in ("zen", "fox"):
    open(os.path.join(d, n + ".html"), "w", encoding="utf-8").write(f"""<!doctype html><title>Evening {n} | YouTube Music</title><h1>{n}</h1><audio id=a src=a.wav loop autoplay controls></audio>
<script>navigator.mediaSession.metadata=new MediaMetadata({{title:'Evening {n}',artist:'The Lanterns'}});a.play().catch(e=>document.title='blocked '+e)</script>""")
open(os.path.join(d, "other.html"), "w").write("<!doctype html><title>Something else</title>")
http.server.ThreadingHTTPServer(("127.0.0.1", 8000), functools.partial(http.server.SimpleHTTPRequestHandler, directory=d)).serve_forever()
