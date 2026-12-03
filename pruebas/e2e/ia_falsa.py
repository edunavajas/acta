"""Servidor compatible con OpenAI que siempre contesta lo mismo: así la prueba es repetible."""
import json, re, sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

ACTA = {
    "titulo_sugerido": "Prueba automática",
    "resumen": "RESUMEN DE PRUEBA: se revisó el presupuesto.",
    "decisiones": [{"texto": "DECISION DE PRUEBA", "ts_ms": 1000}],
    "tareas": [{"texto": "TAREA DE PRUEBA", "responsable": "Ana", "es_mia": False, "fecha_limite": None, "ts_ms": 2000, "capturas": []}],
    "escaleta": {"temas": [{"titulo": "TEMA DE PRUEBA", "resumen": "r", "inicio_ms": 0, "fin_ms": 60000, "subtemas": [], "capturas": []}]},
    "momentos_clave": [],
}


def contenido(body):
    texto = "\n".join(m["content"] for m in body["messages"] if isinstance(m["content"], str))
    rf = body.get("response_format")
    claves = set(rf["json_schema"]["schema"].get("properties", {})) if rf else set()
    if "segmentos" in claves:
        for m in re.finditer(r"\{", texto):
            try:
                o, _ = json.JSONDecoder().raw_decode(texto[m.start():])
            except ValueError:
                continue
            if isinstance(o, dict) and "segmentos" in o and "terminos" in o:
                return json.dumps({"segmentos": [{"id": s["id"], "texto": s["texto"]} for s in o["segmentos"]]}, ensure_ascii=False)
        return json.dumps({"segmentos": []})
    if "hablantes" in claves:
        et = sorted(set(re.findall(r"Speaker \d+", texto)))
        return json.dumps({"hablantes": [{"etiqueta": e, "nombre": None, "confianza": "baja", "evidencia": ""} for e in et]})
    if "resumen" in claves:
        return json.dumps(ACTA, ensure_ascii=False)
    if "nombre" in claves:
        return json.dumps({"nombre": "Grupo", "descripcion": "d"})
    return "RESPUESTA DE PRUEBA"


class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def _json(self, o):
        b = json.dumps(o).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(b)))
        self.end_headers()
        self.wfile.write(b)

    def do_GET(self):
        self._json({"object": "list", "data": [{"id": "falsa", "object": "model"}]})

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        c = contenido(body)
        open("ia.log", "a").write(json.dumps({"stream": body.get("stream"), "r": c[:60]}) + "\n")
        if body.get("stream"):
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            for d in ({"delta": {"content": c}}, {"delta": {}, "finish_reason": "stop"}):
                self.wfile.write(("data: " + json.dumps({"choices": [{"index": 0, **d}]}) + "\n\n").encode())
            self.wfile.write(b"data: [DONE]\n\n")
        else:
            self._json({"model": "falsa", "choices": [{"message": {"role": "assistant", "content": c}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 1, "completion_tokens": 1}})


ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), H).serve_forever()
