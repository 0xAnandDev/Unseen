import { motion, useScroll, useTransform } from "motion/react";

/**
 * The hero's atmosphere, with no photograph: layered soft greys on charcoal,
 * a large low-contrast eclipse that drifts slowly, film grain and a vignette.
 */
export function HeroBackdrop() {
  const { scrollY } = useScroll();
  const parallax = useTransform(scrollY, [0, 900], [0, 270]);

  return (
    <div className="hero-backdrop" aria-hidden="true">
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
      <div className="hero-grain" />
      <div className="hero-vignette" />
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
