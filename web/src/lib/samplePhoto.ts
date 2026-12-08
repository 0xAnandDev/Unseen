/**
 * A made-up "photo" drawn in code (a landscape with hills, trees and a sun),
 * so visitors can try the demo without using a picture of their own.
 * The same seed always draws exactly the same picture.
 */
export function drawSamplePhoto(seed = 7): HTMLCanvasElement {
  const width = 480;
  const height = 360;
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext("2d", { willReadFrequently: true });
  if (!ctx) throw new Error("Canvas is not available in this browser.");

  // Small seeded random number generator (mulberry32).
  let a = seed >>> 0;
  const rand = () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };

  // Sky.
  const sky = ctx.createLinearGradient(0, 0, 0, height * 0.6);
  sky.addColorStop(0, "#2d5fa8");
  sky.addColorStop(1, "#f3b57a");
  ctx.fillStyle = sky;
  ctx.fillRect(0, 0, width, height);

  // Sun.
  ctx.fillStyle = "#ffe08a";
  ctx.beginPath();
  ctx.arc(width * 0.72, height * 0.3, 34, 0, Math.PI * 2);
  ctx.fill();

  // Clouds.
  ctx.fillStyle = "rgba(255,255,255,0.75)";
  for (let i = 0; i < 5; i++) {
    const cx = rand() * width;
    const cy = 30 + rand() * 90;
    for (let j = 0; j < 4; j++) {
      ctx.beginPath();
      ctx.ellipse(cx + j * 18, cy + (j % 2) * 6, 26, 12, 0, 0, Math.PI * 2);
      ctx.fill();
    }
  }

  // Three layers of hills, darker towards the front.
  const hills = ["#7a8f6a", "#4f7a4a", "#2f5a34"];
  hills.forEach((color, layer) => {
    const base = height * (0.5 + layer * 0.12);
    ctx.fillStyle = color;
    ctx.beginPath();
    ctx.moveTo(0, height);
    for (let x = 0; x <= width; x += 8) {
      const y = base + Math.sin(x / (60 + layer * 25) + layer * 2 + seed) * (24 - layer * 5) + (rand() - 0.5) * 6;
      ctx.lineTo(x, y);
    }
    ctx.lineTo(width, height);
    ctx.closePath();
    ctx.fill();
  });

  // Trees in the foreground, mostly on the left.
  for (let i = 0; i < 14; i++) {
    const x = Math.pow(rand(), 1.6) * width;
    const y = height * 0.78 + rand() * height * 0.18;
    const h = 30 + rand() * 50;
    ctx.fillStyle = "#4a3222";
    ctx.fillRect(x - 3, y - h * 0.3, 6, h * 0.3);
    ctx.fillStyle = rand() > 0.5 ? "#1f4a2a" : "#28603a";
    ctx.beginPath();
    ctx.moveTo(x, y - h);
    ctx.lineTo(x - h * 0.3, y - h * 0.25);
    ctx.lineTo(x + h * 0.3, y - h * 0.25);
    ctx.closePath();
    ctx.fill();
  }

  // A red house on the right, so the picture isn't symmetric.
  ctx.fillStyle = "#b8463a";
  ctx.fillRect(width * 0.78, height * 0.66, 60, 40);
  ctx.fillStyle = "#6b2a22";
  ctx.beginPath();
  ctx.moveTo(width * 0.78 - 6, height * 0.66);
  ctx.lineTo(width * 0.78 + 30, height * 0.58);
  ctx.lineTo(width * 0.78 + 66, height * 0.66);
  ctx.closePath();
  ctx.fill();
  ctx.fillStyle = "#ffe9a8";
  ctx.fillRect(width * 0.78 + 10, height * 0.66 + 10, 12, 12);

  return canvas;
}
