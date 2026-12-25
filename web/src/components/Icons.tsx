/** Small monochrome line icons, 1.5px strokes in currentColor. */
type P = { size?: number };
const base = (size: number) => ({
  width: size,
  height: size,
  viewBox: "0 0 24 24",
  fill: "none",
  stroke: "currentColor",
  strokeWidth: 1.5,
  strokeLinecap: "round" as const,
  strokeLinejoin: "round" as const,
  "aria-hidden": true,
  focusable: false,
});

export const PlusIcon = ({ size = 18 }: P) => (
  <svg {...base(size)}>
    <path d="M12 5v14M5 12h14" />
  </svg>
);
export const ArrowDown = ({ size = 14 }: P) => (
  <svg {...base(size)}>
    <path d="M12 5v14M6 13l6 6 6-6" />
  </svg>
);
export const ArrowRight = ({ size = 16 }: P) => (
  <svg {...base(size)}>
    <path d="M5 12h14M13 6l6 6-6 6" />
  </svg>
);
export const CheckIcon = ({ size = 16 }: P) => (
  <svg {...base(size)}>
    <path d="M5 12.5l4.5 4.5L19 7.5" />
  </svg>
);
/** A device with a fingerprint-like set of arcs: hashing happens here. */
export const DeviceIcon = ({ size = 26 }: P) => (
  <svg {...base(size)}>
    <rect x="6" y="2.5" width="12" height="19" rx="2.5" />
    <path d="M9.5 15a2.5 2.5 0 0 1 5 0M8.5 12.5a3.6 3.6 0 0 1 7 0M11.99 18.5h.02" />
  </svg>
);
/** A short line of characters leaving a box: only the hash is sent. */
export const HashIcon = ({ size = 26 }: P) => (
  <svg {...base(size)}>
    <path d="M9 4L7 20M17 4l-2 16M4.5 9h16M3.5 15h16" />
  </svg>
);
/** A shield with a line through an upload arrow: copies are blocked. */
export const ShieldIcon = ({ size = 26 }: P) => (
  <svg {...base(size)}>
    <path d="M12 2.8l7.5 3v5.7c0 4.6-3.1 8.4-7.5 9.7-4.4-1.3-7.5-5.1-7.5-9.7V5.8z" />
    <path d="M12 15.5v-6M9.5 12L12 9.5l2.5 2.5" />
  </svg>
);
/** A case file with a tick: check on something already filed. */
export const CaseIcon = ({ size = 26 }: P) => (
  <svg {...base(size)}>
    <path d="M3.5 6.5a1.5 1.5 0 0 1 1.5-1.5h4.5l2 2.5H19A1.5 1.5 0 0 1 20.5 9v9a1.5 1.5 0 0 1-1.5 1.5H5A1.5 1.5 0 0 1 3.5 18z" />
    <path d="M9 13.5l2.2 2.2 4-4.2" />
  </svg>
);
export const WifiOffIcon = ({ size = 32 }: P) => (
  <svg {...base(size)} strokeWidth={2}>
    <path d="M12 20h.01M8.5 16.43a5 5 0 0 1 7 0M5 12.86a10 10 0 0 1 5.17-2.69M19 12.86a10 10 0 0 0-2-1.52M2 8.82a15 15 0 0 1 4.18-2.64M22 8.82a15 15 0 0 0-11.29-3.76M2 2l20 20" />
  </svg>
);
export const GitHubIcon = ({ size = 18 }: P) => (
  <svg {...base(size)}>
    <path d="M15 22v-4a4.8 4.8 0 0 0-1-3.5c3 0 6-2 6-5.5.08-1.25-.27-2.48-1-3.5.28-1.15.28-2.35 0-3.5 0 0-1 0-3 1.5-2.64-.5-5.36-.5-8 0C6 2 5 2 5 2c-.3 1.15-.3 2.35 0 3.5A5.4 5.4 0 0 0 4 9c0 3.5 3 5.5 6 5.5-.39.49-.68 1.05-.85 1.65-.17.6-.22 1.23-.15 1.85v4M9 18c-4.51 2-5-2-7-2" />
  </svg>
);
export const XIcon = ({ size = 18 }: P) => (
  <svg {...base(size)}>
    <path d="M4 4l11.7 16H20L8.3 4zM4.5 20l6.6-7.2M19.5 4l-6.2 6.8" />
  </svg>
);
export const LinkedInIcon = ({ size = 18 }: P) => (
  <svg {...base(size)}>
    <path d="M16 8a6 6 0 0 1 6 6v7h-4v-7a2 2 0 0 0-4 0v7h-4v-7a6 6 0 0 1 6-6zM2 9h4v12H2z" />
    <circle cx="4" cy="4" r="2" />
  </svg>
);
export const MailIcon = ({ size = 18 }: P) => (
  <svg {...base(size)}>
    <rect x="2.5" y="4.5" width="19" height="15" rx="2" />
    <path d="M3 7l9 6 9-6" />
  </svg>
);
export const GlobeIcon = ({ size = 18 }: P) => (
  <svg {...base(size)}>
    <circle cx="12" cy="12" r="9.5" />
    <path d="M2.5 12h19M12 2.5c2.6 2.7 4 6 4 9.5s-1.4 6.8-4 9.5c-2.6-2.7-4-6-4-9.5s1.4-6.8 4-9.5z" />
  </svg>
);
