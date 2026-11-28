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

function isAllowedResource(url) {
  return url === "about:blank" || url.startsWith("data:") || url.startsWith("blob:");
}

async function printPDF(htmlPath, pdfPath) {
  // Chromium's sandbox stays on: generated docs embed text taken from the
  // indexed repository. Hosts where it cannot start (containers, root,
  // restricted user namespaces) can opt out with CODE_EXPLORER_PDF_NO_SANDBOX=1.
  const noSandbox = process.env.CODE_EXPLORER_CHROMIUM_NO_SANDBOX === "1" || process.env.CODE_EXPLORER_PDF_NO_SANDBOX === "1";
  const args =
    noSandbox
      ? ["--no-sandbox", "--disable-setuid-sandbox"]
      : [];
  const browser = await require('./browser-runtime.cjs').launchOfflineBrowser(chromium, { headless: true, chromiumSandbox: !noSandbox, ...(process.env.CODE_EXPLORER_CHROMIUM_CHANNEL ? { channel: process.env.CODE_EXPLORER_CHROMIUM_CHANNEL } : {}), ...(process.env.CODE_EXPLORER_CHROMIUM_EXECUTABLE ? { executablePath: process.env.CODE_EXPLORER_CHROMIUM_EXECUTABLE } : {}), args }).catch((err) => {
    throw new Error(
      `${err && err.message ? err.message : err}\n` +
        (/socket path too long/i.test(String(err && err.message ? err.message : err))
          ? "Le chemin de socket Chromium est trop long. Choisissez un répertoire TMPDIR plus court puis réessayez."
          : "Chromium could not start. Check session permissions and sandbox/security policy with your administrator.")
    );
  });

  try {
  // Mermaid is embedded from a local dependency; no network resource may be
  // fetched. The document is loaded as inline content (opaque `about:blank`
  // origin) instead of `file://<path>`, so it cannot embed other local files
  // (`<iframe src="file:///...">`), and every request outside the allow-list is
  // aborted.
  const context = await browser.newContext({serviceWorkers: "block", offline: true});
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
  // Mermaid is already inline; wait for document scripts to finish.
  await page.setContent(html, { waitUntil: "networkidle", timeout: 60000 });

  // Extra wait: ensure all mermaid diagrams have been processed
  if (await page.locator("pre code.language-mermaid, pre code.language-mmd, .mermaid").count()) await page.waitForFunction(() => {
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

  // Printed documentation exposes references as text, without web toggles.
  await page.evaluate(() => {
    document.querySelectorAll('details:not(.mermaid-source)').forEach(detail => { detail.open = true; });
  });
  await waitForPrintableAssets(page);

  await page.pdf({
    path: pdfPath,
    format: "A4",
    margin: { top: "2.5cm", right: "2cm", bottom: "2.5cm", left: "2.5cm" },
    printBackground: true,
    displayHeaderFooter: true,
    headerTemplate: '<div></div>',
    footerTemplate: '<div style="font-size:8px;color:#64748b;width:100%;text-align:center">Page <span class="pageNumber"></span> / <span class="totalPages"></span></div>',
    preferCSSPageSize: true,
  });

  if (process.env.SOURCE_DATE_EPOCH !== undefined) {
    const epoch = Number(process.env.SOURCE_DATE_EPOCH);
    if (!Number.isFinite(epoch)) throw new Error('Invalid SOURCE_DATE_EPOCH');
    const date = new Date(epoch * 1000).toISOString().replace(/[-:T]/g, '').slice(0,14);
    const pdf = fs.readFileSync(pdfPath).toString('latin1').replace(/\/(CreationDate|ModDate) \(D:\d{14}/g, (_,key) => `/${key} (D:${date}`);
    fs.writeFileSync(pdfPath, Buffer.from(pdf, 'latin1'));
  }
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
