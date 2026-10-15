#!/usr/bin/env node
/**
 * Code Explorer PDF Generator — Playwright/Chromium
 *
 * Converts a self-contained HTML file to a professional A4 PDF.
 * Waits for mermaid.js diagrams to render before capture.
 *
 * Usage: node print-pdf.js <input.html> <output.pdf>
 */

const path = require("path");
const fs = require("fs");
const { chromium } = require("playwright");

const ALLOWED_HTTPS_HOSTS = new Set(["cdn.jsdelivr.net"]);

function isAllowedResource(url) {
  if (url === "about:blank" || url.startsWith("data:") || url.startsWith("blob:")) {
    return true;
  }
  try {
    const parsed = new URL(url);
    return parsed.protocol === "https:" && ALLOWED_HTTPS_HOSTS.has(parsed.hostname);
  } catch (_) {
    return false;
  }
}

async function printPDF(htmlPath, pdfPath) {
  // Chromium's sandbox stays on: generated docs embed text taken from the
  // indexed repository. Hosts where it cannot start (containers, root,
  // restricted user namespaces) can opt out with CODE_EXPLORER_PDF_NO_SANDBOX=1.
  const args =
    process.env.CODE_EXPLORER_PDF_NO_SANDBOX === "1"
      ? ["--no-sandbox", "--disable-setuid-sandbox"]
      : [];
  const browser = await chromium.launch({ headless: true, chromiumSandbox: process.env.CODE_EXPLORER_PDF_NO_SANDBOX !== "1", args }).catch((err) => {
    throw new Error(
      `${err && err.message ? err.message : err}\n` +
        "If Chromium cannot start its sandbox on this host, set CODE_EXPLORER_PDF_NO_SANDBOX=1."
    );
  });

  try {
  // Mermaid is loaded from a CDN (see the page template); nothing else may be
  // fetched. The document is loaded as inline content (opaque `about:blank`
  // origin) instead of `file://<path>`, so it cannot embed other local files
  // (`<iframe src="file:///...">`), and every request outside the allow-list is
  // aborted.
  const context = await browser.newContext();
  await context.route("**/*", (route) => {
    if (isAllowedResource(route.request().url())) {
      return route.continue();
    }
    return route.abort("blockedbyclient");
  });
  if (typeof context.routeWebSocket === "function") {
    await context.routeWebSocket(/.*/, (ws) => ws.close());
  }
  await context.addInitScript(() => {
    // Defence in depth for what request interception does not cover.
    for (const name of ["WebSocket", "EventSource", "RTCPeerConnection"]) {
      try {
        Object.defineProperty(window, name, { value: undefined, configurable: false });
      } catch (_) {}
    }
    try {
      navigator.sendBeacon = () => false;
    } catch (_) {}
  });
  const page = await context.newPage();
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));

  const html = fs.readFileSync(path.resolve(htmlPath), "utf8");
  // networkidle: waits for mermaid.js CDN to load + render
  await page.setContent(html, { waitUntil: "networkidle", timeout: 60000 });

  // Extra wait: ensure all mermaid diagrams have been processed
  await page.waitForFunction(() => {
    const ready = window.__codeExplorerMermaidReady === true;
    const pending = document.querySelectorAll(".mermaid[data-processed='false']");
    const raw = document.querySelectorAll("pre code.language-mermaid");
    return ready && pending.length === 0 && raw.length === 0;
  }, null, { timeout: 30000 });

  const diagrams = await page.evaluate(() => ({
    total: document.querySelectorAll('.mermaid-figure').length,
    rendered: document.querySelectorAll('.mermaid-figure .mermaid svg').length,
    failed: document.querySelectorAll('.mermaid-error').length,
  }));
  console.log(`Mermaid: ${diagrams.rendered}/${diagrams.total} diagrams rendered`);
  if (errors.length || diagrams.failed || diagrams.rendered !== diagrams.total) {
    throw new Error(`Mermaid rendering failed: ${JSON.stringify({ ...diagrams, errors })}`);
  }

  await waitForPrintableAssets(page);

  await page.pdf({
    path: pdfPath,
    format: "A4",
    margin: { top: "2.5cm", right: "2cm", bottom: "2.5cm", left: "2.5cm" },
    printBackground: true,
    displayHeaderFooter: false,
    preferCSSPageSize: true,
  });

  const size = Math.round(fs.statSync(pdfPath).size / 1024);
  console.log(`OK ${path.basename(pdfPath)} (${size} Ko)`);
  } finally {
    await browser.close();
  }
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
            })
        )
    );
  });
}

const [,, htmlPath, pdfPath] = process.argv;
if (!htmlPath || !pdfPath) {
  console.error("Usage: node print-pdf.js <input.html> <output.pdf>");
  process.exit(1);
}

printPDF(htmlPath, pdfPath).catch(err => {
  console.error("ERROR", err.message);
  process.exit(1);
});
