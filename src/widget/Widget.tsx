import { useCallback, useEffect, useRef } from "react";

import { AntigravityWidgetBlock } from "../components/AntigravityWidgetBlock";
import { ClaudeWidgetBlock } from "../components/ClaudeWidgetBlock";
import { CodexWidgetBlock } from "../components/CodexWidgetBlock";
import { CopilotCreditsWidgetBlock } from "../components/CopilotWidgetBlock";
import { GeminiWidgetBlock } from "../components/GeminiWidgetBlock";
import { Icon } from "../components/Icons";
import { Logo } from "../components/Logo";
import { MistralWidgetBlock } from "../components/MistralWidgetBlock";
import { OpenCodeWidgetBlock } from "../components/OpenCodeWidgetBlock";
import { OpenRouterWidgetBlock } from "../components/OpenRouterWidgetBlock";
import {
  markWidgetReady,
  quitApp,
  resizeWidget,
  showMainWindow,
  toggleWidget,
} from "../lib/api";
import {
  formatCompact,
  formatMoney,
  formatNumber,
  formatPercent,
  formatRelative,
  classNames,
} from "../lib/format";
import { applyUiFont } from "../lib/font";
import { useCoreSnapshot } from "../lib/useCoreSnapshot";

export function Widget() {
  const { snapshot: data, refreshing, refresh } = useCoreSnapshot();
  const rootRef = useRef<HTMLDivElement>(null);
  const lastHeight = useRef(0);
  const firstResizeSent = useRef(false);
  const hasDataRef = useRef(false);
  hasDataRef.current = Boolean(data);

  const showDeepSeek = Boolean(data?.deepseekConfigured);

  const uiFont = data?.uiFont;
  useEffect(() => {
    applyUiFont(uiFont);
  }, [uiFont]);

  // Immediately size and reveal on first snapshot without waiting for rAF/ResizeObserver churn.
  useEffect(() => {
    if (!data || firstResizeSent.current) return;
    const node = rootRef.current;
    if (!node) return;
    firstResizeSent.current = true;
    const height = Math.ceil(node.getBoundingClientRect().height);
    if (height > 0) {
      lastHeight.current = height;
      void resizeWidget(height, true).catch(() => {
        void markWidgetReady().catch(() => undefined);
      });
    } else {
      void markWidgetReady().catch(() => undefined);
    }
  }, [data]);

  // Keep height synced for subsequent content changes.
  useEffect(() => {
    const node = rootRef.current;
    if (!node) return;
    let frame = 0;

    const observer = new ResizeObserver(() => {
      if (!hasDataRef.current) return;
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        const height = Math.ceil(node.getBoundingClientRect().height);
        if (height <= 0 || Math.abs(height - lastHeight.current) <= 1) return;
        lastHeight.current = height;
        void resizeWidget(height, false).catch(() => undefined);
      });
    });

    observer.observe(node);
    return () => {
      observer.disconnect();
      cancelAnimationFrame(frame);
    };
  }, []);

  const handleManualRefresh = useCallback(() => {
    void refresh();
  }, [refresh]);

  async function handleOpenDashboard() {
    try {
      await showMainWindow();
      await toggleWidget(false);
    } catch (err) {
      console.error("could not open dashboard", err);
    }
  }

  async function handleQuit() {
    try {
      await quitApp();
    } catch (err) {
      console.error("could not quit", err);
    }
  }

  const balance = data?.latestBalance ?? null;

  return (
    <div ref={rootRef} className="flex max-h-[900px] w-full p-2 pb-3">
      <div className="flex min-h-0 flex-1 flex-col overflow-hidden rounded-2xl border border-white/[0.1] bg-[#0a101a]/95 shadow-2xl backdrop-blur-xl">
        <header
          data-tauri-drag-region
          className="flex shrink-0 items-center justify-between border-b border-white/[0.06] px-4 py-2.5"
        >
          <div
            data-tauri-drag-region
            className="flex min-w-0 items-center gap-2"
          >
            <span data-tauri-drag-region>
              <Logo className="h-6 w-6 rounded-lg" />
            </span>
            <div className="min-w-0" data-tauri-drag-region>
              <p
                data-tauri-drag-region
                className="text-xs font-semibold tracking-tight text-white"
              >
                TokenFlow
              </p>
              <p
                data-tauri-drag-region
                className="flex items-center gap-1 text-[12px]"
              >
                <span
                  data-tauri-drag-region
                  className={classNames(
                    "h-1.5 w-1.5 rounded-full",
                    !data || data.proxy.enabledCount === 0
                      ? "bg-white/30"
                      : data.proxy.runningCount === data.proxy.enabledCount
                        ? "bg-success"
                        : data.proxy.runningCount > 0
                          ? "bg-warning"
                          : "bg-danger",
                  )}
                />
                {!data || data.proxy.enabledCount === 0
                  ? "Proxy disabled"
                  : data.proxy.enabledCount === 1 &&
                      data.proxy.runningCount === 1
                    ? "Proxy live"
                    : data.proxy.enabledCount >= 2 &&
                        data.proxy.runningCount === data.proxy.enabledCount
                      ? `${data.proxy.runningCount} proxies live`
                      : data.proxy.runningCount > 0
                        ? `${data.proxy.runningCount}/${data.proxy.enabledCount} proxies live`
                        : "Proxy offline"}
              </p>
            </div>
          </div>

          <div className="flex items-center gap-1.5">
            <button
              type="button"
              onClick={() => void handleManualRefresh()}
              disabled={refreshing}
              aria-label="Refresh widget data"
              title="Refresh usage and balance"
              className="grid h-6 w-6 place-items-center rounded-md text-muted transition-colors hover:bg-accent/80 hover:text-accent disabled:cursor-not-allowed disabled:opacity-40"
            >
              <Icon
                name="refresh"
                className={`h-3.5 w-3.5 ${refreshing ? "animate-spin" : ""}`}
              />
            </button>
            <button
              type="button"
              onClick={() => {
                void toggleWidget(false).catch((err) =>
                  console.error("could not hide widget", err),
                );
              }}
              aria-label="Hide widget"
              className="grid h-6 w-6 place-items-center rounded-md text-muted transition-colors hover:bg-white/[0.06] hover:text-muted"
            >
              <Icon name="x" className="h-3.5 w-3.5" />
            </button>
          </div>
        </header>

        <div className="flex min-h-0 flex-1 flex-col">
          {!data ? (
            <div className="flex flex-1 flex-col items-center justify-center gap-2 px-4 py-2.5">
              <div className="animate-pulse w-full space-y-3">
                <div className="h-3 w-16 rounded bg-white/[0.06]" />
                <div className="grid grid-cols-2 gap-3">
                  <div className="h-12 rounded bg-white/[0.06]" />
                  <div className="h-12 rounded bg-white/[0.04]" />
                </div>
                <div className="h-10 rounded bg-white/[0.03]" />
                <div className="h-9 rounded bg-white/[0.03]" />
              </div>
              <button
                type="button"
                onClick={() => void refresh()}
                className="text-[12px] text-accent hover:text-white"
              >
                Load usage
              </button>
            </div>
          ) : data ? (
            <>
              <div className="shrink-0 px-4 pt-2.5">
                <div className="flex items-center justify-between">
                  <p className="text-xs font-semibold uppercase tracking-[0.16em] text-muted">
                    Today
                  </p>
                  <span className="text-xs text-muted">
                    {formatNumber(data.totals.todayRequests)} requests
                  </span>
                </div>

                <div className="mt-1 grid grid-cols-2 gap-3">
                  <div>
                    <div className="flex items-center gap-1 text-[12px] text-muted/80">
                      <Icon name="arrow-down-left" className="h-3 w-3" />
                      Input
                    </div>
                    <p
                      className="mt-0.5 text-[20px] font-semibold leading-none tracking-tight text-white tabular-nums"
                      title="Uncached input tokens evaluated by the model"
                    >
                      {formatCompact(data.totals.todayNewInputTokens)}
                    </p>
                    <p
                      className="mt-0.5 text-[12px] text-muted"
                      title="Cached tokens from the most recent request today"
                    >
                      {formatCompact(data.totals.latestCachedInputTokens)}{" "}
                      Cached
                    </p>
                  </div>

                  <div>
                    <div className="flex items-center gap-1 text-[12px] text-muted/80">
                      <Icon name="arrow-up-right" className="h-3 w-3" />
                      Output
                    </div>
                    <p className="mt-0.5 text-[20px] font-semibold leading-none tracking-tight text-white tabular-nums">
                      {formatCompact(data.totals.todayOutputTokens)}
                    </p>
                    <p className="mt-0.5 text-[12px] text-muted">
                      Generated Tokens
                    </p>
                  </div>
                </div>

                <div className="mt-1 rounded-lg border border-white/[0.06] bg-white/[0.02] px-2.5 py-1">
                  <div className="flex items-center justify-between gap-2 text-[12px]">
                    <span className="text-muted">Cache hit</span>
                    <span className="text-ink">
                      {formatPercent(data.totals.todayCacheHitRate)} ·
                      token-weighted
                    </span>
                  </div>
                  <div className="mt-1.5 h-1.5 overflow-hidden rounded-full bg-white/[0.05]">
                    <div
                      className="h-full rounded-full bg-gradient-to-r from-accent to-data-cyan"
                      style={{
                        width: `${Math.min(
                          100,
                          Math.max(0, data.totals.todayCacheHitRate * 100),
                        )}%`,
                      }}
                    />
                  </div>
                </div>
              </div>

              <div className="widget-scroll min-h-0 flex-1 overflow-y-auto px-4 pb-2.5">
                {showDeepSeek ? (
                  <div className="mt-2 space-y-1.5 rounded-lg border border-white/[0.06] bg-white/[0.02] px-2.5 py-2">
                    <div className="flex items-baseline justify-between gap-2">
                      <span className="text-[14px] font-semibold text-ink">
                        DeepSeek
                      </span>
                      <span className="text-[20px] font-semibold leading-none tracking-tight text-accent-strong tabular-nums">
                        {balance
                          ? formatMoney(balance.totalBalance, balance.currency)
                          : "—"}
                      </span>
                    </div>
                    {balance?.peakBalance
                      ? (() => {
                          const cur = Number.parseFloat(balance.totalBalance);
                          const peak = Number.parseFloat(balance.peakBalance);
                          const valid =
                            Number.isFinite(cur) &&
                            Number.isFinite(peak) &&
                            peak > 0;
                          const pctLeft = valid
                            ? Math.min(100, Math.max(0, (cur / peak) * 100))
                            : 100;
                          const pctUsed = valid
                            ? Math.min(
                                100,
                                Math.max(0, ((peak - cur) / peak) * 100),
                              )
                            : 0;
                          return valid ? (
                            <div className="space-y-1">
                              <div className="h-1.5 w-full overflow-hidden rounded-full bg-white/[0.06]">
                                <div
                                  className="h-full rounded-full"
                                  style={{
                                    width: `${pctUsed}%`,
                                    background:
                                      "linear-gradient(90deg, #4D6BFE 0%, #7B93FF 100%)",
                                  }}
                                />
                              </div>
                              <p className="text-[11px] text-muted/90 tabular-nums">
                                {Math.round(pctUsed)}% used ·{" "}
                                {Math.round(pctLeft)}% left of{" "}
                                {formatMoney(peak.toFixed(2), balance.currency)}
                              </p>
                            </div>
                          ) : null;
                        })()
                      : null}
                    <div className="flex items-center justify-between gap-2 text-[12px] text-muted">
                      <span>
                        Granted{" "}
                        {balance?.grantedBalance
                          ? formatMoney(
                              balance.grantedBalance,
                              balance.currency,
                            )
                          : "—"}
                      </span>
                      <span>
                        Last top-up{" "}
                        {(balance?.peakBalance ?? balance?.toppedUpBalance)
                          ? formatMoney(
                              (balance?.peakBalance ??
                                balance?.toppedUpBalance)!,
                              balance!.currency,
                            )
                          : "—"}
                      </span>
                    </div>
                  </div>
                ) : null}

                {data.openrouterConfigured || data.openrouter ? (
                  <div className="mt-2">
                    <OpenRouterWidgetBlock snapshot={data.openrouter} />
                  </div>
                ) : null}

                {data.copilotBillingConfigured || data.copilotCredits ? (
                  <div className="mt-2">
                    <CopilotCreditsWidgetBlock
                      credits={data.copilotCredits}
                      plan={data.copilot?.plan ?? null}
                    />
                  </div>
                ) : null}

                {data.claude ? (
                  <div className="mt-2">
                    <ClaudeWidgetBlock claude={data.claude} />
                  </div>
                ) : null}

                {data.codex ? (
                  <div className="mt-2">
                    <CodexWidgetBlock codex={data.codex} />
                  </div>
                ) : null}

                {data.antigravity ? (
                  <div className="mt-2">
                    <AntigravityWidgetBlock antigravity={data.antigravity} />
                  </div>
                ) : null}

                {data.gemini ? (
                  <div className="mt-2">
                    <GeminiWidgetBlock gemini={data.gemini} />
                  </div>
                ) : null}

                {data.opencode ? (
                  <div className="mt-2">
                    <OpenCodeWidgetBlock
                      opencode={data.opencode}
                      credits={data.opencodeCredits ?? null}
                    />
                  </div>
                ) : null}

                {data.mistral || data.mistralBalance ? (
                  <div className="mt-2">
                    <MistralWidgetBlock
                      mistral={data.mistral}
                      balance={data.mistralBalance}
                    />
                  </div>
                ) : null}
              </div>
            </>
          ) : null}
        </div>

        <footer className="shrink-0 border-t border-white/[0.06] px-4 py-3">
          <div className="flex items-center justify-between gap-2">
            <button
              type="button"
              onClick={() => void handleOpenDashboard()}
              className="inline-flex items-center gap-1 rounded-md px-1.5 py-1 text-[12px] font-medium text-accent transition-colors:hover:bg-accent/80 hover:text-white"
            >
              Open TokenFlow
              <Icon name="arrow-up-right" className="h-3 w-3" />
            </button>
            <div className="flex items-center gap-2">
              <span
                className="text-[12px] text-muted"
                title={
                  data
                    ? `Updated ${formatRelative(data.generatedAt)}`
                    : undefined
                }
              >
                {data ? formatRelative(data.generatedAt) : ""}
              </span>
              <button
                type="button"
                onClick={() => void handleQuit()}
                className="inline-flex items-center gap-1 rounded-md px-1.5 py-1 text-[12px] text-muted transition-colors:hover:bg-danger/80 hover:text-danger"
              >
                <Icon name="power" className="h-3 w-3" />
                Quit
              </button>
            </div>
          </div>
        </footer>
      </div>
    </div>
  );
}
