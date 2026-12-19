export function formatEngineLabel(engine: string): string {
  const normalized = engine.trim().toLowerCase();
  if (normalized === "ollama") return "Ollama";
  if (normalized === "radiance") return "Radiance";
  if (normalized === "llamacpp") return "llama.cpp";
  if (normalized === "vllm") return "vLLM";
  if (normalized === "strata") return "Strata";
  if (normalized === "magnitude") return "Magnitude";
  if (normalized === "moltra") return "Moltra";
  return engine ? engine.charAt(0).toUpperCase() + engine.slice(1) : "Local";
}

export function EngineBadge({ engine }: { engine: string }) {
  const normalized = engine.trim().toLowerCase();
  const tone =
    normalized === "magnitude"
      ? "border-[#384963]/60 bg-[#18212F] text-slate-100"
      : normalized === "moltra"
        ? "border-[#E07A47]/35 bg-[#E07A47]/10 text-[#F4B055]"
        : normalized === "strata"
          ? "border-emerald-400/25 bg-emerald-400/10 text-emerald-300/90"
          : normalized === "vllm"
            ? "border-amber-400/20 bg-amber-400/10 text-amber-300/90"
            : normalized === "llamacpp"
              ? "border-orange-400/20 bg-orange-400/10 text-orange-300/90"
              : normalized === "radiance"
                ? "border-red-500/25 bg-red-500/10 text-red-300/90"
                : normalized === "ollama"
                  ? "border-white/15 bg-white/[0.06] text-white/80"
                  : "border-white/10 bg-white/[0.04] text-muted";

  return (
    <span
      className={`inline-flex shrink-0 items-center rounded border px-1.5 py-0.5 font-sans text-[10px] font-medium leading-none ${tone}`}
      title={`Served via ${formatEngineLabel(engine)}`}
    >
      {formatEngineLabel(engine)}
    </span>
  );
}
