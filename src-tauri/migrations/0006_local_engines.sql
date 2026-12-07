-- Tag each local AI proxy log row with the engine that served it.
-- Existing rows predate multi-engine support and belong to Ollama.
ALTER TABLE ollama_logs ADD COLUMN engine TEXT NOT NULL DEFAULT 'ollama';

CREATE INDEX IF NOT EXISTS idx_ollama_logs_engine_model
    ON ollama_logs (engine, model);
