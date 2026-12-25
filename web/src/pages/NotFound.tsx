import { motion } from "motion/react";
import { Link, useLocation } from "react-router";
import { HeroBackdrop } from "../components/HeroBackdrop";
import { usePageMeta } from "../meta";
import { EASE } from "../motion";

export default function NotFound() {
  const { pathname } = useLocation();
  usePageMeta("Page not found · Unseen", "This page doesn't exist.");
  return (
    <section className="hero notfound on-dark" data-hero>
      <HeroBackdrop />
      <motion.div
        className="container hero-content"
        initial={{ opacity: 0, y: 24 }}
        animate={{ opacity: 1, y: 0 }}
        transition={{ duration: 0.7, ease: EASE }}
      >
        <div className="notfound-code" aria-hidden="true">
          404
        </div>
        <h1 className="h2" style={{ marginTop: 24, maxWidth: "20ch" }}>
          This page doesn't exist, or it's being kept unseen.
        </h1>
        <p className="lede">
          Nothing lives at <code>{pathname}</code>. Check the address, or head somewhere useful.
        </p>
        <div className="row">
          <Link to="/" className="btn light">
            Back home
          </Link>
          <Link to="/docs" className="btn glass">
            API docs
          </Link>
        </div>
      </motion.div>
    </section>
  );
}
