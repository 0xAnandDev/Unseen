import { motion, useReducedMotion, useScroll, useTransform } from "motion/react";
import { useState } from "react";

// A glob, not an import, so the build still works when the file isn't there.
const PHOTO: string | undefined = Object.values(
  import.meta.glob<string>("../assets/hero-unseen.webp", { eager: true, query: "?url", import: "default" }),
)[0];

/**
 * The hero's atmosphere. With `photo`, shows src/assets/hero-unseen.webp on the
 * right, dimmed and masked into the charcoal so the copy leads. Without it, or if
 * the file is missing or fails to load, shows a slow low-contrast eclipse. Both
 * drift a little on scroll, unless the system asks for reduced motion.
 */
export function HeroBackdrop({ photo = false }: { photo?: boolean }) {
  const [failed, setFailed] = useState(false);
  const showPhoto = photo && PHOTO !== undefined && !failed;

  const reduceMotion = useReducedMotion();
  const { scrollY } = useScroll();
  const parallax = useTransform(scrollY, [0, 900], [0, reduceMotion ? 0 : showPhoto ? 90 : 270]);

  return (
    <div className="hero-backdrop" aria-hidden="true">
      {showPhoto ? (
        <motion.div className="hero-photo-layer" style={{ y: parallax }}>
          <div className="hero-photo">
            <img src={PHOTO} alt="" fetchPriority="high" onError={() => setFailed(true)} />
          </div>
        </motion.div>
      ) : (
        <>
          <div className="hero-gradient" />
          <motion.div className="hero-eclipse" style={{ y: parallax }}>
            <motion.div
              style={{ width: "100%", height: "100%" }}
              animate={{ x: [0, 20, 0, -20, 0], y: [0, -14, 0, 14, 0] }}
              transition={{ duration: 18, repeat: Infinity, ease: "easeInOut" }}
            >
              <EclipseArt />
            </motion.div>
          </motion.div>
        </>
      )}
      <div className="hero-grain" />
      <div className="hero-vignette" />
      {showPhoto && <div className="hero-scrim" />}
    </div>
  );
}

function EclipseArt() {
  return (
    <svg viewBox="0 0 800 800" fill="none">
      <defs>
        <radialGradient id="hero-crescent" cx="30%" cy="72%" r="75%">
          <stop offset="0" stopColor="#fff" stopOpacity="0.11" />
          <stop offset="0.6" stopColor="#fff" stopOpacity="0.035" />
          <stop offset="1" stopColor="#fff" stopOpacity="0" />
        </radialGradient>
        <mask id="hero-cut">
          <rect width="800" height="800" fill="#fff" />
          <circle cx="540" cy="260" r="272" fill="#000" />
        </mask>
      </defs>
      <circle cx="400" cy="400" r="330" fill="url(#hero-crescent)" mask="url(#hero-cut)" />
      <circle cx="400" cy="400" r="330" stroke="#fff" strokeOpacity="0.09" />
      <circle cx="540" cy="260" r="272" stroke="#fff" strokeOpacity="0.05" strokeDasharray="2 6" />
      <circle cx="400" cy="400" r="392" stroke="#fff" strokeOpacity="0.04" />
    </svg>
  );
}
