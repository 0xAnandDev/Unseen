/**
 * Automated zero-upload egress check against the built `web/dist` bundle.
 *
 * Serves `web/dist` on 127.0.0.1, opens `/intake` in headless Chromium via Playwright,
 * attaches a valid synthetic PNG containing unique canary bytes (`UNSEEN_CANARY_BYTES_9942_DO_NOT_UPLOAD`)
 * and filename `canary-upload-check-9942.png`, lets the browser compute the PDQ hash on-device,
 * and asserts that NO outbound request contains the raw bytes, base64 encoding, or filename.
 *
 * Run locally (requires Playwright + Chromium):
 *   cd web && npm run build && node scripts/zero-upload-check.mjs
 */
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import zlib from "node:zlib";

const DIST = path.resolve(import.meta.dirname, "..", "dist");
const CANARY_TEXT = "UNSEEN_CANARY_BYTES_9942_DO_NOT_UPLOAD";
const CANARY_FILENAME = "canary-upload-check-9942.png";

const MIME = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".webp": "image/webp",
  ".woff2": "font/woff2",
  ".json": "application/json",
};

function crc32(buf) {
  let c = 0xffffffff;
  for (const byte of buf) {
    c ^= byte;
    for (let k = 0; k < 8; k++) c = (c >>> 1) ^ (0xedb88320 & -(c & 1));
  }
  return (c ^ 0xffffffff) >>> 0;
}

function pngChunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const typeBuf = Buffer.from(type, "ascii");
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(Buffer.concat([typeBuf, data])), 0);
  return Buffer.concat([len, typeBuf, data, crc]);
}

/** Build a valid 64x64 patterned PNG embedding the canary text in an ancillary tEXt chunk. */
function makeCanaryPng() {
  const w = 64;
  const h = 64;
  const raw = Buffer.alloc((w * 3 + 1) * h);
  for (let y = 0; y < h; y++) {
    const row = y * (w * 3 + 1);
    raw[row] = 0; // filter: None
    for (let x = 0; x < w; x++) {
      const i = row + 1 + x * 3;
      raw[i] = (x * 4 + y) & 0xff;
      raw[i + 1] = ((x ^ y) * 3) & 0xff;
      raw[i + 2] = (255 - y * 3) & 0xff;
    }
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(w, 0);
  ihdr.writeUInt32BE(h, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 2; // RGB
  const idat = zlib.deflateSync(raw);
  const textData = Buffer.from(`Comment\0${CANARY_TEXT}`, "latin1");
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    pngChunk("IHDR", ihdr),
    pngChunk("tEXt", textData),
    pngChunk("IDAT", idat),
    pngChunk("IEND", Buffer.alloc(0)),
  ]);
}

function serveDist() {
  return new Promise((resolve) => {
    const server = http.createServer((req, res) => {
      const urlPath = (req.url || "/").split("?")[0];
      if (urlPath === "/health") {
        res.writeHead(200, { "content-type": "application/json" });
        res.end(JSON.stringify({ status: "ok", database: "ok", redis: "ok" }));
        return;
      }
      let filePath = path.join(DIST, urlPath === "/" ? "index.html" : urlPath);
      if (!fs.existsSync(filePath) || fs.statSync(filePath).isDirectory()) {
        filePath = path.join(DIST, "index.html");
      }
      const ext = path.extname(filePath);
      res.writeHead(200, { "content-type": MIME[ext] || "application/octet-stream" });
      fs.createReadStream(filePath).pipe(res);
    });
    server.listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      resolve({ server, baseUrl: `http://127.0.0.1:${port}` });
    });
  });
}

