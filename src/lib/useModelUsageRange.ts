import { useCallback, useEffect, useRef, useState } from "react";

import { getModelUsageRange } from "./api";
import type { ModelUsage } from "./types";

/**
 * Fetches per-model usage for an arbitrary `[since, until)` window when the
 * Local Models card is filtered to Day, Week, or Month. Disabled when `since`
 * or `until` is `undefined` (All time uses the core snapshot's `models`).
 */
export function useModelUsageRange(
  since: number | undefined,
  until: number | undefined,
  refreshKey: number,
  invalidationKey: number,
): {
  models: ModelUsage[] | null;
  loading: boolean;
  error: string | null;
  retry: () => void;
} {
  const [models, setModels] = useState<ModelUsage[] | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const loadedWindowRef = useRef<string | null>(null);

  const retry = useCallback(() => {
    setAttempt((value) => value + 1);
  }, []);

  useEffect(() => {
    if (since === undefined || until === undefined) {
      return;
    }

    const windowKey = `${since}:${until}`;
    const silent = loadedWindowRef.current === windowKey;
    if (!silent) {
      setLoading(true);
    }
    setError(null);

    let cancelled = false;
    getModelUsageRange(since, until)
      .then((next) => {
        if (cancelled) return;
        setModels(next);
        setError(null);
        loadedWindowRef.current = windowKey;
      })
      .catch((err) => {
        if (cancelled) return;
        setError(String(err));
        if (!silent) setModels(null);
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });

    return () => {
      cancelled = true;
    };
  }, [since, until, refreshKey, invalidationKey, attempt]);

  return { models, loading, error, retry };
}
