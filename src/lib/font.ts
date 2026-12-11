import type { UiFont } from "./types";

export const DEFAULT_UI_FONT: UiFont = "inter";

/** Options shown in Settings → Appearance. */
export const UI_FONT_OPTIONS: Array<{ value: UiFont; label: string }> = [
  { value: "inter", label: "Inter" },
  { value: "manrope", label: "Manrope" },
  { value: "geist", label: "Geist Sans" },
  { value: "plex", label: "IBM Plex Sans" },
  { value: "system", label: "System Font" },
];

/**
 * Mirrors the `--font-ui` values in `src/styles.css`. Used for the Settings
 * preview, where the choice is shown before it is saved.
 */
export const UI_FONT_STACKS: Record<UiFont, string> = {
  manrope:
    '"Manrope", ui-sans-serif, system-ui, -apple-system, "Segoe UI", sans-serif',
  inter:
    '"Inter", ui-sans-serif, system-ui, -apple-system, "Segoe UI", sans-serif',
  geist:
    '"Geist", ui-sans-serif, system-ui, -apple-system, "Segoe UI", sans-serif',
  plex: '"IBM Plex Sans", ui-sans-serif, system-ui, -apple-system, "Segoe UI", sans-serif',
  system: 'ui-sans-serif, system-ui, -apple-system, "Segoe UI", sans-serif',
};

export function normalizeUiFont(value: string | null | undefined): UiFont {
  return value === "manrope" ||
    value === "inter" ||
    value === "geist" ||
    value === "plex" ||
    value === "system"
    ? value
    : DEFAULT_UI_FONT;
}

export function uiFontStack(value: string | null | undefined): string {
  return UI_FONT_STACKS[normalizeUiFont(value)];
}

/**
 * Applies the chosen typeface to the whole document. `styles.css` maps the
 * `data-font` attribute to the matching `--font-ui` stack, so body text and
 * every `font-sans` utility switch together.
 */
export function applyUiFont(value: string | null | undefined): void {
  document.documentElement.dataset.font = normalizeUiFont(value);
}
