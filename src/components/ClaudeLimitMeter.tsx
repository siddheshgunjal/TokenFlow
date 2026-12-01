import type { LimitWindow } from "../lib/types";
import { LimitMeter } from "./LimitMeter";

interface ClaudeLimitMeterProps {
  label: string;
  window: LimitWindow;
  isWeekly?: boolean;
  estimated?: boolean;
  compact?: boolean;
}

export function ClaudeLimitMeter({
  label,
  window,
  isWeekly = false,
  estimated = false,
  compact = false,
}: ClaudeLimitMeterProps) {
  return (
    <LimitMeter
      label={label}
      window={window}
      isWeekly={isWeekly}
      estimated={estimated}
      compact={compact}
      brand="claude"
    />
  );
}
