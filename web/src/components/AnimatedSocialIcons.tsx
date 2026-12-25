import { motion } from "motion/react";
import { useState, type ReactNode } from "react";
import { CONTACT, linkProps, type ContactId } from "../contact";
import { EASE } from "../motion";
import { GitHubIcon, GlobeIcon, LinkedInIcon, MailIcon, PlusIcon, XIcon } from "./Icons";

const ICONS: Record<ContactId, ReactNode> = {
  github: <GitHubIcon />,
  x: <XIcon />,
  linkedin: <LinkedInIcon />,
  email: <MailIcon />,
  portfolio: <GlobeIcon />,
};

/** Distance between icons: 40px circles, 8px apart. */
const STEP = 48;
const SLIDE = { duration: 0.5, ease: EASE };

/**
 * A + button that slides right and turns into a ×, uncovering a row of profile
 * links that go from small, turned and blurred to sharp.
 */
export function AnimatedSocialIcons() {
  const [open, setOpen] = useState(false);
  return (
    <div className="social-fab">
      <div id="social-links" className="social-links" role="group" aria-label="Contact links" inert={!open}>
        {CONTACT.map((c, i) => (
          <motion.div
            key={c.id}
            className="social-slot"
            initial={false}
            animate={{
              x: open ? i * STEP : 0,
              rotate: open ? 0 : 45,
              scale: open ? 1 : 0.9,
              filter: open ? "blur(0px)" : "blur(2px)",
            }}
            transition={SLIDE}
          >
            <motion.a
              className="social-icon"
              href={c.href}
              {...linkProps(c.href)}
              aria-label={c.label}
              title={c.label}
              whileHover={{ scale: 1.12, y: -2 }}
              whileTap={{ scale: 0.94 }}
              transition={{ type: "spring", stiffness: 400, damping: 18 }}
            >
              {ICONS[c.id]}
            </motion.a>
          </motion.div>
        ))}
      </div>
      <motion.button
        type="button"
        className="social-toggle"
        aria-expanded={open}
        aria-controls="social-links"
        aria-label={open ? "Hide contact links" : "Show contact links"}
        onClick={() => setOpen((o) => !o)}
        initial={false}
        animate={{ x: open ? CONTACT.length * STEP : 0, rotate: open ? 45 : 0 }}
        whileHover={{ scale: 1.06 }}
        whileTap={{ scale: 0.95 }}
        transition={SLIDE}
      >
        <PlusIcon size={22} />
      </motion.button>
    </div>
  );
}
