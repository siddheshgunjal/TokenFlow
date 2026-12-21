-- Hourly attribution of Mistral Vibe token deltas for the usage card's
-- hour/day chart buckets. Vibe session counters grow cumulatively in place,
-- so the parser records the delta observed on each scan into the hour it was
-- seen; rows indexed before this migration are backfilled once at their
-- session start hour.
CREATE TABLE IF NOT EXISTS mistral_hourly_usage (
    session_id         TEXT    NOT NULL,
    hour               INTEGER NOT NULL, -- unix epoch hour bucket (hour start)
    input_tokens       INTEGER NOT NULL DEFAULT 0,
    output_tokens      INTEGER NOT NULL DEFAULT 0,
    cache_read_tokens  INTEGER NOT NULL DEFAULT 0,
    cache_write_tokens INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (session_id, hour)
);

INSERT INTO mistral_hourly_usage (
    session_id, hour, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens
)
SELECT session_id,
       (created_at / 3600) * 3600,
       input_tokens, output_tokens, cache_read_tokens, cache_write_tokens
FROM mistral_turns
WHERE input_tokens + output_tokens + cache_read_tokens + cache_write_tokens > 0;
