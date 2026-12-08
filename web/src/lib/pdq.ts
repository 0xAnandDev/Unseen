/**
 * PDQ-style perceptual hash, written in plain TypeScript.
 *
 * A perceptual hash is a "fingerprint" of what a picture LOOKS like.
 * Unlike a normal hash (SHA-256), a small change to the picture (resize,
 * re-save as JPEG, a light filter) only flips a few of the 256 bits,
 * so near-copies can still be found by counting differing bits.
 *
 * This follows the steps of Meta's open PDQ algorithm:
 *   1. Turn the picture into greyscale brightness values.
 *   2. Blur it (a "Jarosz" box filter) so tiny details don't matter.
 *   3. Shrink it to 64 x 64 samples.
 *   4. Run a 2D DCT (the maths JPEG uses) and keep the 16 x 16
 *      low-frequency values, which describe the big shapes in the picture.
 *   5. Each of those 256 values becomes one bit: 1 if it is above the
 *      median, 0 if not.
 *
 * Given the same pixels, this gives bit-for-bit the same hash and quality as
 * Meta's reference (checked against the `pdqhash` Python package, which wraps
 * the C++ code). In the browser the pixels can differ a little, because big
 * photos are shrunk to 512 px first and browsers decode images slightly
 * differently, so a photo's hash may be a few bits away from the reference's.
 * That is normal and well under the match threshold.
 *
 * Everything here is pure maths on numbers: no network, no DOM. That is why
 * it can be unit tested and why it works with Wi-Fi turned off.
 */

/** The picture is shrunk to this many samples per side before the DCT. */
const SAMPLES = 64;
/** We keep a DCT_SIZE x DCT_SIZE block of the DCT: 16 x 16 = 256 bits. */
const DCT_SIZE = 16;
/** PDQ blurs twice in each direction. */
const BLUR_PASSES = 2;

/** Hashes this many bits apart or fewer count as "the same picture" (PDQ's suggestion). */
export const DEFAULT_MAX_DISTANCE = 31;

export interface PdqResult {
  /** 256 bits written as 64 hex characters, e.g. "f0e1...". */
  hex: string;
  /**
   * 0 to 100. How much detail the picture has. Below 50 the hash is less
   * reliable (very flat or blank pictures all look alike).
   */
  quality: number;
}

/**
 * Turn RGBA pixels (what a <canvas> gives you) into one brightness number
 * per pixel, using the standard TV formula for how bright each colour looks.
 */
export function rgbaToLuma(rgba: Uint8ClampedArray, width: number, height: number): Float32Array {
  const luma = new Float32Array(width * height);
  for (let i = 0, p = 0; i < luma.length; i++, p += 4) {
    luma[i] = 0.299 * rgba[p] + 0.587 * rgba[p + 1] + 0.114 * rgba[p + 2];
  }
  return luma;
}

/** Compute the hash from brightness values (row by row, `width` per row). */
export function pdqFromLuma(luma: Float32Array, width: number, height: number): PdqResult {
  if (width < 1 || height < 1 || luma.length !== width * height) {
    throw new Error("bad image size");
  }

  // Step 2: blur. The window grows with the picture, so a 4000 px photo and
  // a 400 px copy of it end up blurred to the same "look".
  const a = Float32Array.from(luma);
  const tmp = new Float32Array(a.length);
  const winAlongRows = blurWindow(width, SAMPLES);
  const winAlongCols = blurWindow(height, SAMPLES);
  for (let pass = 0; pass < BLUR_PASSES; pass++) {
    for (let r = 0; r < height; r++) box1D(a, tmp, r * width, width, 1, winAlongRows);
    for (let c = 0; c < width; c++) box1D(tmp, a, c, height, width, winAlongCols);
  }

  // Step 3: take 64 x 64 evenly spaced samples.
  const small = new Float32Array(SAMPLES * SAMPLES);
  for (let i = 0; i < SAMPLES; i++) {
    const row = Math.floor(((i + 0.5) * height) / SAMPLES);
    for (let j = 0; j < SAMPLES; j++) {
      const col = Math.floor(((j + 0.5) * width) / SAMPLES);
      small[i * SAMPLES + j] = a[row * width + col];
    }
  }

  const quality = imageQuality(small);

  // Step 4: 2D DCT, keeping 16 x 16 values. B = D * A * D^T.
  const D = dctMatrix();
  const T = new Float64Array(DCT_SIZE * SAMPLES); // D * A
  for (let i = 0; i < DCT_SIZE; i++) {
    for (let j = 0; j < SAMPLES; j++) {
      let sum = 0;
      for (let k = 0; k < SAMPLES; k++) sum += D[i * SAMPLES + k] * small[k * SAMPLES + j];
      T[i * SAMPLES + j] = sum;
    }
  }
  const B = new Float64Array(DCT_SIZE * DCT_SIZE); // (D * A) * D^T
  for (let i = 0; i < DCT_SIZE; i++) {
    for (let j = 0; j < DCT_SIZE; j++) {
      let sum = 0;
      for (let k = 0; k < SAMPLES; k++) sum += T[i * SAMPLES + k] * D[j * SAMPLES + k];
      B[i * DCT_SIZE + j] = sum;
    }
  }

  // Step 5: one bit per value, 1 if above the median.
  const median = Float64Array.from(B).sort()[(B.length >> 1) - 1];
  // Same layout as the PDQ reference: 16 words of 16 bits, word i = DCT row i,
  // printed from word 15 down to word 0.
  const words = new Array<number>(DCT_SIZE).fill(0);
  for (let i = 0; i < DCT_SIZE; i++) {
    for (let j = 0; j < DCT_SIZE; j++) {
      if (B[i * DCT_SIZE + j] > median) words[i] |= 1 << j;
    }
  }
  const hex = words
    .reverse()
    .map((w) => w.toString(16).padStart(4, "0"))
    .join("");

  return { hex, quality };
}

