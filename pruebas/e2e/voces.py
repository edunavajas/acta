"""Reunión sintética: dos voces españolas distintas que se turnan."""
import os, subprocess, sys, wave
d = sys.argv[1]
os.makedirs(d, exist_ok=True)
A, B = "Mónica", "Eddy (Spanish (Spain))"
GUION = [
    (A, "Buenos días a todos. Hoy vamos a revisar el presupuesto del trimestre y los plazos de entrega del proyecto."),
    (B, "Perfecto. Por mi parte, el equipo de desarrollo ya ha terminado la aplicación y la publicamos el jueves por la mañana."),
    (A, "Muy bien. Entonces el cliente tendrá la factura antes del viernes y cerramos la campaña de noviembre."),
    (B, "De acuerdo. Yo me encargo de llamar al proveedor y de preparar los contratos para la semana que viene."),
    (A, "Genial. También tenemos que hablar de las vacaciones de Navidad y de quién se queda de guardia."),
    (B, "Sí, lo he apuntado en el calendario. Lo vemos con calma en la próxima reunión del lunes."),
]
out = wave.open(f"{d}/reunion.wav", "wb")
out.setnchannels(1); out.setsampwidth(2); out.setframerate(48000)
for i, (v, t) in enumerate(GUION):
    subprocess.run(["say", "-v", v, "-o", f"{d}/{i}.aiff", t], check=True)
    subprocess.run(["afconvert", "-f", "WAVE", "-d", "LEI16@48000", "-c", "1", f"{d}/{i}.aiff", f"{d}/{i}.wav"], check=True)
    w = wave.open(f"{d}/{i}.wav")
    out.writeframes(w.readframes(w.getnframes()))
    out.writeframes(b"\0\0" * 48000)
out.close()
w = wave.open(f"{d}/reunion.wav")
print("segundos", round(w.getnframes() / 48000, 1))
