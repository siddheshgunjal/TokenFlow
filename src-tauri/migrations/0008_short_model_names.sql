-- Standardize recorded local-engine model names to their last path segment.
-- Engines report qualified identifiers (Magnitude:
-- `hf:nvidia/NVIDIA-Nemotron-3.5-Bolt-E4B-4GB/Nemotron-3.5-Bolt-E4B-Q4_K_M.gguf`,
-- vLLM: `Qwen/Qwen3-0.6B`); rows keep the bare model name for every engine, so
-- existing rows are rewritten the same way new inserts are normalized.
-- `rtrim(model, replace(model, '/', ''))` is the prefix through the last `/`.
UPDATE ollama_logs
SET model = substr(model, length(rtrim(model, replace(model, '/', ''))) + 1)
WHERE instr(model, '/') > 0
  AND substr(model, length(rtrim(model, replace(model, '/', ''))) + 1) <> '';
