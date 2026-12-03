"""Maneja acta como una persona: graba una reunión sintética y comprueba el resultado."""
import glob, json, os, re, shutil, sqlite3, subprocess, sys, time
APP, AX, VUELTA = sys.argv[1], sys.argv[2], sys.argv[3]
DATOS = os.path.expanduser("~/Library/Application Support/acta")  # la carpeta de verdad: máquina desechable
assert os.environ.get("GITHUB_ACTIONS") == "true", "esta prueba borra los datos de acta: solo en GitHub Actions"
DB = f"{DATOS}/acta.db"
MODELOS = os.path.expanduser("~/Library/Application Support/acta/models")
fallos, avisos, n = [], [], 0


def paso(ok, que, extra="", duro=True):
    print(("✅ " if ok else ("❌ " if duro else "⚠️ ")) + que + (f" — {extra}" if extra else ""), flush=True)
    if not ok:
        (fallos if duro else avisos).append(que)
    return ok


def foto(nombre):
    global n
    n += 1
    subprocess.run(["screencapture", "-x", f"foto-{VUELTA}-{n:02d}-{nombre}.png"])


def sql(q, *a):
    c = sqlite3.connect(f"file:{DB}?mode=ro", uri=True, timeout=10)
    try:
        return c.execute(q, a).fetchall()
    finally:
        c.close()


def pid():
    r = subprocess.run(["pgrep", "-f", f"{APP}/Contents/MacOS/acta-desktop"], capture_output=True, text=True).stdout.split()
    return r[0] if r else None


def dump():
    return subprocess.run([AX, "dump", pid()], capture_output=True, text=True).stdout


def pulsa(t, seg=15):
    fin = time.time() + seg
    while True:
        r = subprocess.run([AX, "press", pid(), t], capture_output=True, text=True)
        if r.returncode == 0 or time.time() > fin:
            return r.returncode == 0
        time.sleep(1)


def espera(f, seg, cada=1.0):
    fin = time.time() + seg
    while time.time() < fin:
        try:
            v = f()
        except Exception:
            v = None
        if v:
            return v
        time.sleep(cada)
    return None


def abre():
    subprocess.run(["open", "-n", "-a", APP], check=True)
    return espera(pid, 20)


def cierra():
    # Como una persona: ⌘Q. Y después no puede haber un informe de fallo nuevo.
    antes = caidas()
    p = pid()
    t0 = time.time()
    r = subprocess.run([AX, "quit", p], capture_output=True, text=True)
    if not paso(bool(espera(lambda: pid() is None, 20)), "la app se cierra", f"{time.time() - t0:.1f} s {(r.stdout + r.stderr).strip()}"):
        foto("no-se-cierra")
        subprocess.run(["sudo", "sample", p, "3", "-file", f"muestra-{VUELTA}-{int(time.time())}.txt"], capture_output=True)
        print(dump()[:1500])
        subprocess.run(["kill", p])
        espera(lambda: pid() is None, 15)
    time.sleep(6)
    paso(caidas() == antes, "se cierra sin fallar", str(caidas() - antes))


def caidas():
    d = os.path.expanduser("~/Library/Logs/DiagnosticReports")
    return {f for pat in ("acta*", "Acta*") for f in glob.glob(f"{d}/**/{pat}", recursive=True)}


# 1. Primer arranque: crea la base de datos; luego, ajustes fijos.
os.makedirs(DATOS, exist_ok=True)
for f in os.listdir(DATOS):  # todo menos los modelos ya descargados
    if f != "models":
        q = f"{DATOS}/{f}"
        shutil.rmtree(q) if os.path.isdir(q) else os.remove(q)
CAIDAS0 = caidas()
paso(bool(abre()), "la app arranca")
paso(bool(espera(lambda: sql("pragma user_version")[0][0] == 8, 30)), "crea la base de datos")
cierra()
ajustes = {
    "user": {"displayName": "Edu Prueba", "aliases": []},
    "onboarding": {"completed": True},
    "updates": {"check": False},
    "detection": {"enabled": False},
    "titles": {"calendar": False},
    "transcription": {"language": "es"},
    "screen": {"enabled": True},
    "llm": {
        "providers": [{"id": "falsa", "label": "IA de prueba", "enabled": True, "timeoutS": 60, "kind": {"type": "openAiCompatible", "baseUrl": "http://127.0.0.1:18080/v1", "model": "falsa", "apiKey": None}}],
        "minutesProvider": "falsa", "chatProvider": "falsa", "namingProvider": "falsa",
    },
}
c = sqlite3.connect(DB)
c.execute("insert into settings(key,value) values('app',?) on conflict(key) do update set value=excluded.value", (json.dumps(ajustes),))
c.commit(); c.close()

