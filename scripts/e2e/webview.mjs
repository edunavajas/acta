// Cómo hablar con la ventana de la app instalada, sin dependencias:
// WebView2 por su puerto de depuración (Windows) y WebKitGTK por WebDriver (Linux).
import { spawn, spawnSync } from "node:child_process";
import { setTimeout as sleep } from "node:timers/promises";

export async function until(what, seconds, probe, everyMs = 500) {
  const end = Date.now() + seconds * 1000;
  let last;
  while (Date.now() < end) {
    try {
      const value = await probe();
      if (value) return value;
    } catch (e) {
      last = e;
    }
    await sleep(everyMs);
  }
  throw new Error(`no ha llegado en ${seconds} s: ${what}${last ? ` (${last.message ?? last})` : ""}`);
}

const call = (command, args) => `
  window.__TAURI_INTERNALS__.invoke(${JSON.stringify(command)}, ${JSON.stringify(args ?? {})})
    .then((value) => ({ value: value ?? null }), (error) => ({ error: error?.message ?? JSON.stringify(error) }))`;

function unwrap(command, r) {
  if (!r || "error" in r) throw new Error(`${command}: ${r?.error ?? "sin respuesta"}`);
  return r.value;
}

async function windows(binary, env, log) {
  const port = 9333;
  const app = spawn(binary, [], {
    env: { ...env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}` },
    stdio: ["ignore", log, log],
  });
  app.on("exit", (code) => console.log(`acta ha terminado con ${code}`));
  const page = await until("la ventana de acta", 90, async () => {
    const pages = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
    return pages.find((p) => p.type === "page" && p.url.endsWith("/index.html")) ?? pages.find((p) => p.type === "page" && !p.url.includes("overlay"));
  }).catch((e) => {
    // Qué hay en marcha y con qué argumentos, para entender por qué no abre.
    const list = "Get-CimInstance Win32_Process | Where-Object Name -Match 'acta|webview2' | ForEach-Object { $_.Name + ' ' + $_.CommandLine }";
    console.log(spawnSync("powershell", ["-NoProfile", "-Command", list], { encoding: "utf8" }).stdout);
    throw e;
  });
  const socket = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((ok, no) => {
    socket.onopen = ok;
    socket.onerror = () => no(new Error("no se puede conectar con WebView2"));
  });
  const waiting = new Map();
  socket.onmessage = (m) => {
    const data = JSON.parse(m.data);
    waiting.get(data.id)?.(data);
    waiting.delete(data.id);
  };
  let id = 0;
  return {
    async invoke(command, args) {
      const mine = ++id;
      const reply = new Promise((ok) => waiting.set(mine, ok));
      socket.send(JSON.stringify({ id: mine, method: "Runtime.evaluate", params: { expression: call(command, args), awaitPromise: true, returnByValue: true } }));
      const { result, error } = await reply;
      if (error || result.exceptionDetails) throw new Error(`${command}: ${JSON.stringify(error ?? result.exceptionDetails)}`);
      return unwrap(command, result.result.value);
    },
    async close() {
      socket.close();
      app.kill();
    },
  };
}

async function linux(binary, env, log) {
  const port = 4445;
  const driver = spawn("WebKitWebDriver", [`--port=${port}`], {
    env: { ...env, TAURI_AUTOMATION: "true", TAURI_WEBVIEW_AUTOMATION: "true" },
    stdio: ["ignore", log, log],
  });
  const request = async (method, path, body) => {
    const r = await fetch(`http://127.0.0.1:${port}${path}`, { method, body: body && JSON.stringify(body), signal: AbortSignal.timeout(path === "/session" ? 90_000 : 280_000) });
    const { value } = await r.json();
    if (value?.error) throw new Error(`${value.error}: ${value.message}`);
    return value;
  };
  await until("WebKitWebDriver", 20, () => request("GET", "/status"));
  const { sessionId } = await request("POST", "/session", {
    capabilities: { alwaysMatch: { "webkitgtk:browserOptions": { binary, args: [] } } },
  });
  const session = `/session/${sessionId}`;
  await request("POST", `${session}/timeouts`, { script: 900_000 });
  return {
    async invoke(command, args) {
      const script = `const done = arguments[arguments.length - 1]; ${call(command, args).trim()}.then(done);`;
      return unwrap(command, await request("POST", `${session}/execute/async`, { script, args: [] }));
    },
    async close() {
      await request("DELETE", session).catch(() => {});
      driver.kill();
    },
  };
}

/** Abre la app instalada y devuelve `invoke(comando, args)`, como lo usa la interfaz. */
export const open = process.platform === "win32" ? windows : linux;
