import { useId, useState, type DragEvent } from "react";

interface Props {
  label: string;
  hint?: string;
  previewUrl: string | null;
  busy?: boolean;
  onPick: (file: File) => void;
  compact?: boolean;
}

/** A drop zone that also works as a normal "choose file" button. The file is only read locally. */
export function ImagePicker({ label, hint, previewUrl, busy, onPick, compact }: Props) {
  const id = useId();
  const [dragging, setDragging] = useState(false);

  const onDrop = (e: DragEvent<HTMLLabelElement>) => {
    e.preventDefault();
    setDragging(false);
    const file = e.dataTransfer.files[0];
    if (file) onPick(file);
  };

  return (
    <label
      htmlFor={id}
      className={`picker${dragging ? " dragging" : ""}${compact ? " compact" : ""}`}
      onDragOver={(e) => {
        e.preventDefault();
        setDragging(true);
      }}
      onDragLeave={() => setDragging(false)}
      onDrop={onDrop}
      aria-busy={busy}
    >
      <input
        id={id}
        type="file"
        accept="image/*"
        onChange={(e) => {
          const file = e.target.files?.[0];
          if (file) onPick(file);
          e.target.value = ""; // so picking the same file again still works
        }}
      />
      {previewUrl ? (
        <img src={previewUrl} alt="The picture you picked (shown from your device, not uploaded)" />
      ) : (
        <span className="picker-empty" aria-hidden="true">
          +
        </span>
      )}
      <span className="picker-text">
        <strong>{busy ? "Hashing…" : label}</strong>
        {hint && <small>{hint}</small>}
      </span>
    </label>
  );
}
