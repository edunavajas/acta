// Prueba de principio a fin con la app INSTALADA: detecta una reunión simulada
// en Chrome, graba micrófono y sistema, transcribe en local, separa voces y
// guarda capturas. Compara el texto obtenido con el esperado.
//
// node scripts/e2e/e2e.mjs <ejecutable de acta> <carpeta con los WAV> <carpeta de salida>
import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { open, until } from "./webview.mjs";

const [binary, sounds, out] = process.argv.slice(2).map((p) => path.resolve(p));
const here = import.meta.dirname;
const isWindows = process.platform === "win32";
const expected = JSON.parse(fs.readFileSync(path.join(sounds, "esperado.json"), "utf8"));
const temp = fs.mkdtempSync(path.join(os.tmpdir(), "acta-e2e-"));
const data = path.join(temp, "datos");
fs.mkdirSync(data);
fs.mkdirSync(out, { recursive: true });
const log = fs.openSync(path.join(out, "app.log"), "w");
const children = [];
const say = (m) => console.log(`[${new Date().toISOString().slice(11, 19)}] ${m}`);

// ------------------------------------------------ comparación de textos
const words = (s) => s.toLowerCase().split(/[^\p{L}\p{N}]+/u).filter(Boolean);
/** Tasa de error por palabra: distancia de edición / palabras esperadas. */
function wer(want, got) {
  const [e, g] = [words(want), words(got)];
  let row = g.map((_, i) => i + 1);
  row.unshift(0);
  e.forEach((a, i) => {
    const next = [i + 1];
    g.forEach((b, j) => next.push(Math.min(row[j] + (a === b ? 0 : 1), row[j + 1] + 1, next[j] + 1)));
    row = next;
  });
  return row[g.length] / e.length;
}

// ------------------------------------------------ la reunión simulada
let phase = "espera";
const reports = [];
const files = {
  "/reunion.html": [path.join(here, "reunion.html"), "text/html"],
  "/microfono.html": [path.join(here, "microfono.html"), "text/html"],
  "/mic.wav": [path.join(sounds, "mic.wav"), "audio/wav"],
  "/system.wav": [path.join(sounds, "system.wav"), "audio/wav"],
};
const server = http.createServer((req, res) => {
  const { pathname } = new URL(req.url, "http://x");
  if (pathname === "/fase") return res.end(phase);
  if (pathname === "/informe") {
    let body = "";
    req.on("data", (d) => (body += d));
    req.on("end", () => {
      say(`navegador: ${body}`);
      reports.push(body);
      res.end();
    });
    return;
  }
  const file = files[pathname];
  if (!file) return res.writeHead(404).end();
  const bytes = fs.readFileSync(file[0]);
  res.writeHead(200, { "content-type": file[1], "content-length": bytes.length }).end(bytes);
});
await new Promise((ok) => server.listen(0, "127.0.0.1", ok));
const base = `http://127.0.0.1:${server.address().port}`;

const programs = (name) => [process.env.ProgramFiles, process.env["ProgramFiles(x86)"]].map((d) => path.join(d ?? "", name)).find((p) => fs.existsSync(p));
const chrome = isWindows ? programs("Google/Chrome/Application/chrome.exe") : "google-chrome";
const edge = isWindows ? programs("Microsoft/Edge/Application/msedge.exe") : null;
function browser(exe, name, url) {
  const child = spawn(
    exe,
    [
      `--user-data-dir=${path.join(temp, name)}`,
      "--no-first-run",
      "--no-default-browser-check",
      "--no-sandbox",
      "--disable-search-engine-choice-screen",
      "--autoplay-policy=no-user-gesture-required",
      "--use-fake-ui-for-media-stream",
      "--disable-features=CalculateNativeWinOcclusion",
      "--disable-backgrounding-occluded-windows",
      "--window-size=1200,760",
      "--window-position=20,20",
      url,
    ],
    { stdio: "ignore" },
  );
  children.push(child);
}
const heard = (text) => {
  const failure = reports.find((r) => r.startsWith("fallo"));
  if (failure) throw new Error(failure);
  return reports.some((r) => r.startsWith(text));
};