# 2. Abrir y ver la pantalla principal.
paso(bool(abre()), "la app vuelve a arrancar")
paso(bool(espera(lambda: "Grabar ahora" in dump(), 40)), "se ve la pantalla principal")
foto("inicio")

# 3. Grabar mientras «hablan los demás».
paso(pulsa("Grabar ahora"), "se pulsa «Grabar ahora»")
mid = espera(lambda: sql("select id from meetings")[0][0], 25)
if not paso(bool(mid), "empieza la reunión"):
    foto("sin-grabar"); print(dump()[-1500:])
time.sleep(4)
voz = subprocess.Popen(["afplay", "voz/reunion.wav"])
paso(pulsa("En directo"), "se abre «En directo»")
paso(bool(espera(lambda: "presupuesto" in dump().lower(), 45)), "el directo transcribe a los demás")
foto("directo")
hab = espera(lambda: re.search(r"Hablante \d", dump()), 50)
paso(bool(hab), "el directo dice quién habla", hab.group(0) if hab else "", duro=False)
foto("hablantes")
d = dump()
paso("Nota para mí" in d, "la nota está en el directo")
r = subprocess.run([AX, "type", pid(), "Algo que quieras recordar", "Nota automática"], capture_output=True, text=True)
nota = espera(lambda: (sql("select user_note from meetings where id=?", mid)[0][0] or "").startswith("Nota auto"), 15)
paso(bool(nota), "la nota se guarda durante la reunión", r.stdout.strip(), duro=False)
voz.wait()
time.sleep(5)
foto("antes-de-parar")
paso(pulsa("Parar grabación") or pulsa("Parar"), "se para la grabación")
fin = espera(lambda: sql("select status,error from meetings where id=? and status in ('ready','failed')", mid), 600, 2)
paso(bool(fin) and fin[0][0] == "ready", "la reunión se procesa entera", str(fin))
foto("procesada")

# 4. Resultado.
u = [x[0] for x in sql("select text from utterances where meeting_id=? order by idx", mid)] if fin else []
txt = " ".join(u).lower()
print("TRANSCRIPCIÓN:", " | ".join(u))
claves = ["presupuesto", "plazos", "desarrollo", "jueves", "factura", "campaña", "proveedor", "contratos", "vacaciones", "calendario", "lunes"]
ok = [k for k in claves if k in txt]
paso(len(ok) >= 9, "transcribe bien", f"{len(ok)} de {len(claves)}: faltan {[k for k in claves if k not in ok]}")
ing = re.findall(r"\b(yeah|okay|uh|the|that|with|and)\b", txt)
paso(not ing, "sin palabras en inglés", str(ing))
hs = sql("select label,display_name,is_me from speakers where meeting_id=?", mid)
paso(sum(1 for h in hs if not h[2]) == 2, "separa a las dos personas", str(hs), duro=False)
paso(not any(h[2] for h in hs), "no inventa a «Yo» con el micro en silencio", duro=False)
m = sql("select summary_md from minutes where meeting_id=?", mid)
paso(bool(m) and "RESUMEN DE PRUEBA" in m[0][0], "el acta queda escrita")
ncap = sql("select count(*) from captures where meeting_id=?", mid)[0][0]
paso(ncap <= 8, "pocas capturas con la pantalla casi quieta", str(ncap))
dur = sql("select duration_ms from meetings where id=?", mid)[0][0]
wavs = {os.path.basename(f): os.path.getsize(f) for f in glob.glob(f"{DATOS}/meetings/{mid}/**/*.wav", recursive=True)}
paso("mix.wav" in wavs and all(v > 44 for v in wavs.values()), "guarda el audio", f"{round(dur/1000)} s {wavs}")
paso(not glob.glob(f"{DATOS}/meetings/{mid}/**/*.tmp", recursive=True) and not glob.glob(f"{DATOS}/meetings/{mid}/live/diar*"), "no deja ficheros temporales")

shutil.copytree(f"{DATOS}/meetings/{mid}", f"reunion-{VUELTA}", dirs_exist_ok=True)

