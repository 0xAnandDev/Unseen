import type { ReactNode } from "react";

/** One answer in a `.choices` list: a radio button or a tick box with its words. */
export function Choice({
  type,
  name,
  checked,
  onChange,
  required,
  children,
}: {
  type: "radio" | "checkbox";
  name?: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
  required?: boolean;
  children: ReactNode;
}) {
  return (
    <label className="choice">
      <input
        type={type}
        name={name}
        checked={checked}
        onChange={(e) => onChange(e.target.checked)}
        required={required}
      />
      <span>{children}</span>
    </label>
  );
}