async function main() {
  if (!fs.existsSync(path.join(DIST, "index.html"))) {
    throw new Error(`web/dist not found at ${DIST}; run "npm run build" in web/ first`);
  }
  let playwright;
  try {
    playwright = await import("playwright");
  } catch {
    console.error("Playwright is not installed. Run: npm install --no-save playwright && npx playwright install chromium");
    process.exit(2);
  }

  const png = makeCanaryPng();
  const canaryBase64 = png.toString("base64").slice(0, 48);
  const canaryTextBase64 = Buffer.from(CANARY_TEXT).toString("base64").slice(0, 24);
  const { server, baseUrl } = await serveDist();
  const browser = await playwright.chromium.launch({ headless: true });

  const capturedApiCalls = [];
  const egressViolations = [];

  try {
    const context = await browser.newContext();
    const page = await context.newPage();

    await page.route("**/*", async (route) => {
      const request = route.request();
      const url = request.url();
      const rawBody = request.postDataBuffer();
      const bodyStr = rawBody ? rawBody.toString("utf8") : "";

      for (const [label, needle] of [
        ["raw canary text", CANARY_TEXT],
        ["canary filename", CANARY_FILENAME],
        ["canary png base64", canaryBase64],
        ["canary text base64", canaryTextBase64],
      ]) {
        if (url.includes(needle) || bodyStr.includes(needle)) {
          egressViolations.push(`${label} leaked in ${request.method()} ${url}`);
        }
      }
      if (rawBody && rawBody.includes(Buffer.from([0x89, 0x50, 0x4e, 0x47]))) {
        egressViolations.push(`PNG magic bytes leaked in ${request.method()} ${url}`);
      }

      if (url.includes("/api/cases") && request.method() === "POST") {
        capturedApiCalls.push({ url, body: bodyStr });
        await route.fulfill({
          status: 201,
          contentType: "application/json",
          body: JSON.stringify({
            case_id: "00000000-0000-0000-0000-000000000001",
            case_number: "UNS-TEST-0001-ZERO",
            recovery_pin: "TEST-0000-0000-0001",
            status: "submitted",
            created_at: new Date().toISOString(),
          }),
        });
        return;
      }
      if (!url.startsWith(baseUrl)) {
        egressViolations.push(`unexpected third-party request: ${request.method()} ${url}`);
        await route.abort();
        return;
      }
      await route.continue();
    });

    await page.goto(`${baseUrl}/intake`, { waitUntil: "networkidle" });

    // Step 1: confirm age = over 18, active threat = no, accept terms.
    const radios = page.locator('input[type="radio"]');
    const over18 = page.getByLabel(/No, everyone shown was 18 or older/i);
    if (await over18.count()) {
      await over18.check();
    } else if ((await radios.count()) > 0) {
      await radios.first().check();
    }
    const noThreat = page.getByLabel(/No/i).last();
    if (await noThreat.count()) await noThreat.check();
    const agree = page.getByRole("button", { name: /Agree & continue/i });
    if (await agree.count()) await agree.click();

    // Step 2: attach the canary PNG file and verify on-device PDQ hashing.
    const fileInput = page.locator('input[type="file"]').first();
    await fileInput.waitFor({ timeout: 10_000 });
    await fileInput.setInputFiles({
      name: CANARY_FILENAME,
      mimeType: "image/png",
      buffer: png,
    });
    // Wait until a 64-char hex PDQ hash appears on the page.
    await page.waitForFunction(() => /[0-9a-f]{64}/i.test(document.body.innerText), null, {
      timeout: 15_000,
    });
    const hashMatches = await page.evaluate(() => document.body.innerText.match(/[0-9a-f]{64}/i)?.[0] ?? null);
    if (!hashMatches) {
      throw new Error("Expected a 64-char hex PDQ hash to be computed on device");
    }

    if (egressViolations.length > 0) {
      throw new Error(`Zero-upload violations detected:\n${egressViolations.join("\n")}`);
    }

    console.log(
      JSON.stringify({
        ok: true,
        pdqHashComputedOnDevice: hashMatches,
        canaryFilename: CANARY_FILENAME,
        egressViolations: 0,
        capturedApiCalls: capturedApiCalls.length,
      }),
    );
  } finally {
    await browser.close();
    server.close();
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