# 5. La ficha: pestañas, chat, descargar, borrar.
pulsa("Reuniones")
time.sleep(2)
tit = sql("select title from meetings where id=?", mid)[0][0]
paso(pulsa(tit, 20), "se abre la reunión", tit)
paso(bool(espera(lambda: "RESUMEN DE PRUEBA" in dump(), 20)), "se ve el resumen")
foto("resumen")
paso("TAREA DE PRUEBA" in dump(), "se ven las tareas")
paso(pulsa("Transcript") and bool(espera(lambda: "presupuesto" in dump().lower(), 10)), "se ve la transcripción")
foto("transcripcion")
paso(pulsa("Capturas"), "se abre Capturas"); time.sleep(2); foto("capturas")
paso(pulsa("Descargar") and pulsa("Transcripción (.txt)"), "se descarga la transcripción")
desc = espera(lambda: glob.glob(os.path.expanduser("~/Downloads/*transcripci*n*.txt")), 10)
paso(bool(desc) and "presupuesto" in open(desc[0]).read().lower(), "el fichero descargado tiene el texto", str(desc))
for f in desc or []:
    os.remove(f)
p = pid(); subprocess.run(["osascript", "-e", f'tell application "System Events" to set frontmost of (first process whose unix id is {p}) to true'], capture_output=True)
paso(pulsa("Chat") and pulsa("¿Qué se decidió?"), "se pregunta en el chat")
paso(bool(espera(lambda: "RESPUESTA DE PRUEBA" in dump(), 25)), "el chat contesta")
foto("chat")
paso(pulsa("Chat nuevo") and bool(espera(lambda: "RESPUESTA DE PRUEBA" not in dump(), 8)), "«Chat nuevo» deja la pantalla limpia")
paso(pulsa("Anteriores") and bool(espera(lambda: "¿Qué se decidió?" in dump(), 8)), "se ven los chats anteriores")
foto("chat-nuevo")
pulsa("Ajustes"); time.sleep(2)
foto("ajustes")
paso(pulsa("Proveedores de IA") and bool(espera(lambda: "Si falla, probar con otro proveedor" in dump(), 8)), "Ajustes › Proveedores"); foto("proveedores")
paso(pulsa("Modelos") and bool(espera(lambda: "Parakeet TDT 0.6B v3" in dump(), 8)), "se ve qué modelo transcribe"); foto("modelos")
pulsa("Reuniones"); time.sleep(1); pulsa(tit, 10)
paso(pulsa("Eliminar reunión") and bool(espera(lambda: "No se puede deshacer" in dump(), 8)), "pide confirmación para borrar")
r = subprocess.run([AX, "press", pid(), "Eliminar reunión"], capture_output=True)
for _ in range(3):
    if espera(lambda: not sql("select 1 from meetings where id=?", mid), 6):
        break
    subprocess.run([AX, "dump", pid()], capture_output=True); pulsa("Eliminar reunión", 3)
paso(not sql("select 1 from meetings where id=?", mid) and not os.path.exists(f"{DATOS}/meetings/{mid}"), "la reunión se borra del todo", duro=False)

# 6. Salir en mitad de una grabación: no se puede perder.
pulsa("Reuniones"); time.sleep(1)
previas = {x[0] for x in sql("select id from meetings")}
paso(pulsa("Grabar ahora"), "se graba otra vez")
m2 = espera(lambda: [x[0] for x in sql("select id from meetings") if x[0] not in previas][0], 25)
time.sleep(4)
voz = subprocess.Popen(["afplay", "voz/reunion.wav"])
time.sleep(18)
cierra()
voz.kill()
paso(bool(abre()), "se vuelve a abrir")
est = espera(lambda: sql("select status,error from meetings where id=? and status in ('ready','failed')", m2), 400, 2)
t2 = " ".join(x[0] for x in sql("select text from utterances where meeting_id=? order by idx", m2)).lower() if m2 else ""
paso(bool(est) and est[0][0] == "ready" and "presupuesto" in t2, "al volver, la grabación está entera", f"{est} «{t2[:90]}»")
foto("recuperada")

# 7. Cierre limpio.
cierra()
time.sleep(3)
paso(not subprocess.run(["pgrep", "-f", f"{APP}/Contents/MacOS/acta-mac"], capture_output=True).stdout, "no deja procesos sueltos")
log = "".join(open(f, errors="replace").read() for f in glob.glob(f"{DATOS}/logs/acta.log*"))
err = [l for l in log.splitlines() if " ERROR " in l or "panicked" in l]
paso(not err, "sin errores en el registro", " // ".join(err[:4])[:400])
for l in log.splitlines():
    if " WARN " in l:
        print("   aviso del registro:", re.sub(r"^\S+\s+", "", l)[:200])
shutil.copytree(f"{DATOS}/logs", f"logs-{VUELTA}", dirs_exist_ok=True)
paso(caidas() == CAIDAS0, "ningún cierre inesperado en toda la prueba", str(caidas() - CAIDAS0))
print(json.dumps({"vuelta": VUELTA, "fallos": fallos, "avisos": avisos}, ensure_ascii=False))
sys.exit(1 if fallos else 0)
