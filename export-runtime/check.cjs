// No account, repository, network navigation or credential required.
const fs = require('node:fs');
const path = require('node:path');
async function check() {
  if (Number(process.versions.node.split('.')[0]) < 20) throw new Error('Node.js 20 ou plus requis. Installez Node.js, puis ouvrez un nouveau terminal.');
  const expected = require('./package.json').dependencies.playwright;
  process.env.PLAYWRIGHT_BROWSERS_PATH ||= path.join(__dirname, 'browsers');
  let chromium;
  try {
    const actual = require('playwright/package.json').version;
    if (actual !== expected) throw new Error(`Version ${actual}, attendue ${expected}`);
    ({ chromium } = require('playwright'));
  } catch (error) {
    throw new Error(`Playwright ${expected} absent ou incorrect. Relancez install-export.cmd. ${error.message}`);
  }
  if (!fs.existsSync(chromium.executablePath())) throw new Error('Chromium absent. Relancez install-export.cmd ; pour une installation hors ligne, utilisez le paquet complet prepare pour Windows.');
  const browser = await require('./browser-runtime.cjs').launchOfflineBrowser(chromium, {headless: true, chromiumSandbox: true});
  try {
    const page = await browser.newPage();
    await page.setContent('<h1>Export local</h1>');
    const pdf = await page.pdf();
    if (!pdf.subarray(0, 5).equals(Buffer.from('%PDF-'))) throw new Error('Le moteur ne produit pas un PDF valide.');
    console.log(`Export OK : Node ${process.versions.node}, Playwright ${expected}, Chromium ${browser.version()}, bac a sable actif.`);
  } finally { await browser.close(); }
}
check().catch(error => {
  console.error(`Prerequis export : ${error.message}\nVerifiez les droits de la session et la politique de securite si le navigateur refuse de demarrer. Aucune protection ne doit etre desactivee.`);
  process.exitCode = 1;
});
