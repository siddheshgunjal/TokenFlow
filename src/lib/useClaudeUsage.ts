import { useCallback, useEffect, useState } from "react";

import { getClaudeUsage } from "./api";
import type { ClaudeUsageRange } from "./types";

export function useClaudeUsage(
  since: number,
  until: number,
  bucket: "hour" | "day",
  refreshKey: number,
): {
  data: ClaudeUsageRange | null;
  loading: boolean;
  error: string | null;
  retry: () => void;
} {
  const [data, setData] = useState<ClaudeUsageRange | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [retryTick, setRetryTick] = useState(0);

  const retry = useCallback(() => {
    setRetryTick((n) => n + 1);
  }, []);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setError(null);

    getClaudeUsage({ since, until, bucket })
      .then((res) => {
        if (!cancelled) {
          setData(res);
          setLoading(false);
        }
      })
      .catch((err) => {
        if (!cancelled) {
          setError(String(err));
          setLoading(false);
        }
      });

    return () => {
      cancelled = true;
    };
  }, [since, until, bucket, refreshKey, retryTick]);

  return { data, loading, error, retry };
}
