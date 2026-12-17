import type { ReactNode } from "react";

/**
 * Compact section header for the dashboard's provider strips: an uppercase
 * eyebrow label with a right-aligned live summary. Used above the balance
 * tab strip and the coding-agent (usage limit) tab strip so the two
 * look-alike strips are self-describing.
 */
export function SectionHeader({
  title,
  context,
}: {
  title: string;
  /** Right-aligned live summary, e.g. "4 sources · $38.20 total". */
  context: ReactNode;
}) {
  return (
    <div className="flex items-baseline justify-between gap-2 px-0.5">
      <span className="text-[13px] font-semibold uppercase tracking-[0.16em] text-muted">
        {title}
      </span>
      <span className="text-[12px] tabular-nums text-muted">{context}</span>
    </div>
  );
}
