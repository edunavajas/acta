-- Cuándo se borró solo el audio de la reunión (conserva transcripción, acta y
-- capturas). NULL = no se ha borrado.
ALTER TABLE meetings ADD COLUMN audio_deleted_at INTEGER;
