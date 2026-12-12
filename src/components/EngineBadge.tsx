export function formatEngineLabel(engine: string): string {
  const normalized = engine.trim().toLowerCase();
  if (normalized === "ollama") return "Ollama";
  if (normalized === "radiance") return "Radiance";
  if (normalized === "llamacpp") return "llama.cpp";
  return engine ? engine.charAt(0).toUpperCase() + engine.slice(1) : "Local";
}

export function EngineBadge({ engine }: { engine: string }) {
  const normalized = engine.trim().toLowerCase();
  const tone =
    normalized === "llamacpp"
      ? "border-orange-400/20 bg-orange-400/10 text-orange-300/90"
      : normalized === "radiance"
        ? "border-sky-400/20 bg-sky-400/10 text-sky-300/90"
        : normalized === "ollama"
          ? "border-teal-400/20 bg-teal-400/10 text-teal-300/90"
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
