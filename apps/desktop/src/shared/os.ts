// Textos y límites según el sistema. En macOS los textos no se tocan: `say` los
// devuelve tal cual.

export type Os = "macos" | "windows" | "linux";

export function osOf(userAgent: string): Os {
  if (userAgent.includes("Windows")) return "windows";
  return userAgent.includes("Linux") ? "linux" : "macos";
}

export const OS: Os = osOf(typeof navigator === "undefined" ? "" : navigator.userAgent);

/** acta descarga y ejecuta su propio modelo de IA (llama.cpp) en estos sistemas. */
export const HAS_BUILT_IN_MODEL = OS !== "linux";

const WORDS: Record<Exclude<Os, "macos">, [RegExp, string][]> = {
  windows: [
    [/el Llavero de macOS/g, "el Administrador de credenciales de Windows"],
    [/el Llavero/g, "el Administrador de credenciales"],
    [/Ajustes del Sistema › General › Ítems de inicio/g, "Configuración › Aplicaciones › Inicio"],
    [/Ajustes del Sistema/g, "Configuración de Windows"],
    [/la barra de menús/g, "la bandeja del sistema, junto al reloj"],
    [/macOS/g, "Windows"],
  ],
  linux: [
    [/el Llavero de macOS/g, "el llavero de tu escritorio"],
    [/el Llavero/g, "el llavero"],
    [/Ajustes del Sistema › General › Ítems de inicio/g, "los ajustes de tu escritorio, en las aplicaciones al inicio"],
    [/Ajustes del Sistema/g, "los ajustes del escritorio"],
    [/la barra de menús/g, "la bandeja del sistema"],
    [/macOS/g, "Linux"],
  ],
};

const COMMON: [RegExp, string][] = [
  [/⌘↩/g, "Ctrl ↩"],
  [/⌘/g, "Ctrl+"],
  [/\bMac\b/g, "equipo"],
];

/** El texto escrito para macOS, con las palabras de este sistema. */
export function say(text: string, os: Os = OS): string {
  if (os === "macos") return text;
  return [...WORDS[os], ...COMMON].reduce((t, [from, to]) => t.replace(from, to), text);
}

/** Lo que este sistema no permite, y por qué. Se enseña en Ajustes → Permisos. */
export const LIMITS: Record<Os, string[]> = {
  macos: [],
  windows: [
    "Si se graban varias apps a la vez, se graba todo lo que suena por la salida de audio: Windows solo deja aislar una app en cada captura.",
    "Google Meet se reconoce por el título de la ventana: la pestaña de la reunión tiene que haber estado delante al menos un momento.",
    "Los títulos no se buscan en el calendario: Windows no ofrece uno común a las apps de escritorio.",
  ],
  linux: [
    "En Wayland ninguna app puede mirar la pantalla por su cuenta: el escritorio te pregunta una vez qué pantalla o ventana compartes. Después acta recuerda tu respuesta.",
    "En Wayland no se ven los títulos de las ventanas. Google Meet y los nombres de Teams solo se reconocen si la accesibilidad del escritorio está activada antes de abrir esas apps.",
    "Si tu escritorio no tiene bandeja (GNOME sin extensiones), al cerrar la ventana se cierra acta. Minimízala para que siga detectando reuniones.",
    "La pastilla de acta puede salir en las capturas de pantalla completa: Linux no deja excluir una ventana.",
    "Los títulos no se buscan en el calendario: Linux no ofrece uno común a todos los escritorios.",
    "El modelo de IA integrado solo está en macOS y Windows. Para no salir del equipo, usa Ollama o LM Studio.",
  ],
};
