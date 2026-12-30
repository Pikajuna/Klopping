interface SwitchProps {
  on: boolean;
  label: string;
  onToggle: (next: boolean) => void;
  disabled?: boolean;
}

/** On/off switch. Pair it with visible text; `label` is what screen readers announce. */
export function Switch({ on, label, onToggle, disabled }: SwitchProps) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={on}
      aria-label={label}
      disabled={disabled}
      className="switch"
      onClick={() => onToggle(!on)}
    >
      <span className="switch-thumb" aria-hidden="true" />
    </button>
  );
}

interface ToggleRowProps {
  label: string;
  hint: string;
  on: boolean;
  onToggle: (next: boolean) => void;
}

/** Settings row with a label, a short explanation and a switch on the right. */
export function ToggleRow({ label, hint, on, onToggle }: ToggleRowProps) {
  return (
    <div className="pref-row pref-row--toggle">
      <div className="pref-label-group">
        <span className="pref-label">{label}</span>
        <span className="pref-hint">{hint}</span>
      </div>
      <Switch on={on} label={label} onToggle={onToggle} />
    </div>
  );
}
