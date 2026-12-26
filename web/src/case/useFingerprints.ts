import { useCallback, useRef, useState } from "react";
import { MAX_HASHES_PER_CASE } from "../lib/api";
import { hashImageFile, type HashedImage } from "../lib/hashImage";

export interface PickedImage {
  id: number;
  name: string;
  /** A blob: URL for the thumbnail, only readable on this device. */
  url: string;
  hashed: HashedImage | null;
  error: string | null;
}

export type Fingerprints = ReturnType<typeof useFingerprints>;

/** The picked images and their fingerprints. Hashed one at a time, so ten big photos don't fill the memory. */
export function useFingerprints() {
  const [items, setItems] = useState<PickedImage[]>([]);
  const [notice, setNotice] = useState<string | null>(null);
  const nextId = useRef(1);
  const queue = useRef<Promise<void>>(Promise.resolve());
  const urls = useRef(new Map<number, string>());

  function add(files: File[]) {
    // `urls` holds exactly the images in the list, and is current even between renders.
    const room = MAX_HASHES_PER_CASE - urls.current.size;
    const taken = files.slice(0, Math.max(0, room));
    const skipped = files.length - taken.length;
    setNotice(
      skipped > 0
        ? `A case holds up to ${MAX_HASHES_PER_CASE} images, so ${skipped} ${skipped === 1 ? "was" : "were"} not added.`
        : null,
    );
    for (const file of taken) {
      const id = nextId.current++;
      const url = URL.createObjectURL(file);
      urls.current.set(id, url);
      setItems((list) => [...list, { id, name: file.name, url, hashed: null, error: null }]);
      queue.current = queue.current.then(async () => {
        if (!urls.current.has(id)) return; // removed while waiting
        let result: Partial<PickedImage>;
        try {
          result = { hashed: await hashImageFile(file) };
        } catch (e) {
          result = { error: e instanceof Error ? e.message : "Could not fingerprint that image." };
        }
        setItems((list) => list.map((i) => (i.id === id ? { ...i, ...result } : i)));
      });
    }
  }

  function remove(id: number) {
    const url = urls.current.get(id);
    if (url) URL.revokeObjectURL(url);
    urls.current.delete(id);
    setNotice(null);
    setItems((list) => list.filter((i) => i.id !== id));
  }

  /** Drop every image and free the thumbnails. */
  const clear = useCallback(() => {
    urls.current.forEach((url) => URL.revokeObjectURL(url));
    urls.current.clear();
    setNotice(null);
    setItems([]);
  }, []);

  return {
    items,
    // Two pictures can have the same fingerprint, for example a photo and its copy.
    hashes: [...new Set(items.flatMap((i) => (i.hashed ? [i.hashed.hex] : [])))],
    hashing: items.some((i) => !i.hashed && !i.error),
    notice,
    add,
    remove,
    clear,
  };
}
