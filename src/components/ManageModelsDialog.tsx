import { useState, useEffect, useCallback, useMemo } from "react";
import { createPortal } from "react-dom";
import { formatNumber, formatRelative } from "../lib/format";
import { getModelCatalog, deleteModelData, mergeModels } from "../lib/api";
import type { ModelCatalogEntry, ModelRef } from "../lib/types";
import { EngineBadge, formatEngineLabel } from "./EngineBadge";
import { Icon } from "./Icons";
import { SelectDropdown, type SelectGroup } from "./SelectDropdown";

function entryKey(m: { engine: string; model: string }): string {
  return `${m.engine}\0${m.model}`;
}

function parseEntryKey(key: string): ModelRef {
  const sep = key.indexOf("\0");
  if (sep === -1) return { engine: "ollama", model: key };
  return { engine: key.slice(0, sep), model: key.slice(sep + 1) };
}

interface ManageModelsDialogProps {
  open: boolean;
  onClose: () => void;
  onCompleted: (message: string) => void;
  onModelsChanged: () => void;
}

type Phase = "select" | "delete" | "merge";

export function ManageModelsDialog({
  open,
  onClose,
  onCompleted,
  onModelsChanged,
}: ManageModelsDialogProps) {
  const [catalog, setCatalog] = useState<ModelCatalogEntry[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [search, setSearch] = useState("");
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [phase, setPhase] = useState<Phase>("select");
  const [targetChoice, setTargetChoice] = useState<string>("");
  const [newTarget, setNewTarget] = useState("");
  const [targetEngine, setTargetEngine] = useState("ollama");
  const [pending, setPending] = useState(false);

  useEffect(() => {
    if (open) {
      // Reset state
      setSearch("");
      setSelected(new Set());
      setPhase("select");
      setError(null);
      setTargetChoice("");
      setNewTarget("");
      setPending(false);

      // Fetch catalog
      setLoading(true);
      getModelCatalog()
        .then(setCatalog)
        .catch((err) => setError(err.message))
        .finally(() => setLoading(false));
    }
  }, [open]);

  const handleClose = useCallback(() => {
    if (!pending) {
      onClose();
    }
  }, [onClose, pending]);

  // Close on Escape, but never while a mutation is in flight.
  useEffect(() => {
    if (!open) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !pending) {
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, pending, onClose]);

  const toggleSelection = (key: string) => {
    const next = new Set(selected);
    if (next.has(key)) {
      next.delete(key);
    } else {
      next.add(key);
    }
    setSelected(next);
  };

  const selectAllVisible = () => {
    const visibleKeys = filteredCatalog.map(entryKey);
    if (selected.size === visibleKeys.length) {
      setSelected(new Set());
    } else {
      setSelected(new Set(visibleKeys));
    }
  };

  const clearSelection = () => setSelected(new Set());

  const filteredCatalog = useMemo(() => {
    const q = search.trim().toLowerCase();
    if (!q) return catalog;
    return catalog.filter(
      (m) =>
        m.model.toLowerCase().includes(q) ||
        m.engine.toLowerCase().includes(q) ||
        formatEngineLabel(m.engine).toLowerCase().includes(q),
    );
  }, [catalog, search]);

  // Enter the merge phase, defaulting the target to the selected entry with
  // the highest all-time token total so a two-click merge is possible.
  const goToMerge = useCallback(() => {
    const candidates = catalog
      .filter((m) => selected.has(entryKey(m)))
      .sort((a, b) => b.tokensTotal - a.tokensTotal);
    const primary = candidates[0];
    setTargetChoice(primary ? entryKey(primary) : "");
    setTargetEngine(primary?.engine ?? "ollama");
    setNewTarget("");
    setPhase("merge");
  }, [catalog, selected]);

  const handleConfirmDelete = async () => {
    const modelsToDelete = Array.from(selected).map(parseEntryKey);
    setPending(true);
    setError(null);

    try {
      const result = await deleteModelData(modelsToDelete);
      onCompleted(
        `Deleted ${result.rowsAffected} requests across ${result.models.length} model(s).`,
      );
      onModelsChanged();
      onClose();
    } catch (err: any) {
      setError(err.message);
    } finally {
      setPending(false);
    }
  };

  const handleConfirmMerge = async () => {
    const targetRef: ModelRef | null =
      targetChoice === "__new__"
        ? newTarget.trim()
          ? { engine: targetEngine, model: newTarget.trim() }
          : null
        : targetChoice
          ? parseEntryKey(targetChoice)
          : null;
    if (!targetRef) return;

    const targetKey = entryKey(targetRef);
    const effectiveSources = Array.from(selected)
      .filter((key) => key !== targetKey)
      .map(parseEntryKey);
    if (effectiveSources.length === 0) return;

    setPending(true);
    setError(null);

    try {
      const result = await mergeModels(effectiveSources, targetRef);
      onCompleted(
        `Merged ${result.models.length} model(s) into ${result.target ? `${result.target.model} (${formatEngineLabel(result.target.engine)})` : targetRef.model} (${result.rowsAffected} requests relabeled).`,
      );
      onModelsChanged();
      onClose();
    } catch (err: any) {
      setError(err.message);
    } finally {
      setPending(false);
    }
  };

  if (!open) return null;

  // Calculate totals for the footer and the merge summary.
  const selectedEntries = catalog.filter((m) => selected.has(entryKey(m)));
  const selectedCount = selected.size;
  const selectedRequests = selectedEntries.reduce(
    (sum, m) => sum + m.requestsTotal,
    0,
  );
  const selectedTokens = selectedEntries.reduce(
    (sum, m) => sum + m.tokensTotal,
    0,
  );
  const selectedEngines = Array.from(
    new Set(selectedEntries.map((m) => m.engine)),
  );

  // The target as it will actually be applied.
  const effectiveTargetRef: ModelRef | null =
    targetChoice === "__new__"
      ? newTarget.trim()
        ? { engine: targetEngine, model: newTarget.trim() }
        : null
      : targetChoice
        ? parseEntryKey(targetChoice)
        : null;
  const effectiveTargetKey = effectiveTargetRef
    ? entryKey(effectiveTargetRef)
    : "";
  const effectiveCount = Array.from(selected).filter(
    (key) => key !== effectiveTargetKey,
  ).length;
  const effectiveRequests = catalog
    .filter(
      (m) => selected.has(entryKey(m)) && entryKey(m) !== effectiveTargetKey,
    )
    .reduce((sum, m) => sum + m.requestsTotal, 0);
  const effectiveTokens = catalog
    .filter(
      (m) => selected.has(entryKey(m)) && entryKey(m) !== effectiveTargetKey,
    )
    .reduce((sum, m) => sum + m.tokensTotal, 0);

  // Target dropdown: every recorded (model, engine), followed by a "new name" option.
  const targetGroups: SelectGroup[] = [
    {
      label: "Existing models",
      options: catalog.map((m) => ({
        value: entryKey(m),
        label: `${m.model} (${formatEngineLabel(m.engine)})`,
      })),
    },
    {
      label: "New",
      options: [{ value: "__new__", label: "New model name…" }],
    },
  ];

  return createPortal(
    <div
      role="dialog"
      aria-modal="true"
      aria-labelledby="manage-models-title"
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4 backdrop-blur-sm"
      onClick={(e) => e.target === e.currentTarget && handleClose()}
    >
      <div className="card w-full max-w-3xl max-h-[85vh] flex flex-col overflow-hidden shadow-2xl">
        {/* Header */}
        <div className="flex items-center justify-between border-b border-white/5 p-4">
          <div>
            <h2 id="manage-models-title" className="text-lg font-semibold">
              Manage models
            </h2>
            <p className="text-sm text-white/50">
              Delete or merge recorded usage. These actions affect TokenFlow
              history only, not the models installed in your local runtime.
            </p>
          </div>
          <button
            onClick={handleClose}
            disabled={pending}
            className="rounded-full p-1 hover:bg-white/10 disabled:opacity-50"
            aria-label="Close"
          >
            <Icon name="x" />
          </button>
        </div>

        {/* Content Area */}
        <div className="flex-1 overflow-y-auto p-4">
          {error && (
            <div className="mb-4 rounded-md bg-red-500/20 p-3 text-sm text-red-400 border border-red-500/30">
              {error}
            </div>
          )}

          {loading ? (
            <div className="flex h-48 items-center justify-center text-white/50">
              <div className="animate-spin">
                <Icon name="refresh" className="h-6 w-6" />
              </div>
            </div>
          ) : phase === "select" ? (
            <>
              {/* Select Phase */}
              <div className="mb-4 flex flex-col gap-2">
                <div className="relative">
                  <div className="absolute left-3 top-1/2 -translate-y-1/2 text-white/30">
                    <Icon name="settings" className="h-4 w-4" />
                  </div>
                  <input
                    type="text"
                    placeholder="Search models or engines..."
                    className="w-full rounded-md border border-white/10 bg-white/5 pl-10 pr-4 py-2 text-sm focus:outline-none focus:ring-2 focus:ring-blue-500/50"
                    value={search}
                    onChange={(e) => setSearch(e.target.value)}
                  />
                </div>
              </div>

              <div className="overflow-hidden rounded-md border border-white/10">
                <table className="w-full text-left text-sm">
                  <thead className="bg-white/5 text-white/50">
                    <tr>
                      <th className="px-4 py-2 w-10"></th>
                      <th className="px-4 py-2">Model</th>
                      <th className="px-4 py-2 text-right">Requests</th>
                      <th className="px-4 py-2 text-right">Tokens</th>
                      <th className="px-4 py-2 text-right">Last used</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-white/5">
                    {filteredCatalog.length > 0 ? (
                      filteredCatalog.map((m) => {
                        const key = entryKey(m);
                        return (
                          <tr
                            key={key}
                            className="hover:bg-white/5 cursor-pointer transition-colors"
                            onClick={() => toggleSelection(key)}
                          >
                            <td
                              className="px-4 py-2"
                              onClick={(e) => e.stopPropagation()}
                            >
                              <input
                                type="checkbox"
                                className="h-4 w-4 rounded border-white/10 bg-white/5 text-blue-600 focus:ring-blue-500"
                                checked={selected.has(key)}
                                onChange={() => toggleSelection(key)}
                              />
                            </td>
                            <td
                              className="px-4 py-2 max-w-[320px]"
                              title={m.model}
                            >
                              <div className="flex min-w-0 items-center gap-2">
                                <span className="truncate font-mono">
                                  {m.model}
                                </span>
                                <EngineBadge engine={m.engine} />
                              </div>
                            </td>
                            <td className="px-4 py-2 text-right">
                              <div>{formatNumber(m.requestsTotal)}</div>
                              <div className="text-[10px] text-white/30">
                                30d: {formatNumber(m.requestsRecent)}
                              </div>
                            </td>
                            <td className="px-4 py-2 text-right">
                              <div>{formatNumber(m.tokensTotal)}</div>
                              <div className="text-[10px] text-white/30">
                                30d: {formatNumber(m.tokensRecent)}
                              </div>
                            </td>
                            <td className="px-4 py-2 text-right text-white/50">
                              {formatRelative(m.lastSeenAt)}
                            </td>
                          </tr>
                        );
                      })
                    ) : (
                      <tr>
                        <td
                          colSpan={5}
                          className="px-4 py-8 text-center text-white/30"
                        >
                          {search
                            ? "No models match your search."
                            : "No model usage recorded yet."}
                        </td>
                      </tr>
                    )}
                  </tbody>
                </table>
              </div>

              {filteredCatalog.length > 0 && (
                <div className="mt-3 flex items-center justify-between text-xs text-white/30">
                  <div className="flex gap-3">
                    <button
                      onClick={selectAllVisible}
                      className="hover:text-white"
                    >
                      Select all visible
                    </button>
                    <button
                      onClick={clearSelection}
                      className="hover:text-white"
                    >
                      Clear
                    </button>
                  </div>
                </div>
              )}
            </>
          ) : phase === "delete" ? (
            <div className="space-y-4">
              <h3 className="text-lg font-semibold">
                Delete usage for {selectedCount} models?
              </h3>
              <div className="max-h-48 overflow-y-auto rounded-md border border-white/10 bg-white/5 p-2 space-y-1">
                {Array.from(selected)
                  .slice(0, 8)
                  .map((key) => {
                    const ref = parseEntryKey(key);
                    return (
                      <div
                        key={key}
                        className="flex items-center gap-2 text-sm font-mono truncate px-2 py-1"
                      >
                        <span className="truncate">{ref.model}</span>
                        <EngineBadge engine={ref.engine} />
                      </div>
                    );
                  })}
                {selected.size > 8 && (
                  <div className="text-sm text-white/30 px-2 py-1">
                    +{selected.size - 8} more
                  </div>
                )}
              </div>
              <p className="text-sm text-white/60">
                This permanently removes{" "}
                <span className="text-red-400 font-semibold">
                  {formatNumber(selectedRequests)} requests
                </span>{" "}
                and{" "}
                <span className="text-red-400 font-semibold">
                  {formatNumber(selectedTokens)} tokens
                </span>{" "}
                across all history. Dashboard totals, streak, heatmap, and day
                details will be recalculated. It does not delete the model from
                your local runtime. This cannot be undone.
              </p>
              <div className="flex gap-3 pt-4">
                <button
                  onClick={() => setPhase("select")}
                  className="flex-1 rounded-md border border-white/10 py-2 text-sm hover:bg-white/5"
                >
                  Back
                </button>
                <button
                  onClick={handleConfirmDelete}
                  disabled={pending}
                  className="flex-1 rounded-md bg-red-500/20 py-2 text-sm font-semibold text-red-400 border border-red-500/30 hover:bg-red-500/30 disabled:opacity-50"
                >
                  {pending ? "Applying..." : "Delete permanently"}
                </button>
              </div>
            </div>
          ) : (
            <div className="space-y-6">
              <h3 className="text-lg font-semibold">
                Merge {selectedCount} models into
              </h3>

              <div className="space-y-2">
                <label className="text-xs text-white/40 uppercase tracking-wider font-medium">
                  Target model
                </label>
                <div className="flex flex-col gap-3">
                  <div>
                    <SelectDropdown
                      value={targetChoice || ""}
                      onChange={(value) => {
                        setTargetChoice(value);
                        setNewTarget("");
                      }}
                      ariaLabel="Target model"
                      groups={targetGroups}
                      menuSide="down"
                      minWidth="12rem"
                      maxHeight="280px"
                    />
                  </div>

                  {targetChoice === "__new__" && (
                    <div className="flex flex-col gap-2 sm:flex-row">
                      <input
                        type="text"
                        placeholder="Enter new name..."
                        className="flex-1 rounded-md border border-white/10 bg-white/5 p-2 text-sm focus:outline-none focus:ring-2 focus:ring-blue-500/50"
                        value={newTarget}
                        onChange={(e) => setNewTarget(e.target.value)}
                      />
                      {selectedEngines.length > 1 && (
                        <SelectDropdown
                          value={targetEngine}
                          onChange={setTargetEngine}
                          ariaLabel="Target engine"
                          groups={[
                            {
                              label: "Target engine",
                              options: selectedEngines.map((eng) => ({
                                value: eng,
                                label: formatEngineLabel(eng),
                              })),
                            },
                          ]}
                          menuSide="down"
                          minWidth="8rem"
                        />
                      )}
                    </div>
                  )}
                </div>
                <p className="text-xs text-white/40">
                  Choose an existing model or enter a new name. If you enter a
                  new name, this is a rename.
                </p>
              </div>

              <div className="rounded-md bg-blue-500/10 p-3 text-xs text-blue-300/80 border border-blue-500/20">
                <p className="font-semibold mb-1">Summary:</p>
                <ul className="list-disc list-inside space-y-1">
                  <li>
                    {formatNumber(effectiveRequests)} requests and{" "}
                    {formatNumber(effectiveTokens)} tokens will be relabeled and
                    combined.
                  </li>
                  <li>Dashboard totals stay the same.</li>
                  <li>This cannot be undone.</li>
                </ul>
                {effectiveTargetRef &&
                  !selected.has(effectiveTargetKey) &&
                  catalog.some((m) => entryKey(m) === effectiveTargetKey) && (
                    <p className="mt-2 text-blue-300/70">
                      {effectiveTargetRef.model} (
                      {formatEngineLabel(effectiveTargetRef.engine)}) already
                      exists and is not selected; its usage will be combined
                      into the result.
                    </p>
                  )}
              </div>

              <div className="flex gap-3 pt-4">
                <button
                  onClick={() => setPhase("select")}
                  className="whitespace-nowrap flex-1 rounded-md border border-white/10 py-2 text-sm hover:bg-white/5"
                >
                  Back
                </button>
                <button
                  onClick={handleConfirmMerge}
                  disabled={
                    pending || !effectiveTargetRef || effectiveCount === 0
                  }
                  className="whitespace-nowrap flex-1 rounded-md bg-blue-500/20 py-2 text-sm font-semibold text-blue-400 border border-blue-500/30 hover:bg-blue-500/30 disabled:opacity-50"
                >
                  {pending ? "Applying…" : "Merge"}
                </button>
              </div>
            </div>
          )}
        </div>

        {/* Footer */}
        {phase === "select" && (
          <div className="flex flex-col gap-3 border-t border-white/5 p-4">
            <div className="text-sm text-white/40">
              {selectedCount > 0 ? (
                <>
                  <span className="font-medium text-white/80">
                    {selectedCount} selected
                  </span>
                  <span className="mx-2">·</span>
                  <span>{formatNumber(selectedRequests)} requests</span>
                  <span className="mx-2">·</span>
                  <span>{formatNumber(selectedTokens)} tokens (all time)</span>
                </>
              ) : (
                "No models selected"
              )}
            </div>
            <div className="flex flex-wrap justify-end gap-3">
              <button
                onClick={handleClose}
                className="whitespace-nowrap rounded-md px-4 py-2 text-sm font-medium text-white/60 hover:bg-white/5 hover:text-white"
              >
                Close
              </button>
              <button
                onClick={() => setPhase("delete")}
                disabled={selectedCount === 0}
                className="whitespace-nowrap rounded-md bg-red-500/10 px-4 py-2 text-sm font-semibold text-red-400 hover:bg-red-500/20 disabled:opacity-30"
              >
                Delete usage
              </button>
              <button
                onClick={goToMerge}
                disabled={selectedCount === 0}
                className="whitespace-nowrap rounded-md bg-blue-500/10 px-4 py-2 text-sm font-semibold text-blue-400 hover:bg-blue-500/20 disabled:opacity-30"
              >
                Merge…
              </button>
            </div>
          </div>
        )}
      </div>
    </div>,
    document.body,
  );
}
