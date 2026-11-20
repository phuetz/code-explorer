#!/usr/bin/env node
/**
 * Code Explorer — local Mermaid renderer (Playwright/Chromium).
 *
 * Renders every diagram listed in <workdir>/diagrams.json with the Mermaid
 * bundle embedded in the CLI (<workdir>/mermaid.min.js, loaded by
 * <workdir>/render.html), and writes <workdir>/diagram-<i>.png for each one
 * that renders. One browser launch for the whole document.
 *
 * Any request that is not a local file is aborted: nothing leaves the machine.
 *
 * Usage: node render-mermaid.js <workdir>
 */

const path = require("path");
const fs = require("fs");
const { chromium } = require("playwright");

const LOCAL_SCHEMES = ["data:", "blob:", "about:"];

async function renderAll(workDir) {
  const sources = JSON.parse(
    fs.readFileSync(path.join(workDir, "diagrams.json"), "utf8")
  );
  const noSandbox = process.env.CODE_EXPLORER_CHROMIUM_NO_SANDBOX === "1" || process.env.CODE_EXPLORER_PDF_NO_SANDBOX === "1";
  const browser = await require('./browser-runtime.cjs').launchOfflineBrowser(chromium, {
    headless: true,
    chromiumSandbox: !noSandbox,
    args: noSandbox ? ["--no-sandbox", "--disable-setuid-sandbox"] : [],
    ...(process.env.CODE_EXPLORER_CHROMIUM_CHANNEL ? {channel: process.env.CODE_EXPLORER_CHROMIUM_CHANNEL} : {}),
    ...(process.env.CODE_EXPLORER_CHROMIUM_EXECUTABLE ? {executablePath: process.env.CODE_EXPLORER_CHROMIUM_EXECUTABLE} : {}),
  });
  const blocked = [];

  try {
    const context = await browser.newContext({ serviceWorkers: 'block', offline: true, deviceScaleFactor: 2 });
    await context.route('**/*', route => LOCAL_SCHEMES.some(s => route.request().url().startsWith(s)) ? route.continue() : route.abort());
    if (context.routeWebSocket) await context.routeWebSocket(/.*/, ws => ws.close());
    await context.addInitScript(() => {
      for (const name of ['WebSocket','EventSource','RTCPeerConnection']) Object.defineProperty(window,name,{value:undefined});
      navigator.sendBeacon=()=>false;
    });
    const page = await context.newPage();
    page.on('pageerror', error => console.error(error.message));
    await page.setViewportSize({width:2000,height:1500});
    const script = fs.readFileSync(path.join(workDir, 'mermaid.min.js'),'utf8');
    const html = fs.readFileSync(path.join(workDir, 'render.html'),'utf8').replace('<script src="mermaid.min.js"></script>', () => '<script>'+script+'</script>');
    await page.setContent(html, {waitUntil:'load',timeout:15000});
    await page.waitForFunction(
      () => window.__codeExplorerMermaidReady === true && !!window.mermaid,
      null,
      { timeout: 30000 }
    );

    let rendered = 0;
    for (let i = 0; i < sources.length; i++) {
      const ok = await page.evaluate(
        async ({ source, id }) => {
          const stage = document.getElementById("stage");
          stage.innerHTML = "";
          try {
            const { svg } = await window.mermaid.render(id, source);
            stage.innerHTML = svg;
            const element = stage.querySelector("svg");
            const box = element && element.viewBox && element.viewBox.baseVal;
            if (box && box.width && box.height) {
              // Natural size instead of "100% of the stage".
              element.setAttribute("width", String(box.width));
              element.setAttribute("height", String(box.height));
              element.style.maxWidth = "none";
            }
            return !!element;
          } catch (error) {
            // Mermaid leaves its scratch node behind when parsing fails.
            document
              .querySelectorAll(`#d${id}, #${id}`)
              .forEach((node) => node.remove());
            return false;
          }
        },
        { source: sources[i], id: `ce-diagram-${i}` }
      );
      if (!ok) {
        continue;
      }
      await page
        .locator("#stage")
        .screenshot({ path: path.join(workDir, `diagram-${i}.png`) });
      rendered++;
    }

    console.log(`Mermaid: ${rendered}/${sources.length} diagrams rendered`);
    if (blocked.length) {
      console.log(`Network requests blocked: ${blocked.length}`);
    }
  } finally {
    await browser.close();
  }
}

const [, , workDir] = process.argv;
if (!workDir) {
  console.error("Usage: node render-mermaid.js <workdir>");
  process.exit(1);
}

renderAll(workDir).catch((err) => {
  console.error("ERROR", err.message);
  process.exit(1);
});
