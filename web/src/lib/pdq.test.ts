// Run with: npm test
// Uses made-up pictures (number grids), so no image files are needed.
import { describe, expect, it } from "vitest";
import { DEFAULT_MAX_DISTANCE, hammingDistance, pdqFromLuma } from "./pdq";

/** A smooth test picture with some shapes in it. `seed` changes the shapes. */
function picture(w: number, h: number, seed = 1): Float32Array {
  const out = new Float32Array(w * h);
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      const u = x / w;
      const v = y / h;
      out[y * w + x] =
        128 +
        60 * Math.sin(seed * 6 * u + 2 * v) +
        40 * Math.cos(seed * 3 * v * v + 5 * u) +
        (Math.hypot(u - 0.3 * seed, v - 0.6) < 0.2 ? 30 : 0);
    }
  }
  return out;
}

/** Nearest-neighbour resize, like saving a smaller copy. */
function resize(src: Float32Array, w: number, h: number, nw: number, nh: number): Float32Array {
  const out = new Float32Array(nw * nh);
  for (let y = 0; y < nh; y++)
    for (let x = 0; x < nw; x++) out[y * nw + x] = src[Math.floor((y * h) / nh) * w + Math.floor((x * w) / nw)];
  return out;
}

describe("pdq hash", () => {
  const W = 400;
  const H = 300;
  const base = pdqFromLuma(picture(W, H), W, H);

  it("is 64 lowercase hex characters", () => {
    expect(base.hex).toMatch(/^[0-9a-f]{64}$/);
  });

  it("has half its bits set (bits are 1 when above the median)", () => {
    const ones = hammingDistance(base.hex, "0".repeat(64));
    expect(ones).toBe(128);
  });

  it("gives the same hash for the same picture", () => {
    expect(pdqFromLuma(picture(W, H), W, H).hex).toBe(base.hex);
  });

  it("barely changes when the picture is brighter", () => {
    const brighter = picture(W, H).map((v) => Math.min(255, v * 1.1 + 10));
    expect(hammingDistance(base.hex, pdqFromLuma(brighter, W, H).hex)).toBeLessThanOrEqual(DEFAULT_MAX_DISTANCE);
  });

  it("barely changes when the picture is resized", () => {
    const smaller = resize(picture(W, H), W, H, 200, 150);
    expect(hammingDistance(base.hex, pdqFromLuma(smaller, 200, 150).hex)).toBeLessThanOrEqual(DEFAULT_MAX_DISTANCE);
  });

  it("barely changes with a little random noise", () => {
    let s = 42;
    const rand = () => ((s = (s * 1103515245 + 12345) % 2 ** 31) / 2 ** 31 - 0.5) * 20;
    const noisy = picture(W, H).map((v) => v + rand());
    expect(hammingDistance(base.hex, pdqFromLuma(noisy, W, H).hex)).toBeLessThanOrEqual(DEFAULT_MAX_DISTANCE);
  });

  it("is far away for a different picture", () => {
    const other = pdqFromLuma(picture(W, H, 2.7), W, H);
    expect(hammingDistance(base.hex, other.hex)).toBeGreaterThan(DEFAULT_MAX_DISTANCE * 2);
  });

  it("gives low quality for a blank picture", () => {
    expect(pdqFromLuma(new Float32Array(W * H).fill(200), W, H).quality).toBeLessThan(50);
  });

  it("works on tiny pictures", () => {
    expect(pdqFromLuma(picture(10, 10), 10, 10).hex).toMatch(/^[0-9a-f]{64}$/);
  });
});

describe("hammingDistance", () => {
  const zeros = "0".repeat(64);
  it("is 0 for identical hashes", () => expect(hammingDistance(zeros, zeros)).toBe(0));
  it("counts flipped bits", () => {
    expect(hammingDistance(zeros, "f" + zeros.slice(1))).toBe(4);
    expect(hammingDistance(zeros, "f".repeat(64))).toBe(256);
  });
  it("rejects bad input", () => expect(() => hammingDistance("abc", zeros)).toThrow());
});

describe("matches Meta's reference PDQ", () => {
  it("gives the exact same hash and quality on the same pixels", async () => {
    const fx = (await import("./pdq-reference.json")).default;
    const rgb = Uint8Array.from(atob(fx.rgb_base64), (c) => c.charCodeAt(0));
    const luma = new Float32Array(fx.width * fx.height);
    for (let i = 0; i < luma.length; i++) {
      luma[i] = 0.299 * rgb[i * 3] + 0.587 * rgb[i * 3 + 1] + 0.114 * rgb[i * 3 + 2];
    }
    const result = pdqFromLuma(luma, fx.width, fx.height);
    expect(result.hex).toBe(fx.reference_hash);
    expect(result.quality).toBe(fx.reference_quality);
  });
});
