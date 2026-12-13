import type { ReactNode } from "react";
import { Icon, type IconName } from "../Icons";

export function Section({
  title,
  description,
  icon,
  iconTileClassName = "bg-white/[0.04] text-slate-400 ring-white/[0.06]",
  action,
  children,
}: {
  title: string;
  description: string;
  icon: IconName;
  /** Tile tint for the section icon; defaults to the neutral chrome tile.
   * Brand sections pass the same tile treatment as their Dashboard cards. */
  iconTileClassName?: string;
  action?: ReactNode;
  children: ReactNode;
}) {
  return (
    <section className="card p-5">
      <div className="flex items-start gap-3 border-b border-white/[0.05] pb-4">
        <span
          className={`grid h-12 w-12 shrink-0 place-items-center rounded-xl ring-1 self-center ${iconTileClassName}`}
        >
          <Icon name={icon} className="h-8 w-8" />
        </span>
        <div className="min-w-0 flex-1">
          <h2 className="text-sm font-semibold text-slate-200">{title}</h2>
          <p className="mt-1 text-xs leading-relaxed text-slate-500">
            {description}
          </p>
        </div>
        {action}
      </div>
      <div className="pt-4">{children}</div>
    </section>
  );
}
