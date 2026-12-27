import { useCallback, useRef, useState } from "react";
import { MAX_HASHES_PER_CASE } from "../lib/api";
import { chooseFrames, isVideo, NO_ROOM_FOR_VIDEO, ONLY_PLAIN_FRAMES, skippedText } from "../lib/frames";
import { hashImageFile, type HashedImage } from "../lib/hashImage";
import { readFrames } from "../lib/video";

export interface PickedImage {
  id: number;
  name: string;
  /** A blob: URL for the thumbnail, only readable on this device. */
  url: string;
  hashed: HashedImage | null;
  error: string | null;
  /** Set when this is a frame of a picked video: which one, and when in it (seconds). */
  frame?: { videoId: number; time: number };
}

/** A picked video. Its frames are in the list of images; the video itself is let go once they are read. */
export interface PickedVideo {
  id: number;
  name: string;
  state: "reading" | "done" | "failed";
  /** 0 to 1, while reading. */
  progress: number;
  /** Why it failed, or which frames were left out. */
  message: string | null;
}

export type Fingerprints = ReturnType<typeof useFingerprints>;

/**
 * The picked images, the frames of picked videos, and their fingerprints. Images and frames
 * share the places in a case. Read one file at a time, so ten big photos don't fill the memory.
 */
export function useFingerprints() {
  const [items, setItems] = useState<PickedImage[]>([]);
  const [videos, setVideos] = useState<PickedVideo[]>([]);
  const [notice, setNotice] = useState<string | null>(null);
  const nextId = useRef(1);
  const queue = useRef<Promise<void>>(Promise.resolve());
  /** Exactly the images and frames in the list, and current even between renders. */
  const urls = useRef(new Map<number, string>());
  /** Videos waiting or being read. */
  const reading = useRef(new Map<number, AbortController>());

  const room = () => Math.max(0, MAX_HASHES_PER_CASE - urls.current.size);

  function add(files: File[]) {
    const images = files.filter((f) => !isVideo(f));
    const taken = images.slice(0, room());
    const skipped = images.length - taken.length;
    setNotice(
      skipped > 0
        ? `A case holds up to ${MAX_HASHES_PER_CASE} images and video frames, so ${skipped} ${skipped === 1 ? "image was" : "images were"} not added.`
        : null,
    );
    taken.forEach(addImage);
    files.filter(isVideo).forEach(addVideo);
  }

  function addImage(file: File) {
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

  function addVideo(file: File) {
    const id = nextId.current++;
    const { name } = file;
    const abort = new AbortController();
    const { signal } = abort;
    reading.current.set(id, abort);
    const update = (change: Partial<PickedVideo>) =>
      setVideos((list) => list.map((v) => (v.id === id ? { ...v, ...change } : v)));
    setVideos((list) => [...list, { id, name, state: "reading", progress: 0, message: null }]);

    queue.current = queue.current.then(async () => {
      if (signal.aborted) return; // removed while waiting
      try {
        if (room() === 0) throw new Error(NO_ROOM_FOR_VIDEO);
        const frames = await readFrames(file, signal, (done, total) => update({ progress: done / total }));
        signal.throwIfAborted(); // a late answer must not bring back what was cleared
        // Counted now and not when it was picked: images may have been added since.
        const chosen = chooseFrames(frames, room());
        if (chosen.kept.length === 0) throw new Error(chosen.noRoom > 0 ? NO_ROOM_FOR_VIDEO : ONLY_PLAIN_FRAMES);
        const added = chosen.kept.map(({ preview, time, ...hashed }): PickedImage => {
          const frameId = nextId.current++;
          const url = URL.createObjectURL(preview);
          urls.current.set(frameId, url);
          return { id: frameId, name, url, hashed, error: null, frame: { videoId: id, time } };
        });
        setItems((list) => [...list, ...added]);
        update({ state: "done", message: skippedText(chosen) });
      } catch (e) {
        if (signal.aborted) return;
        update({ state: "failed", message: e instanceof Error ? e.message : "Could not read that video." });
      } finally {
        reading.current.delete(id);
      }
    });
  }

  function release(id: number) {
    const url = urls.current.get(id);
    if (url) URL.revokeObjectURL(url);
    urls.current.delete(id);
  }

  /** Remove one image or one video frame. */
  function remove(id: number) {
    release(id);
    setNotice(null);
    setItems((list) => list.filter((i) => i.id !== id));
    // Nothing is left of a video whose last frame goes.
    const videoId = items.find((i) => i.id === id)?.frame?.videoId;
    if (videoId !== undefined && !items.some((i) => i.id !== id && i.frame?.videoId === videoId)) {
      setVideos((list) => list.filter((v) => v.id !== videoId));
    }
  }

  /** Remove a video with all its frames, or stop reading it. */
  function removeVideo(id: number) {
    reading.current.get(id)?.abort();
    reading.current.delete(id);
    setNotice(null);
    items.filter((i) => i.frame?.videoId === id).forEach((i) => release(i.id));
    setItems((list) => list.filter((i) => i.frame?.videoId !== id));
    setVideos((list) => list.filter((v) => v.id !== id));
  }

  /** Drop everything: free the thumbnails and let go of any video still being read. */
  const clear = useCallback(() => {
    reading.current.forEach((abort) => abort.abort());
    reading.current.clear();
    urls.current.forEach((url) => URL.revokeObjectURL(url));
    urls.current.clear();
    setNotice(null);
    setItems([]);
    setVideos([]);
  }, []);

  return {
    items,
    videos,
    // Two pictures can have the same fingerprint, for example a photo and its copy.
    hashes: [...new Set(items.flatMap((i) => (i.hashed ? [i.hashed.hex] : [])))],
    hashing: items.some((i) => !i.hashed && !i.error) || videos.some((v) => v.state === "reading"),
    notice,
    add,
    remove,
    removeVideo,
    clear,
  };
}
