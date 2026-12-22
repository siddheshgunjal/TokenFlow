import {
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent,
} from "react";
import { createPortal } from "react-dom";

import { formatCompact } from "../lib/format";
import { smoothPath } from "../lib/smoothPath";

/** One hour/day bucket rendered by the Mistral chart (total tokens only). */
export interface MistralUsageBucket {
  label: string;
  totalTokens: number;
}

interface MistralUsageChartProps {
  buckets: MistralUsageBucket[];
  axis: string[];
  compact?: boolean;
  loading?: boolean;
}

const TOTAL_COLOR = "#FA500F";

/**
 * Mistral hour/day token-usage chart: a single total-tokens series, matching
 * the other providers' usage cards (no per-series breakdown). A single
 * bucket renders as a full-width reference line so early-adopter accounts
 * with one day of history still see a visible trend.
 */
export function MistralUsageChart({
  buckets,
  axis,
  compact = false,
  loading = false,
}: MistralUsageChartProps) {
  const height = compact ? 88 : 116;
  const plotRef = useRef<HTMLDivElement>(null);
  const tooltipRef = useRef<HTMLDivElement>(null);
  const [hoverIndex, setHoverIndex] = useState<number | null>(null);

  const maxVal = useMemo(
    () => Math.max(0, ...buckets.map((b) => b.totalTokens)),
    [buckets],
  );

  const points = useMemo(() => {
    if (buckets.length === 0 || maxVal === 0) return [];
    const padTop = 10;
    const padBottom = 4;
    const plotH = 100 - padTop - padBottom;
    const step = buckets.length > 1 ? 100 / (buckets.length - 1) : 100;
    return buckets.map((b, i) => ({
      x: buckets.length > 1 ? i * step : 50,
      y: padTop + plotH - (b.totalTokens / maxVal) * plotH,
      bucket: b,
    }));
  }, [buckets, maxVal]);

  const hoverPoint = hoverIndex !== null ? (points[hoverIndex] ?? null) : null;

  const tooltipPx = useMemo(() => {
    if (!hoverPoint) return null;
    const rect = plotRef.current?.getBoundingClientRect();
    if (!rect) return null;
    return {
      left: rect.left + (hoverPoint.x / 100) * rect.width + window.scrollX,
      top: rect.top + (hoverPoint.y / 100) * rect.height + window.scrollY - 12,
    };
  }, [hoverPoint]);

  useLayoutEffect(() => {
    const node = tooltipRef.current;
    if (!node || !tooltipPx) return;
    const viewportWidth =
      document.documentElement.clientWidth || window.innerWidth;
    const width = node.offsetWidth;
    if (width > 0) {
      const maxLeft = Math.max(8, viewportWidth - 8 - width);
      node.style.left = `${Math.min(Math.max(8, tooltipPx.left), maxLeft)}px`;
    } else {
      node.style.left = `${tooltipPx.left}px`;
    }
    node.style.top = `${tooltipPx.top}px`;
  }, [tooltipPx]);

  if (loading && buckets.length === 0) {
    return (
      <div
        style={{ height }}
        className="w-full animate-pulse rounded-lg bg-white/[0.03]"
      />
    );
  }

  if (maxVal === 0 || points.length === 0) {
    return (
      <div
        style={{ height }}
        className="flex w-full items-center justify-center rounded-lg border border-white/[0.04] bg-white/[0.015] text-[11px] text-muted"
      >
        No Mistral usage for this period
      </div>
    );
  }

  // A lone bucket has no span to draw a curve over: render it as a
  // full-width reference line at its value so the chart stays visible.
  const linePath =
    points.length === 1
      ? `M0,${points[0].y.toFixed(2)} L100,${points[0].y.toFixed(2)}`
      : smoothPath(points);
  const areaPath =
    points.length === 1
      ? `${linePath} L100,100 L0,100 Z`
      : `${linePath} L${points[points.length - 1].x.toFixed(2)},100 L${points[0].x.toFixed(2)},100 Z`;

  const handleMouseMove = (event: MouseEvent<HTMLDivElement>) => {
    const rect = plotRef.current?.getBoundingClientRect();
    if (!rect || points.length === 0) return;
    const x = ((event.clientX - rect.left) / rect.width) * 100;
    let bestIdx = 0;
    let bestDist = Math.abs(points[0].x - x);
    for (let i = 1; i < points.length; i += 1) {
      const d = Math.abs(points[i].x - x);
      if (d < bestDist) {
        bestDist = d;
        bestIdx = i;
      }
    }
    setHoverIndex(bestIdx);
  };

  return (
    <div className="w-full">
      <div
        ref={plotRef}
        style={{ height }}
        className="relative w-full cursor-crosshair"
        onMouseMove={handleMouseMove}
        onMouseLeave={() => setHoverIndex(null)}
      >
        <svg
          viewBox="0 0 100 100"
          preserveAspectRatio="none"
          className="absolute inset-0 h-full w-full overflow-visible"
          aria-hidden="true"
        >
          <defs>
            <linearGradient id="mistral-area-grad" x1="0" y1="0" x2="0" y2="1">
              <stop offset="0%" stopColor={TOTAL_COLOR} stopOpacity="0.30" />
              <stop offset="100%" stopColor={TOTAL_COLOR} stopOpacity="0.02" />
            </linearGradient>
          </defs>
          <path d={areaPath} fill="url(#mistral-area-grad)" />
          <path
            d={linePath}
            fill="none"
            stroke={TOTAL_COLOR}
            strokeWidth="1.75"
            strokeLinejoin="round"
            strokeLinecap="round"
            vectorEffect="non-scaling-stroke"
          />
          {hoverPoint ? (
            <line
              x1={hoverPoint.x}
              x2={hoverPoint.x}
              y1="8"
              y2="100"
              stroke="rgba(255,255,255,0.28)"
              strokeWidth="1"
              strokeDasharray="4 3"
              vectorEffect="non-scaling-stroke"
            />
          ) : null}
        </svg>

        {hoverPoint ? (
          <span
            className="pointer-events-none absolute h-2.5 w-2.5 -translate-x-1/2 -translate-y-1/2 rounded-full ring-2 ring-canvas"
            style={{
              left: `${hoverPoint.x}%`,
              top: `${hoverPoint.y}%`,
              backgroundColor: TOTAL_COLOR,
              boxShadow: "0 0 8px rgba(250,80,15,0.65)",
            }}
          />
        ) : null}

        {hoverPoint && tooltipPx
          ? createPortal(
              <div
                ref={tooltipRef}
                className="pointer-events-none absolute top-0 left-0 z-[2000] -translate-y-full rounded-lg border border-white/10 bg-[#0b1220]/95 px-2.5 py-1.5 shadow-lg backdrop-blur-sm"
              >
                <p className="whitespace-nowrap text-[11px] font-semibold text-white tabular-nums">
                  {formatCompact(hoverPoint.bucket.totalTokens)} tokens
                </p>
                <p className="whitespace-nowrap text-[10px] text-muted">
                  {hoverPoint.bucket.label}
                </p>
              </div>,
              document.body,
            )
          : null}
      </div>

      {axis.length > 0 ? (
        <div className="mt-1 flex items-center justify-between text-[10px] text-muted/80 tabular-nums">
          {axis.map((tick, idx) => (
            <span key={idx}>{tick}</span>
          ))}
        </div>
      ) : null}
    </div>
  );
}
