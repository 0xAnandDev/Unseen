import { Link } from "react-router";
import { BASE } from "../lib/api";
import { CONTACT, linkProps } from "../contact";
import { AnimatedSocialIcons } from "./AnimatedSocialIcons";
import { Logo } from "./Logo";

const ext = { target: "_blank", rel: "noopener noreferrer" } as const;

export function Footer() {
  return (
    <footer className="footer on-dark">
      <div className="container">
        <div className="footer-grid">
          <div className="footer-brand">
            <Link to="/" aria-label="Unseen, home" style={{ textDecoration: "none" }}>
              <Logo />
            </Link>
            <p>Zero-upload protection against the non-consensual sharing of intimate images.</p>
            <AnimatedSocialIcons />
          </div>
          <div>
            <h4>Product</h4>
            <ul>
              <li><Link to="/intake">File a case</Link></li>
              <li><Link to="/case">Check a case</Link></li>
              <li><Link to="/#how">How it works</Link></li>
              <li><Link to="/sandbox">Sandbox</Link></li>
              <li><Link to="/#faq">FAQ</Link></li>
              <li><Link to="/review">Reviewer portal</Link></li>
            </ul>
          </div>
          <div>
            <h4>Developers</h4>
            <ul>
              <li><Link to="/docs">API reference</Link></li>
              <li><a href={`${BASE}/api/openapi.json`} {...ext}>OpenAPI JSON</a></li>
              <li><a href="https://github.com/0xAnandDev/Unseen" {...ext}>Source code</a></li>
            </ul>
          </div>
          <div>
            <h4>Get help</h4>
            <ul>
              <li><a href="tel:1930">Helpline 1930 (India)</a></li>
              <li><a href="https://cybercrime.gov.in" {...ext}>cybercrime.gov.in</a></li>
              <li><a href="https://stopncii.org" {...ext}>StopNCII.org</a></li>
            </ul>
          </div>
          <div>
            <h4>Legal</h4>
            <ul>
              <li><Link to="/privacy">Privacy policy</Link></li>
              <li><span>MIT licence</span></li>
            </ul>
          </div>
          <div>
            <h4>Contact</h4>
            <ul>
              {CONTACT.map((c) => (
                <li key={c.id}><a href={c.href} {...linkProps(c.href)}>{c.label}</a></li>
              ))}
            </ul>
          </div>
        </div>
        <div className="footer-bottom">
          <span>© {new Date().getFullYear()} Unseen</span>
          <span>Portfolio demo, not connected to any real platform. Use test images only.</span>
        </div>
      </div>
    </footer>
  );
}