/**
 * Hamming distance: how many of the 256 bits differ between two hashes.
 * 0 = identical, about 128 = unrelated pictures, 256 = exact opposites.
 */
export function hammingDistance(a: string, b: string): number {
  if (a.length !== 64 || b.length !== 64) throw new Error("hashes must be 64 hex characters");
  let distance = 0;
  for (let i = 0; i < 64; i++) {
    // XOR leaves a 1 wherever the bits differ; then count the 1s.
    let x = parseInt(a[i], 16) ^ parseInt(b[i], 16);
    if (Number.isNaN(x)) throw new Error("hashes may only contain 0-9 and a-f");
    while (x) {
      distance += x & 1;
      x >>= 1;
    }
  }
  return distance;
}

// ---------- helpers ----------

/** Blur window size for shrinking `oldSize` samples down to `newSize`. */
function blurWindow(oldSize: number, newSize: number): number {
  return Math.floor((oldSize + 2 * newSize - 1) / (2 * newSize));
}

/**
 * Moving-average (box) blur along one line of numbers. `stride` is the step
 * between neighbours: 1 for a row, `width` for a column. Same edge handling
 * as the PDQ reference: the window is shorter near the ends.
 */
function box1D(
  input: Float32Array,
  output: Float32Array,
  start: number,
  length: number,
  stride: number,
  windowSize: number,
): void {
  const half = Math.floor((windowSize + 2) / 2);
  const phase1 = half - 1;
  const phase2 = windowSize - half + 1;
  const phase3 = length - windowSize;
  const phase4 = half - 1;

  let li = start; // left edge of the window
  let ri = start; // right edge of the window
  let oi = start; // where to write
  let sum = 0;
  let count = 0;

  for (let i = 0; i < phase1; i++) {
    sum += input[ri];
    count++;
    ri += stride;
  }
  for (let i = 0; i < phase2; i++) {
    sum += input[ri];
    count++;
    output[oi] = sum / count;
    ri += stride;
    oi += stride;
  }
  for (let i = 0; i < phase3; i++) {
    sum += input[ri] - input[li];
    output[oi] = sum / count;
    li += stride;
    ri += stride;
    oi += stride;
  }
  for (let i = 0; i < phase4; i++) {
    sum -= input[li];
    count--;
    output[oi] = sum / count;
    li += stride;
    oi += stride;
  }
}

let cachedDct: Float64Array | null = null;

/** The 16 x 64 DCT matrix. Row 0 (the overall average brightness) is skipped on purpose. */
function dctMatrix(): Float64Array {
  if (cachedDct) return cachedDct;
  const m = new Float64Array(DCT_SIZE * SAMPLES);
  const scale = Math.sqrt(2 / SAMPLES);
  for (let i = 0; i < DCT_SIZE; i++) {
    for (let j = 0; j < SAMPLES; j++) {
      m[i * SAMPLES + j] = scale * Math.cos((Math.PI / 2 / SAMPLES) * (i + 1) * (2 * j + 1));
    }
  }
  cachedDct = m;
  return m;
}

/** PDQ's quality score: total brightness change between neighbouring samples, capped at 100. */
function imageQuality(small: Float32Array): number {
  let gradientSum = 0;
  for (let i = 0; i < SAMPLES - 1; i++) {
    for (let j = 0; j < SAMPLES; j++) {
      gradientSum += Math.abs(Math.trunc(((small[i * SAMPLES + j] - small[(i + 1) * SAMPLES + j]) * 100) / 255));
    }
  }
  for (let i = 0; i < SAMPLES; i++) {
    for (let j = 0; j < SAMPLES - 1; j++) {
      gradientSum += Math.abs(Math.trunc(((small[i * SAMPLES + j] - small[i * SAMPLES + j + 1]) * 100) / 255));
    }
  }
  return Math.min(100, Math.floor(gradientSum / 90));
}
