import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { Button, Modal, errorMessage } from "../../shared/ui/ui";

interface Props {
  title: string;
  /** La reunión se está procesando: al borrarla se cancela el trabajo en curso. */
  processing: boolean;
  onClose(): void;
  onDelete(): Promise<void>;
  /** Borra solo el audio. Sin ella (no hay audio, o aún no hay texto que conservar) no se ofrece. */
  onDeleteAudio?: () => Promise<void>;
  onDeleted(): void;
}

/** Confirmación dentro del webview: no depende de los diálogos de JavaScript. */
export function DeleteMeetingDialog({ title, processing, onClose, onDelete, onDeleteAudio, onDeleted }: Props) {
  const [busy, setBusy] = useState<"meeting" | "audio" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const pending = useRef(false);
  const content = useRef<HTMLDivElement>(null);
  const actions = useRef<HTMLDivElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    const previous = document.activeElement;
    cancel.current?.focus();
    return () => {
      if (previous instanceof HTMLElement && previous.isConnected) previous.focus();
    };
  }, []);

  const close = () => {
    if (!pending.current) onClose();
  };
  const run = async (what: "meeting" | "audio", job: () => Promise<void>, done?: () => void) => {
    if (pending.current) return;
    pending.current = true;
    setBusy(what);
    setError(null);
    content.current?.focus();
    try {
      await job();
    } catch (e) {
      pending.current = false;
      setBusy(null);
      setError(errorMessage(e));
      return;
    }
    onClose();
    done?.();
  };
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key !== "Tab") return;
    e.preventDefault();
    if (pending.current) return;
    const buttons = [...(actions.current?.querySelectorAll("button") ?? [])];
    const at = buttons.indexOf(document.activeElement as HTMLButtonElement);
    const step = e.shiftKey ? -1 : 1;
    buttons[(at + step + buttons.length) % buttons.length]?.focus();
  };

  return (
    <Modal label="Eliminar reunión" onClose={close} className="delete-meeting-dialog">
      <div ref={content} tabIndex={-1} onKeyDown={onKeyDown} aria-busy={busy !== null}>
        <h2>¿Eliminar esta reunión?</h2>
        <p>Se eliminarán «{title}» y todo su contenido: audio, transcripción, acta y capturas. No se puede deshacer.</p>
        {onDeleteAudio ? <p className="muted">Si solo quieres recuperar espacio, borra solo el audio: la transcripción, el acta y las capturas se quedan. Ya no podrás escucharla, recortarla ni volver a transcribirla.</p> : null}
        {processing ? <p className="muted">Se está procesando. Si la borras, se cancela.</p> : null}
        {error ? <p role="alert" className="error">{error}</p> : null}
        <div ref={actions} className="delete-meeting-actions">
          <Button ref={cancel} capsule disabled={busy !== null} onClick={close}>Cancelar</Button>
          {onDeleteAudio ? (
            <Button capsule disabled={busy !== null} onClick={() => void run("audio", onDeleteAudio)}>
              {busy === "audio" ? "Borrando el audio…" : "Borrar solo el audio"}
            </Button>
          ) : null}
          <Button capsule variant="danger" disabled={busy !== null} onClick={() => void run("meeting", onDelete, onDeleted)}>
            {busy === "meeting" ? "Eliminando…" : "Eliminar reunión"}
          </Button>
        </div>
      </div>
    </Modal>
  );
}
