import { Accessibility, AppWindow, Mic, MonitorUp, RotateCw, Volume2 } from "lucide-react";
import type { ReactNode } from "react";
import type { PermissionKind, PermissionState, PermissionStatus } from "../../api";
import { appDisplayName } from "../../shared/format";
import { Badge, Button, StatusDot, type Tone } from "../../shared/ui/ui";
import { Section } from "./fields";
import { LIMITS, OS, say } from "../../shared/os";

/** Automatización llega una vez por navegador abierto: la fila dice cuál. */
export const permissionKey = (p: PermissionState) => `${p.kind}:${p.target ?? ""}`;
export const permissionName = (p: PermissionState) => (p.target ? `${PERMISSION_LABEL[p.kind]} (${appDisplayName(p.target)})` : PERMISSION_LABEL[p.kind]);
export const permissionTargetHint = (p: PermissionState) => (p.target ? ` Se pide para ${appDisplayName(p.target)}.` : "");

export const PERMISSION_LABEL: Record<PermissionKind, string> = {
  microphone: "Micrófono",
  systemAudio: "Audio del sistema",
  screenRecording: "Grabación de pantalla",
  accessibility: "Accesibilidad",
  automation: "Automatización",
};
export const PERMISSION_WHY: Record<PermissionKind, string> = {
  microphone: "Para grabar tu voz.",
  systemAudio: "Para grabar la voz de los demás.",
  screenRecording: "Para las capturas de la pantalla compartida.",
  accessibility:
    OS === "macos"
      ? "Para ver en Teams quién está hablando y poner nombres en el transcript. Si está activado y no funciona, quita acta de la lista con «−» y vuelve a concederlo."
      : "Para ver en Teams quién está hablando y poner nombres en el transcript.",
  automation: "Para saber si la pestaña del navegador es una llamada de Meet.",
};
export const PERMISSION_REQUIRED: Record<PermissionKind, boolean> = {
  microphone: true,
  systemAudio: true,
  screenRecording: false,
  accessibility: false,
  automation: false,
};
export const PERMISSION_ICON: Record<PermissionKind, ReactNode> = {
  microphone: <Mic size={16} strokeWidth={1.9} aria-hidden />,
  systemAudio: <Volume2 size={16} strokeWidth={1.9} aria-hidden />,
  screenRecording: <MonitorUp size={16} strokeWidth={1.9} aria-hidden />,
  accessibility: <Accessibility size={16} strokeWidth={1.9} aria-hidden />,
  automation: <AppWindow size={16} strokeWidth={1.9} aria-hidden />,
};
export const PERMISSION_STATUS: Record<PermissionStatus, string> = {
  granted: "Concedido",
  denied: "Denegado",
  notDetermined: "Sin decidir",
  unknown: "Sin comprobar",
};
export const PERMISSION_TONE: Record<PermissionStatus, Tone> = {
  granted: "ok",
  denied: "danger",
  notDetermined: "warn",
  unknown: "neutral",
};

/** En Linux cada escritorio tiene sus ajustes: no hay un panel común que abrir. */
export const CAN_OPEN_SETTINGS = OS !== "linux";
export const PERMISSIONS_HINT = {
  macos: "macOS pide cada permiso por separado. Si deniegas alguno, solo se puede cambiar a mano en Ajustes del Sistema.",
  windows: "Windows solo pide permiso para el micrófono: se cambia en Configuración › Privacidad y seguridad › Micrófono.",
  linux: "El micrófono y el audio no piden permiso. En Wayland, el escritorio te pregunta qué pantalla compartes la primera vez.",
}[OS];

/** Lo que este sistema no permite. En macOS no hay nada que decir. */
export function SystemLimits({ limits = LIMITS[OS] }: { limits?: string[] }) {
  if (limits.length === 0) return null;
  return (
    <div className="settings-group">
      <h3 className="group-title">Límites en este sistema</h3>
      <ul className="plain group">
        {limits.map((l) => (
          <li key={l} className="row">
            <span className="row-text">
              <span className="row-hint">{l}</span>
            </span>
          </li>
        ))}
      </ul>
    </div>
  );
}

interface Props {
  permissions: PermissionState[];
  onRequest(kind: PermissionKind): void;
  onOpen(kind: PermissionKind): void;
  onRefresh(): void;
  /** Pedir un permiso, abrir Ajustes del Sistema o comprobar el estado ha fallado. */
  error?: string | null;
}

export function PermissionsSection({ permissions, onRequest, onOpen, onRefresh, error }: Props) {
  return (
    <Section title="Permisos" hint={PERMISSIONS_HINT}>
      <div className="settings-group">
        <ul className="plain group permissions">
          {permissions.map((p) => (
            <li key={permissionKey(p)} aria-label={permissionName(p)} className="row permission">
              <span className="row-icon-tile" aria-hidden>
                {PERMISSION_ICON[p.kind]}
              </span>
              <span className="row-text">
                <span className="row-label">
                  {PERMISSION_LABEL[p.kind]}
                  {PERMISSION_REQUIRED[p.kind] ? <Badge tone="accent">Necesario</Badge> : <Badge>Opcional</Badge>}
                </span>
                <span className="row-hint">
                  {PERMISSION_WHY[p.kind]}
                  {permissionTargetHint(p)}
                </span>
              </span>
              <span className="row-control permission-actions">
                <span className="permission-status">
                  <StatusDot tone={PERMISSION_TONE[p.status]} />
                  <span>{PERMISSION_STATUS[p.status]}</span>
                </span>
                {p.status !== "granted" && p.status !== "denied" ? (
                  <Button small capsule variant="primary" onClick={() => onRequest(p.kind)}>
                    Conceder
                  </Button>
                ) : null}
                {p.status !== "granted" && CAN_OPEN_SETTINGS ? (
                  <Button small capsule onClick={() => onOpen(p.kind)}>
                    {say("Abrir Ajustes del Sistema")}
                  </Button>
                ) : null}
              </span>
            </li>
          ))}
        </ul>
        {OS === "macos" ? (
          <p className="group-foot">El estado se actualiza solo al volver de Ajustes del Sistema. Algunos permisos (grabación de pantalla) piden reiniciar acta para aplicarse. Al actualizar se conservan, porque las versiones publicadas llevan la misma firma desde la 0.1.5. Si vienes de la 0.1.4 o anterior, o compilas acta tú (va sin firma), macOS puede guardar el permiso de la copia anterior: quita acta de la lista con «−», concédelo otra vez aquí y reinicia acta.</p>
        ) : null}
      </div>
      <SystemLimits />
      <div className="cluster">
        <Button small capsule icon={<RotateCw size={12} strokeWidth={2.2} aria-hidden />} onClick={onRefresh}>
          Volver a comprobar
        </Button>
        {error ? (
          <span role="alert" className="error">
            {error}
          </span>
        ) : null}
      </div>
    </Section>
  );
}
