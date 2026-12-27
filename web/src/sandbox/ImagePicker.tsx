import { useId, useState, type DragEvent } from "react";

type Props = {
  label: string;
  hint?: string;
  /** What the file dialog offers. */
  accept?: string;
  /** Shown while `busy`. */
  busyLabel?: string;
  previewUrl: string | null;
  busy?: boolean;
  compact?: boolean;
} & (
  | { multiple?: false; onPick: (file: File) => void }
  | { /** Take several files at once. */ multiple: true; onPick: (files: File[]) => void }
);

/** A drop zone that also works as a normal "choose file" button. The file is only read locally. */
export function ImagePicker(props: Props) {
  const { label, hint, accept = "image/*", busyLabel = "Hashing…", previewUrl, busy, compact } = props;
  const id = useId();
  const [dragging, setDragging] = useState(false);

  const picked = (list: FileList | null) => {
    if (!list?.length) return;
    if (props.multiple) props.onPick([...list]);
    else props.onPick(list[0]);
  };

  const onDrop = (e: DragEvent<HTMLLabelElement>) => {
    e.preventDefault();
    setDragging(false);
    picked(e.dataTransfer.files);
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
        accept={accept}
        multiple={props.multiple}
        onChange={(e) => {
          picked(e.target.files);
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
        <strong>{busy ? busyLabel : label}</strong>
        {hint && <small>{hint}</small>}
      </span>
    </label>
  );
}
