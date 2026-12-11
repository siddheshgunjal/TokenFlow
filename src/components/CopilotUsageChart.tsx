import {
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent,
} from "react";
import { createPortal } from "react-dom";

import { formatCompact } from "../lib/format";
import type { ClaudeUsageBucket } from "../lib/types";

interface CopilotUsageChartProps {
  buckets: ClaudeUsageBucket[];
  axis: string[];
  compact?: boolean;
  loading?: boolean;
}

export function CopilotUsageChart({
  buckets,
  axis,
  compact = false,
  loading = false,
}: CopilotUsageChartProps) {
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
        No Copilot usage for this period
      </div>
    );
  }

  const linePath = points
    .map(
      (p, idx) => `${idx === 0 ? "M" : "L"}${p.x.toFixed(2)},${p.y.toFixed(2)}`,
    )
    .join(" ");
  const areaPath = `${linePath} L${points[points.length - 1].x.toFixed(2)},100 L${points[0].x.toFixed(2)},100 Z`;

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
            <linearGradient id="copilot-area-grad" x1="0" y1="0" x2="0" y2="1">
              <stop offset="0%" stopColor="#8B5CF6" stopOpacity="0.32" />
              <stop offset="100%" stopColor="#6E40C9" stopOpacity="0.02" />
            </linearGradient>
          </defs>
          <path d={areaPath} fill="url(#copilot-area-grad)" />
          <path
            d={linePath}
            fill="none"
            stroke="#A78BFA"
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
            className="pointer-events-none absolute h-2.5 w-2.5 -translate-x-1/2 -translate-y-1/2 rounded-full bg-copilot ring-2 ring-canvas shadow-[0_0_8px_rgba(139,92,246,0.65)]"
            style={{ left: `${hoverPoint.x}%`, top: `${hoverPoint.y}%` }}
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
