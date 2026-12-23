import type { ReactNode } from "react";

import { classNames } from "../../lib/format";

/**
 * Whether a credential Save action is allowed. Save is enabled only when no
 * credential is configured yet and the user has entered a non-empty value.
 */
export function credentialCanSave({
  saving,
  hasCredential,
  hasInput,
}: {
  saving: boolean;
  hasCredential: boolean;
  hasInput: boolean;
}): boolean {
  return !saving && !hasCredential && hasInput;
}

/**
 * Shared Save/Remove pair for every Frontier credential field.
 *
 * Visuals mirror DeepSeek/OpenRouter (primary "Save key" + secondary
 * "Remove"). Behavior:
 * - credential configured: Save disabled, Remove enabled;
 * - no credential and no input: both disabled;
 * - no credential and typed input: Save enabled, Remove disabled.
 */
export function CredentialActions({
  saving,
  hasCredential,
  hasInput,
  onSave,
  onRemove,
}: {
  saving: boolean;
  hasCredential: boolean;
  hasInput: boolean;
  onSave: () => void;
  onRemove: () => void;
}) {
  return (
    <div className="flex gap-2">
      <button
        type="button"
        onClick={onSave}
        disabled={!credentialCanSave({ saving, hasCredential, hasInput })}
        className="btn-primary"
      >
        {saving ? "Saving…" : "Save key"}
      </button>
      <button
        type="button"
        onClick={onRemove}
        disabled={saving || !hasCredential}
        className="btn-secondary"
      >
        Remove
      </button>
    </div>
  );
}

/**
 * Standard label + password input + Save/Remove layout used by all Frontier
 * credential fields, so providers cannot drift apart visually or
 * behaviorally. Enter saves only when the Save button is enabled.
 */
export function CredentialField({
  label,
  value,
  onChange,
  placeholder,
  saving,
  hasCredential,
  onSave,
  onRemove,
  hint,
  className,
}: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  placeholder: string;
  saving: boolean;
  hasCredential: boolean;
  onSave: () => void;
  onRemove: () => void;
  hint?: ReactNode;
  className?: string;
}) {
  const hasInput = value.trim().length > 0;
  const save = () => {
    if (credentialCanSave({ saving, hasCredential, hasInput })) {
      onSave();
    }
  };

  return (
    <div className={classNames("mt-4", className)}>
      <div className="grid gap-4 sm:grid-cols-[1fr_auto] sm:items-end">
        <label className="block">
          <span className="label">{label}</span>
          <input
            type="password"
            className="input mt-2"
            value={value}
            onChange={(event) => onChange(event.target.value)}
            onKeyDown={(event) => {
              if (event.key !== "Enter") return;
              event.preventDefault();
              save();
            }}
            placeholder={placeholder}
            autoComplete="off"
            spellCheck={false}
          />
        </label>
        <CredentialActions
          saving={saving}
          hasCredential={hasCredential}
          hasInput={hasInput}
          onSave={save}
          onRemove={onRemove}
        />
      </div>
      {hint ? (
        <p className="mt-2 text-[11px] leading-relaxed text-slate-600">
          {hint}
        </p>
      ) : null}
    </div>
  );
}