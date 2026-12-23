import { useEffect, useState } from "react";
import type { AudioPurgePreview, Settings } from "../../api";
import { useApi } from "../../app/ApiContext";
import { Button, Select, errorMessage } from "../../shared/ui/ui";
import { countLabel, formatSize } from "../cleanup/reasons";
import { Group, Row, ToggleRow } from "./fields";

const AGES: { days: number; label: string }[] = [
  { days: 7, label: "1 semana" },
  { days: 30, label: "1 mes" },
  { days: 90, label: "3 meses" },
  { days: 180, label: "6 meses" },
  { days: 365, label: "1 año" },
];
const DEFAULT_DAYS = 90;

interface Props {
  cleanup: Settings["cleanup"];
  onCleanup(v: Settings["cleanup"]): void;
}

/** Borrar solo el audio de las reuniones antiguas: ahora mismo o, si se enciende, solo. */
export function AudioCleanup({ cleanup, onCleanup }: Props) {
  const api = useApi();
  const auto = cleanup.audioAfterDays ?? null;
  const [days, setDays] = useState(auto ?? DEFAULT_DAYS);
  const [preview, setPreview] = useState<AudioPurgePreview | null>(null);
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [version, setVersion] = useState(0);

  useEffect(() => {
    let live = true;
    setPreview(null);
    api.audioPurgePreview(days).then(
      (p) => live && setPreview(p),
      (e: unknown) => live && setMessage(errorMessage(e)),
    );
    return () => {
      live = false;
    };
  }, [api, days, version]);

  const count = preview?.meetingIds.length ?? 0;
  const purge = async () => {
    if (!preview) return;
    setBusy(true);
    try {
      const r = await api.audioDelete(preview.meetingIds);
      setMessage(`Audio de ${countLabel(r.deleted.length)} borrado. Has liberado ${formatSize(r.freedBytes)}.`);
    } catch (e) {
      setMessage(errorMessage(e));
    } finally {
      setBusy(false);
      setConfirming(false);
      setVersion((v) => v + 1);
    }
  };
  const ages = AGES.some((a) => a.days === days) ? AGES : [...AGES, { days, label: `${days} días` }].sort((a, b) => a.days - b.days);
  const age = ages.find((a) => a.days === days)!.label;

  return (
    <Group title="Audio antiguo" foot="Solo se borra el audio: la transcripción, el acta y las capturas se quedan. Esas reuniones ya no se podrán escuchar, recortar ni volver a transcribir. Las favoritas, las de un grupo favorito y las que no tienen transcripción no se tocan.">
      <Row label="Reuniones de más de">
        <Select
          label="Antigüedad del audio"
          value={String(days)}
          onChange={(e) => {
            const n = Number(e.target.value);
            setDays(n);
            setConfirming(false);
            if (auto !== null) onCleanup({ ...cleanup, audioAfterDays: n });
          }}
        >
          {ages.map((a) => (
            <option key={a.days} value={a.days}>
              {a.label}
            </option>
          ))}
        </Select>
      </Row>
      <Row
        label="Borrar su audio ahora"
        hint={preview === null ? "Calculando…" : count === 0 ? "No hay audio tan antiguo." : `${countLabel(count)}, ${formatSize(preview.totalBytes)}.`}
      >
        {confirming ? (
          <span role="alertdialog" aria-label="Confirmar el borrado del audio" className="row-actions">
            <Button small capsule disabled={busy} onClick={() => setConfirming(false)}>
              Cancelar
            </Button>
            <Button small capsule variant="danger" disabled={busy} onClick={() => void purge()}>
              {busy ? "Borrando…" : `Borrar el audio de ${countLabel(count)}`}
            </Button>
          </span>
        ) : (
          <Button small capsule disabled={count === 0} onClick={() => setConfirming(true)}>
            Borrar audio…
          </Button>
        )}
      </Row>
      <ToggleRow
        label="Borrarlo automáticamente"
        hint={auto === null ? "Apagado: acta no borra ningún audio por su cuenta." : `acta borra solo el audio de cada reunión cuando pasa de ${age}.`}
        checked={auto !== null}
        onChange={(on) => onCleanup({ ...cleanup, audioAfterDays: on ? days : null })}
      />
      {message ? (
        <Row
          label={
            <span role="status" className="muted">
              {message}
            </span>
          }
        />
      ) : null}
    </Group>
  );
}
