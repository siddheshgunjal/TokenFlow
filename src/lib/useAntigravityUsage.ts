import { useCallback, useEffect, useState } from "react";

import { getAntigravityUsage } from "./api";
import type { AntigravityUsageRange } from "./types";

export function useAntigravityUsage(
  since: number,
  until: number,
  bucket: "hour" | "day",
  refreshKey: number,
): {
  data: AntigravityUsageRange | null;
  loading: boolean;
  error: string | null;
  retry: () => void;
} {
  const [data, setData] = useState<AntigravityUsageRange | null>(null);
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

    getAntigravityUsage({ since, until, bucket })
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
