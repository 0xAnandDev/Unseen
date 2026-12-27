import type { FormEvent } from "react";
import { Choice } from "../components/Choice";
import { MAX_HASHES_PER_CASE } from "../lib/api";
import { MIN_FRAME_QUALITY } from "../lib/frames";
import { ImagePicker } from "../sandbox/ImagePicker";
import { useCaseSession } from "./CaseSession";
import { StepHead } from "./StepHead";
import { VideoFrames } from "./VideoFrames";

/** Fingerprint the images on this device. Only reached after a clear "no" to the under-18 question. */
export function ImagesStep() {
  const { images, shared, setShared, setStep } = useCaseSession().intake;
  const { items, videos, hashes, hashing, notice, add, remove } = images;
  const photos = items.filter((i) => !i.frame);
  const failed = items.filter((i) => i.error).length;

  function onSubmit(e: FormEvent) {
    e.preventDefault();
    if (hashing || hashes.length === 0) return;
    setStep("details");
  }

  return (
    <form className="panel" onSubmit={onSubmit}>
      <StepHead step="images">Fingerprint your images on this device</StepHead>
      <p className="panel-intro">
        Add up to {MAX_HASHES_PER_CASE} images, or frames from a video. This site is a demo, so use test images
        and videos only, never a real intimate one.
      </p>
      <div className="intake-picker">
        <ImagePicker
          label={photos.length > 0 ? "Add more images" : "Choose or drop images"}
          hint="JPEG, PNG or WebP. They stay on your device."
          previewUrl={null}
          busy={photos.some((i) => !i.hashed && !i.error)}
          multiple
          onPick={add}
        />
      </div>
      {notice && (
        <p className="error" role="alert">
          {notice}
        </p>
      )}
      {photos.length > 0 && (
        <ul className="fp-list" aria-label="Your images">
          {photos.map((item) => (
            <li key={item.id}>
              <img src={item.url} alt="" />
              <div className="fp-body">
                <strong>{item.name}</strong>
                {item.hashed ? (
                  <code title={item.hashed.hex}>{item.hashed.hex}</code>
                ) : item.error ? (
                  <span className="error">{item.error} It won't be part of the case.</span>
                ) : (
                  <span className="muted">Making the fingerprint…</span>
                )}
                {item.hashed && item.hashed.quality < MIN_FRAME_QUALITY && (
                  <span className="warn-text">Very little detail in this image, so matches may be less reliable.</span>
                )}
              </div>
              <button
                type="button"
                className="btn small"
                onClick={() => remove(item.id)}
                aria-label={`Remove ${item.name}`}
              >
                Remove
              </button>
            </li>
          ))}
        </ul>
      )}
      <VideoFrames items={items} videos={videos} add={add} remove={remove} removeVideo={images.removeVideo} />
      {items.length > 0 && !hashing && (
        <p className="note" role="status">
          {hashes.length === 1 ? "1 fingerprint is" : `${hashes.length} fingerprints are`} ready, of {MAX_HASHES_PER_CASE} at most.
          {items.length - failed > hashes.length && " Images with the same fingerprint count once."} Image and
          video bytes uploaded: 0.
        </p>
      )}
      <fieldset className="choices">
        <legend>Have the images or video been shared without your consent?</legend>
        <Choice type="radio" name="shared" checked={shared === "yes"} onChange={() => setShared("yes")} required>
          Yes, they have been shared
        </Choice>
        <Choice type="radio" name="shared" checked={shared === "no"} onChange={() => setShared("no")} required>
          Not yet, but someone is threatening to, or I'm worried they will
        </Choice>
      </fieldset>
      <div className="row intake-submit">
        <button type="submit" className="btn primary" disabled={hashing || hashes.length === 0}>
          Continue
        </button>
        <button type="button" className="btn" onClick={() => setStep("safety")}>
          Back
        </button>
        {hashes.length === 0 && !hashing && <span className="muted">Add at least one image or video first.</span>}
      </div>
    </form>
  );
}
