import type { ReactNode } from "react";
import { classNames } from "../../lib/format";
import { Icon, type IconName } from "../Icons";

/**
 * Single collapsed provider card. The header carries only the icon, name,
 * status, and chevron; the enable switch lives in the panel body so the
 * header stays a single accessible button.
 */
export function ProviderAccordion({
  id,
  title,
  icon,
  iconTileClassName,
  status,
  expanded,
  onToggle,
  children,
}: {
  id: string;
  title: string;
  icon: IconName;
  iconTileClassName: string;
  status: ReactNode;
  expanded: boolean;
  onToggle: () => void;
  children: ReactNode;
}) {
  const panelId = `provider-panel-${id}`;
  return (
    <div
      className={classNames(
        "overflow-hidden rounded-xl border transition-colors",
        expanded
          ? "border-white/[0.12] bg-white/[0.03]"
          : "border-white/[0.06] bg-white/[0.015] hover:bg-white/[0.025]",
      )}
    >
      <button
        type="button"
        onClick={onToggle}
        aria-expanded={expanded}
        aria-controls={panelId}
        className="flex w-full items-center gap-3 px-4 py-3.5 text-left"
      >
        <span
          className={classNames(
            "grid h-10 w-10 shrink-0 place-items-center rounded-lg",
            iconTileClassName,
          )}
        >
          <Icon name={icon} className="h-6 w-6" />
        </span>
        <span className="min-w-0 flex-1 truncate text-sm font-medium text-white">
          {title}
        </span>
        <span className="shrink-0">{status}</span>
        <Icon
          name="chevron-right"
          className={classNames(
            "h-4 w-4 shrink-0 text-muted transition-transform duration-200",
            expanded && "rotate-90",
          )}
        />
      </button>

      {expanded ? (
        <div
          id={panelId}
          role="region"
          aria-label={title}
          className="border-t border-white/[0.06] p-4"
        >
          {children}
        </div>
      ) : null}
    </div>
  );
}
