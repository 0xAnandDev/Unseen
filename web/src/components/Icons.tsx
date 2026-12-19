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
