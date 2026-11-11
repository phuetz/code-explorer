#!/usr/bin/env node
/**
 * Code Explorer native chat PDF renderer.
 *
 * Converts the self-contained printable chat HTML into a real PDF byte stream
 * using Playwright/Chromium. The UI already prepares rendered Mermaid SVGs and
 * source fallbacks, so this script focuses on reliable asset settling.
 */

const path = require("path");
const fs = require("fs");
const { chromium } = require("playwright");

// Chromium's sandbox is on by default. The HTML comes from an API caller, so
// the renderer must stay sandboxed; hosts where it cannot start (containers,
// root, restricted user namespaces) can opt out explicitly.
function launchArgs() {
  const args = [];
  if (process.env.CODE_EXPLORER_PDF_NO_SANDBOX === "1") {
    args.push("--no-sandbox", "--disable-setuid-sandbox");
  }
  return args;
}

// Only inline resources are allowed: the document is self-contained (SVGs and
// images are embedded), so anything that would touch the network or the
// filesystem (`file:`, `http:`, `ftp:`...) is aborted.
function isInlineResource(url) {
  return url === "about:blank" || url.startsWith("data:") || url.startsWith("blob:");
}

async function printPdf(htmlPath, pdfPath) {
  const browser = await chromium.launch({
    headless: true,
    chromiumSandbox: process.env.CODE_EXPLORER_PDF_NO_SANDBOX !== "1",
    args: launchArgs(),
  }).catch((err) => {
    throw new Error(
      `${err && err.message ? err.message : err}\n` +
        "If Chromium cannot start its sandbox on this host, set CODE_EXPLORER_PDF_NO_SANDBOX=1."
    );
  });

  try {
    const context = await browser.newContext({
      viewport: { width: 1240, height: 1754 },
      serviceWorkers: "block",
      // The document is self-contained: no network at all. `offline` also
      // covers what request interception does not see (WebSocket, beacons).
      offline: true,
    });
    if (typeof context.routeWebSocket === "function") {
      await context.routeWebSocket(/.*/, (ws) => ws.close());
    }
    await context.route("**/*", (route) => {
      if (isInlineResource(route.request().url())) {
        return route.continue();
      }
      return route.abort("blockedbyclient");
    });
    const page = await context.newPage();
    // Load the HTML as inline content (opaque `about:blank` origin) rather than
    // navigating to `file://<path>`: a page served from `file:` may embed other
    // local files (`<iframe src="file:///...">`) and would end up in the PDF.
    const html = fs.readFileSync(path.resolve(htmlPath), "utf8");
    await page.setContent(html, { waitUntil: "load", timeout: 60000 });
    await page.emulateMedia({ media: "print" });
    await waitForPrintableAssets(page);

    await page.pdf({
      path: pdfPath,
      format: "A4",
      printBackground: true,
      displayHeaderFooter: false,
      preferCSSPageSize: true,
    });
  } finally {
    await browser.close();
  }

  const size = Math.round(fs.statSync(pdfPath).size / 1024);
  console.log(`OK ${path.basename(pdfPath)} (${size} Ko)`);
}

async function waitForPrintableAssets(page) {
  await page.evaluate(async () => {
    if (document.fonts && document.fonts.ready) {
      await document.fonts.ready.catch(() => undefined);
    }

    const images = Array.from(document.images);
    await Promise.all(
      images
        .filter((img) => !img.complete)
        .map(
          (img) =>
            new Promise((resolve) => {
              img.addEventListener("load", resolve, { once: true });
              img.addEventListener("error", resolve, { once: true });
              if (img.decode) img.decode().then(resolve, resolve);
            })
        )
    );
  });
}

const [, , htmlPath, pdfPath] = process.argv;
if (!htmlPath || !pdfPath) {
  console.error("Usage: node native-print-pdf.js <input.html> <output.pdf>");
  process.exit(1);
}

printPdf(htmlPath, pdfPath).catch((err) => {
  console.error("ERROR", err && err.message ? err.message : String(err));
  process.exit(1);
});
