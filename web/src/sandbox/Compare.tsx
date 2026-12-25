import { useState } from "react";
import { useObjectUrl } from "../hooks";
import { hashImageFile, type HashedImage } from "../lib/hashImage";
import { DEFAULT_MAX_DISTANCE, hammingDistance } from "../lib/pdq";
import { ImagePicker } from "./ImagePicker";

/** Hash two photos locally and show how far apart they are. No server involved. */
export function Compare() {
  const [a, setA] = useState<{ file: File; hash: HashedImage } | null>(null);
  const [b, setB] = useState<{ file: File; hash: HashedImage } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const urlA = useObjectUrl(a?.file ?? null);
  const urlB = useObjectUrl(b?.file ?? null);

  const load = (set: typeof setA) => async (file: File) => {
    setError(null);
    try {
      set({ file, hash: await hashImageFile(file) });
    } catch (e) {
      setError(e instanceof Error ? e.message : "Could not hash that image.");
    }
  };

  const distance = a && b ? hammingDistance(a.hash.hex, b.hash.hex) : null;

  return (
    <div className="panel">
      <div className="step">Try it offline</div>
      <h3>Compare two photos</h3>
      <p className="panel-intro">
        Turn off Wi-Fi, then pick a photo and an edited copy (smaller, re-saved as JPEG, brighter, black and white).
        The fingerprints are still made and compared, which shows the work happens on your device. Crops, mirroring
        and rotation change the fingerprint a lot, so those copies won't match.
      </p>
      <div className="compare">
        <ImagePicker compact label="Photo A" previewUrl={urlA} onPick={load(setA)} />
        <ImagePicker compact label="Photo B" previewUrl={urlB} onPick={load(setB)} />
      </div>
      {error && <p className="error">{error}</p>}
      {distance !== null && (
        <div className={`result ${distance <= DEFAULT_MAX_DISTANCE ? "match" : "nomatch"}`}>
          <strong>
            {distance} of 256 bits differ:{" "}
            {distance <= DEFAULT_MAX_DISTANCE ? "same picture" : distance < 90 ? "probably different" : "different pictures"}
          </strong>
          <div className="meter" aria-hidden="true">
            <i style={{ width: `${Math.min(100, (distance / 128) * 100)}%` }} />
            <b style={{ left: `${(DEFAULT_MAX_DISTANCE / 128) * 100}%` }} />
          </div>
          <small>Unrelated photos usually land near 128. The line marks the match threshold ({DEFAULT_MAX_DISTANCE}).</small>
        </div>
      )}
    </div>
  );
}
