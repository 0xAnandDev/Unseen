import { MAX_HASHES_PER_CASE } from "../lib/api";
import { clockTime, NO_ROOM_FOR_VIDEO } from "../lib/frames";
import { ImagePicker } from "../sandbox/ImagePicker";
import type { Fingerprints } from "./useFingerprints";

/** Add a video, see which frames of it would be part of the case, and take out any of them. */
export function VideoFrames({
  items,
  videos,
  add,
  remove,
  removeVideo,
}: Pick<Fingerprints, "items" | "videos" | "add" | "remove" | "removeVideo">) {
  return (
    <section className="video-part" aria-labelledby="video-title">
      <h3 id="video-title">
        Add a video <span className="pill warn"><i />Experimental</span>
      </h3>
      <p className="note">
        Your browser takes still frames from the video on this device and fingerprints those. The video is never uploaded.
        A copy that was only re-encoded or made smaller can match. A copy that was trimmed, cropped, mirrored or edited may
        not. Images and frames share the {MAX_HASHES_PER_CASE} places in a case.
      </p>
      <div className="intake-picker">
        <ImagePicker
          label={videos.length > 0 ? "Add another video" : "Choose or drop a video"}
          hint="MP4 or WebM work best. It stays on your device."
          accept="video/*"
          previewUrl={null}
          busy={videos.some((v) => v.state === "reading")}
          busyLabel="Reading the video…"
          multiple
          onPick={add}
        />
      </div>
      {videos.map((video) => {
        const frames = items.filter((i) => i.frame?.videoId === video.id);
        return (
          <div className="video-item" key={video.id}>
            <div className="video-head">
              <strong>{video.name}</strong>
              <button
                type="button"
                className="btn small"
                onClick={() => removeVideo(video.id)}
                aria-label={`${video.state === "reading" ? "Stop reading" : "Remove"} ${video.name}`}
              >
                {video.state === "reading" ? "Stop" : video.state === "failed" ? "Dismiss" : "Remove video"}
              </button>
            </div>
            {video.state === "reading" && (
              <p className="note">
                <progress value={video.progress} aria-label={`Reading ${video.name}`} /> Taking frames on this device…
              </p>
            )}
            {video.state === "failed" && (
              <div className="notice bad" role="alert">
                <p>{video.message}</p>
                {video.message !== NO_ROOM_FOR_VIDEO && (
                  <p>
                    <b>Use screenshots instead.</b> Play the video, pause at a few clear moments and take a screenshot of
                    each. Crop away black bars and player buttons, then add the screenshots as images above. Delete them
                    from your device afterwards if someone else could find them.
                  </p>
                )}
              </div>
            )}
            {frames.length > 0 && (
              <>
                <p className="note">
                  Check these frames and remove any that don't show what you want blocked, such as a title or an empty
                  room.
                </p>
                <ul className="frame-list" aria-label={`Frames from ${video.name}`}>
                  {frames.map(({ id, url, hashed, frame }) => {
                    const at = clockTime(frame!.time);
                    return (
                      <li key={id}>
                        <img src={url} alt={`Frame at ${at}`} title={hashed?.hex} />
                        <span>{at}</span>
                        <button
                          type="button"
                          className="btn small"
                          onClick={() => remove(id)}
                          aria-label={`Remove the frame at ${at} of ${video.name}`}
                        >
                          Remove
                        </button>
                      </li>
                    );
                  })}
                </ul>
              </>
            )}
            {video.state === "done" && video.message && <p className="note">{video.message}</p>}
          </div>
        );
      })}
    </section>
  );
}
