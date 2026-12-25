import { motion } from "motion/react";
import { useRef, type KeyboardEvent } from "react";
import { EASE } from "../motion";

export interface TabDef<T extends string> {
  id: T;
  label: string;
}

export const tabId = (base: string, id: string) => `${base}-tab-${id}`;
export const panelId = (base: string, id: string) => `${base}-panel-${id}`;

/** A segmented control with a sliding charcoal indicator. Arrow keys move between tabs. */
export function Tabs<T extends string>({
  base,
  label,
  tabs,
  active,
  onChange,
}: {
  base: string;
  label: string;
  tabs: TabDef<T>[];
  active: T;
  onChange: (id: T) => void;
}) {
  const refs = useRef<(HTMLButtonElement | null)[]>([]);

  const onKeyDown = (e: KeyboardEvent, i: number) => {
    const n = tabs.length;
    const next = e.key === "ArrowRight" ? (i + 1) % n : e.key === "ArrowLeft" ? (i - 1 + n) % n : e.key === "Home" ? 0 : e.key === "End" ? n - 1 : -1;
    if (next < 0) return;
    e.preventDefault();
    onChange(tabs[next].id);
    refs.current[next]?.focus();
  };

  return (
    <div className="tabs" role="tablist" aria-label={label}>
      {tabs.map((t, i) => {
        const selected = t.id === active;
        return (
          <button
            key={t.id}
            ref={(el) => {
              refs.current[i] = el;
            }}
            id={tabId(base, t.id)}
            type="button"
            role="tab"
            className="tab"
            aria-selected={selected}
            aria-controls={panelId(base, t.id)}
            tabIndex={selected ? 0 : -1}
            onClick={() => onChange(t.id)}
            onKeyDown={(e) => onKeyDown(e, i)}
          >
            {selected && (
              <motion.span layoutId={`${base}-indicator`} className="tab-indicator" transition={{ duration: 0.35, ease: EASE }} />
            )}
            <span className="tab-label">{t.label}</span>
          </button>
        );
      })}
    </div>
  );
}
