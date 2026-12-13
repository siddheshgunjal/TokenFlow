import { classNames } from "../../lib/format";
import type { StatusTone } from "../../lib/settingsStatus";

const TONE_CLASSES: Record<StatusTone, { pill: string; dot: string }> = {
  success: {
    pill: "border-success/25 bg-success/10 text-success",
    dot: "bg-success shadow-[0_0_6px_rgba(34,197,95,0.65)]",
  },
  warning: {
    pill: "border-warning/25 bg-warning/10 text-warning",
    dot: "bg-warning",
  },
  danger: {
    pill: "border-danger/25 bg-danger/10 text-danger",
    dot: "bg-danger",
  },
  muted: {
    pill: "border-white/10 bg-white/[0.04] text-muted",
    dot: "bg-white/30",
  },
};

export function StatusPill({
  tone,
  label,
  className,
}: {
  tone: StatusTone;
  label: string;
  className?: string;
}) {
  const styles = TONE_CLASSES[tone];
  return (
    <span
      className={classNames(
        "inline-flex items-center gap-1.5 rounded-full border px-2 py-0.5 text-[11px] font-medium",
        styles.pill,
        className,
      )}
      title={label}
    >
      <span className={classNames("h-1.5 w-1.5 rounded-full", styles.dot)} />
      {label}
    </span>
  );
}
