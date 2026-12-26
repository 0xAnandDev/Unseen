import { MotionConfig } from "motion/react";
import { useEffect } from "react";
import { BrowserRouter, Outlet, Route, Routes, useLocation } from "react-router";
import { CaseSessionProvider } from "./case/CaseSession";
import { Footer } from "./components/Footer";
import { Nav } from "./components/Nav";
import { QuickExit } from "./components/QuickExit";
import { HealthProvider } from "./health";
import Case from "./pages/Case";
import Docs from "./pages/Docs";
import Home from "./pages/Home";
import Intake from "./pages/Intake";
import NotFound from "./pages/NotFound";
import Privacy from "./pages/Privacy";
import Review from "./pages/Review";
import Sandbox from "./pages/Sandbox";

/** Scroll to the #hash target after a navigation, or to the top for a new page. */
function ScrollManager() {
  const { pathname, hash, key } = useLocation();
  useEffect(() => {
    if (hash) {
      // Wait a frame so the new page has rendered its sections.
      const id = decodeURIComponent(hash.slice(1));
      requestAnimationFrame(() => document.getElementById(id)?.scrollIntoView({ block: "start" }));
    } else {
      window.scrollTo({ top: 0, behavior: "instant" });
    }
  }, [pathname, hash, key]);
  return null;
}

/** Pages where someone may need to leave in a hurry. */
const QUICK_EXIT_PAGES = ["/intake", "/case"];

function Layout() {
  const path = useLocation().pathname.replace(/\/+$/, "").toLowerCase();
  return (
    <>
      <a className="skip-link" href="#main">
        Skip to content
      </a>
      {QUICK_EXIT_PAGES.includes(path) && <QuickExit />}
      <ScrollManager />
      <Nav />
      <main id="main">
        <Outlet />
      </main>
      <Footer />
    </>
  );
}

export default function App() {
  return (
    <HealthProvider>
      <MotionConfig reducedMotion="user">
        <CaseSessionProvider>
          <BrowserRouter>
            <Routes>
              <Route element={<Layout />}>
                <Route index element={<Home />} />
                <Route path="intake" element={<Intake />} />
                <Route path="case" element={<Case />} />
                <Route path="review" element={<Review />} />
                <Route path="sandbox" element={<Sandbox />} />
                <Route path="docs" element={<Docs />} />
                <Route path="privacy" element={<Privacy />} />
                <Route path="*" element={<NotFound />} />
              </Route>
            </Routes>
          </BrowserRouter>
        </CaseSessionProvider>
      </MotionConfig>
    </HealthProvider>
  );
}
