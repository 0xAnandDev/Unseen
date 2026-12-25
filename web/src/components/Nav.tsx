import { AnimatePresence, motion } from "motion/react";
import { useEffect, useLayoutEffect, useState } from "react";
import { Link, NavLink, useLocation } from "react-router";
import { EASE } from "../motion";
import { ApiStatus } from "./ApiStatus";
import { Logo } from "./Logo";

const NAV_H = 72;

const LINKS = [
  { to: "/#how", label: "How it works" },
  { to: "/case", label: "Check a case" },
  { to: "/sandbox", label: "Sandbox" },
  { to: "/docs", label: "Docs" },
];

/**
 * Transparent with white text while a [data-hero] element is under it, then a
 * white sticky bar with charcoal text. Pages without a hero get the white bar.
 */
export function Nav() {
  const location = useLocation();
  const [solid, setSolid] = useState(() => location.pathname !== "/"); // so the landing page doesn't load with a white flash
  const [open, setOpen] = useState(false);

  useLayoutEffect(() => {
    const hero = document.querySelector("[data-hero]");
    if (!hero) {
      setSolid(true);
      return;
    }
    setSolid(hero.getBoundingClientRect().bottom <= NAV_H);
    const io = new IntersectionObserver(([entry]) => setSolid(!entry.isIntersecting), {
      rootMargin: `-${NAV_H}px 0px 0px 0px`,
    });
    io.observe(hero);
    return () => io.disconnect();
  }, [location.pathname]);

  // Close the mobile sheet when the route changes, or on Escape.
  useEffect(() => setOpen(false), [location.key]);
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && setOpen(false);
    document.addEventListener("keydown", onKey);
    document.body.style.overflow = "hidden";
    return () => {
      document.removeEventListener("keydown", onKey);
      document.body.style.overflow = "";
    };
  }, [open]);

  const mode = open ? "is-open" : solid ? "is-solid" : "is-clear";

  return (
    <header className={`nav ${mode}`}>
      <div className="container nav-inner">
        <Link to="/" className="nav-logo" aria-label="Unseen, home">
          <Logo />
        </Link>
        <nav className="nav-links" aria-label="Main">
          {LINKS.map((l) =>
            l.to.includes("#") ? (
              <Link key={l.to} to={l.to}>
                {l.label}
              </Link>
            ) : (
              <NavLink key={l.to} to={l.to}>
                {l.label}
              </NavLink>
            ),
          )}
        </nav>
        <div className="nav-right">
          <ApiStatus />
          <Link to="/intake" className="btn nav-cta">
            File a case
          </Link>
          <button
            type="button"
            className="nav-menu"
            aria-expanded={open}
            aria-controls="mobile-menu"
            onClick={() => setOpen((o) => !o)}
          >
            {open ? "Close" : "Menu"}
          </button>
        </div>
      </div>
      <AnimatePresence>
        {open && (
          <motion.nav
            id="mobile-menu"
            className="nav-sheet"
            aria-label="Main"
            initial={{ opacity: 0, y: -8 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0, y: -8 }}
            transition={{ duration: 0.25, ease: EASE }}
          >
            {[{ to: "/intake", label: "File a case" }, ...LINKS].map((l) => (
              <Link key={l.to} to={l.to}>
                {l.label}
              </Link>
            ))}
            <ApiStatus />
          </motion.nav>
        )}
      </AnimatePresence>
    </header>
  );
}
