"""Descarga los modelos de voz con el propio sidecar, para que la prueba no espere a la red."""
import json, queue, subprocess, sys, threading, time
p = subprocess.Popen([sys.argv[1]], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, bufsize=1)
q = queue.Queue()
threading.Thread(target=lambda: [q.put(l) for l in p.stdout], daemon=True).start()
mal = 0
for i, (c, a) in enumerate([("hello", {"protocol_version": 1})] + [("models.download", {"name": m}) for m in ("asr", "diarizer", "vad")], 1):
    p.stdin.write(json.dumps({"id": i, "cmd": c, "args": a}) + "\n"); p.stdin.flush()
    fin = time.time() + 900
    while time.time() < fin:
        try:
            o = json.loads(q.get(timeout=5))
        except queue.Empty:
            continue
        if o.get("type") == "response" and o.get("id") == i:
            print(c, a, o.get("ok")); mal += not o.get("ok"); break
p.stdin.close()
sys.exit(mal)
