export function Toggle({
  label,
  description,
  checked,
  onChange,
  disabled = false,
}: {
  label: string;
  description: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
  disabled?: boolean;
}) {
  return (
    <div
      className={`flex items-start justify-between gap-6 py-3.5 ${
        disabled ? "opacity-60" : ""
      }`}
    >
      <div>
        <p className="text-sm text-slate-300">{label}</p>
        <p className="mt-0.5 text-xs leading-relaxed text-slate-500">
          {description}
        </p>
      </div>
      <button
        type="button"
        role="switch"
        aria-checked={checked}
        disabled={disabled}
        onClick={() => onChange(!checked)}
        className={`relative mt-0.5 h-6 w-11 shrink-0 appearance-none rounded-full border transition-colors duration-200 will-change-transform ${
          disabled ? "cursor-not-allowed" : ""
        } ${
          checked
            ? "border-accent/50 bg-accent"
            : "border-white/10 bg-white/[0.06] hover:bg-white/[0.10]"
        }`}
      >
        <span
          className={`absolute left-[2px] top-[2px] h-[18px] w-[18px] rounded-full bg-white shadow-sm transition-transform duration-200 ease-out will-change-transform ${
            checked ? "translate-x-[20px]" : "translate-x-0"
          }`}
        />
      </button>
    </div>
  );
}