// ------------------------------------------------ la prueba
const checks = [];
const check = (ok, what) => {
  checks.push([ok, what]);
  say(`${ok ? "✔" : "✘"} ${what}`);
};
let app;
let failed = true;
try {
  say(`acta: ${binary}`);
  app = await open(binary, { ...process.env, ACTA_DATA_DIR: data }, log);
  const invoke = (command, args) => app.invoke(command, args);
  const info = await until("los comandos de acta", 60, () => invoke("app_info"));
  say(`acta ${info.version}, sistema ${info.macosVersion}, componente de captura ${info.sidecarVersion}`);
  await until("el componente de captura", 60, async () => (await invoke("app_info")).sidecarVersion);

  const settings = await invoke("settings_get");
  settings.screen.enabled = true;
  settings.transcription.language = "es";
  settings.onboarding.completed = true;
  await invoke("settings_update", { settings });

  if (isWindows) {
    const entry = () => spawnSync("reg", ["query", String.raw`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, "/v", "acta"], { encoding: "utf8" }).stdout;
    check((await invoke("launch_at_login_get")) === false, "recién instalada, acta no se abre sola al iniciar sesión");
    check((await invoke("launch_at_login_set", { enabled: true })) === true, "se puede activar «Abrir acta al iniciar sesión»");
    check(entry().includes(`"${binary}" --al-iniciar-sesion`), `Windows la abrirá al iniciar sesión: ${entry().trim().split("\n").pop()}`);
    check((await invoke("launch_at_login_set", { enabled: false })) === false && !entry().includes(binary), "y se puede quitar");
  }

  for (const p of await invoke("permissions_status")) say(`permiso ${p.kind}: ${p.status}`);
  const inputs = await invoke("audio_inputs_list");
  say(`micrófonos: ${inputs.map((i) => `${i.name}${i.isDefault ? " (predeterminado)" : ""}`).join(", ")}`);
  check(inputs.length > 0, "la app ve al menos un micrófono");
  const apps = await invoke("apps_list");
  say(`apps instaladas: ${apps.length}`);
  check(apps.length > 0, "la app encuentra las apps instaladas");

  for (const m of (await invoke("models_status")).filter((m) => !m.downloaded)) {
    say(`descargando el modelo ${m.name}…`);
    await invoke("models_download", { name: m.name });
  }
  await until("los modelos de voz", 1200, async () => (await invoke("models_status")).every((m) => m.downloaded), 3000);
  say("modelos de voz listos");

  // Detección: Chrome abre el micrófono en una pestaña titulada como Meet.
  browser(chrome, "chrome", `${base}/reunion.html`);
  if (isWindows) browser(edge, "edge", `${base}/microfono.html?salida=${encodeURIComponent("VB-Audio Virtual Cable")}`);
  await until("el micrófono del navegador", 90, () => heard("micrófono abierto"));
  if (isWindows) await until("la voz del micrófono", 90, () => heard("voz lista"));
  const detected = await until("la detección de la reunión", 60, async () => {
    const { state } = await invoke("session_get_state");
    return state.state === "detected" && state;
  });
  say(`reunión detectada: ${detected.app.name} · ${detected.app.title} · ${detected.app.platform}`);
  check(detected.app.platform === "meet", "acta detecta la reunión y pregunta");
  await invoke("prompt_answer", { promptId: detected.prompt.id, answer: "accept" });
  const recording = await until("la grabación", 30, async () => {
    const { state } = await invoke("session_get_state");
    return state.state === "recording" && state;
  });
  await sleep(2500);

  phase = "hablar";
  if (!isWindows) children.push(spawn("paplay", ["--device=micro", path.join(sounds, "mic.wav")], { stdio: ["ignore", log, log] }));
  await sleep((expected.segundos / 2) * 1000);
  const manual = await invoke("capture_manual");
  check(manual?.width > 200, `captura a mano: ${manual?.width}×${manual?.height}`);
  await sleep((expected.segundos / 2) * 1000 + 3000);
  const during = await invoke("session_get_state");
  for (const w of during.warnings) say(`aviso: ${w.message}`);
  const live = await invoke("live_transcript_get", { sessionId: recording.meetingId });
  const heardLive = live.segments.map((x) => x.text).join(" ");
  say(`en directo: ${heardLive}`);
  check(words(heardLive).length > 20, `transcripción en directo: ${words(heardLive).length} palabras`);
  await invoke("session_stop");
  say("grabación parada; procesando…");

  const id = recording.meetingId;
  const detail = await until(
    "la transcripción",
    900,
    async () => {
      const d = await invoke("meeting_get", { id });
      return ["ready", "failed"].includes(d.meeting.status) && d;
    },
    2000,
  );
  say(`reunión «${detail.meeting.title}»: ${detail.meeting.status}${detail.meeting.error ? ` (${detail.meeting.error})` : ""}`);

  // ---------------------------------------------- resultados
  const { speakers, utterances } = detail.transcript;
  const name = (u) => speakers.find((s) => s.id === u.speakerId)?.displayName ?? speakers.find((s) => s.id === u.speakerId)?.label;
  console.log("\nTranscripción:");
  for (const u of utterances) console.log(`  [${u.track}] ${name(u)}: ${u.text}`);
  for (const [track, label] of [["mic", "Micrófono"], ["system", "Sistema"]]) {
    const got = utterances.filter((u) => u.track === track).map((u) => u.text).join(" ");
    const error = wer(expected[track], got);
    console.log(`\n${label}\n  esperado: ${expected[track]}\n  obtenido: ${got}\n  error por palabra: ${(error * 100).toFixed(1)} %`);
    check(error <= 0.2, `${label}: error por palabra ≤ 20 %`);
  }
  const voices = new Set(utterances.filter((u) => u.track === "system").map((u) => u.speakerId)).size;
  check(voices === expected.voces, `voces separadas en la pista del sistema: ${voices} (esperadas ${expected.voces})`);

  const folder = fs.readdirSync(data, { recursive: true }).map((f) => path.join(data, f));
  let saved = 0;
  for (const c of detail.captures) {
    const file = folder.find((f) => f.endsWith(path.normalize(c.path)) && f.includes(id));
    if (!file) continue;
    saved += fs.statSync(file).size > 1000 ? 1 : 0;
    fs.copyFileSync(file, path.join(out, `${c.reason}-${path.basename(file)}`));
  }
  console.log(`\nCapturas: ${detail.captures.map((c) => `${c.reason} ${c.width}×${c.height}`).join(", ")}`);
  check(saved === detail.captures.length && saved > 0, `capturas guardadas en disco: ${saved}`);
  check(detail.captures.some((c) => c.reason !== "manual"), "hay capturas automáticas al cambiar de diapositiva");
  failed = checks.some(([ok]) => !ok);
} catch (e) {
  say(`✘ ${e.stack ?? e}`);
} finally {
  await Promise.race([app?.close(), sleep(5000)]).catch(() => {});
  for (const c of children) c.kill();
  // Registros y manifiestos para mirar un fallo; los modelos no.
  for (const f of fs.readdirSync(data, { recursive: true })) {
    if (/\.(log|json|jsonl)$|\.log\./.test(f) && !f.includes("sherpa")) {
      try {
        fs.copyFileSync(path.join(data, f), path.join(out, f.replaceAll(/[\\/]/g, "__")));
      } catch {}
    }
  }
  console.log(`\n${failed ? "✘ La prueba de principio a fin ha fallado" : "✔ Prueba de principio a fin superada"}`);
  for (const [ok, what] of checks) console.log(`  ${ok ? "✔" : "✘"} ${what}`);
  process.exit(failed ? 1 : 0);
}
