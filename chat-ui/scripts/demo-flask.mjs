// Run after indexing Flask 3.1.2 and starting serve-chat. Requires Playwright.
const { chromium } = await import(process.env.PLAYWRIGHT_MODULE || 'playwright');
import fs from 'node:fs/promises';
const out = process.env.CHAT_DEMO_OUTPUT || '_qa/chat-demo';
await fs.mkdir(out, { recursive: true });
const token =
  process.env.CODE_EXPLORER_HTTP_TOKEN ||
  (await fs.readFile(process.env.CHAT_TOKEN_FILE || '_qa/access-token', 'utf8')).trim();
const browser = await chromium.launch({
  executablePath: process.env.CHROMIUM_PATH || undefined,
  headless: true,
});
const page = await browser.newPage({
  viewport: { width: 1600, height: 1100 },
  deviceScaleFactor: 1,
});
const errors = [];
const transcripts = [];
let current = 0;
page.on('pageerror', (e) => errors.push(e.message));
await page.addInitScript(() => {
  const original = window.fetch;
  window.__chatStreams = [];
  window.fetch = async (...args) => {
    const response = await original(...args);
    if (String(args[0]).endsWith('/api/chat')) {
      response
        .clone()
        .text()
        .then((text) => window.__chatStreams.push(text));
    }
    return response;
  };
});
await page.goto(process.env.CHAT_URL || 'http://127.0.0.1:3010');
await page.getByLabel('Jeton d’accès').fill(token);
await page.getByRole('button', { name: 'Se connecter', exact: true }).click();
await page.getByRole('button', { name: 'Configurer le modèle' }).waitFor();
const questions = [
  'Où est géré le dispatch complet d’une requête Flask, avec les hooks avant la vue ? Vérifie le code et cite fichier:ligne.',
  'Qui appelle full_dispatch_request dans le code applicatif Flask, hors tests ? Vérifie cet appel dans le fichier source et cite fichier:ligne.',
  'Où Flask enregistre-t-il une règle URL et la fonction de vue associée ? Explique add_url_rule et cite les lignes vérifiées.',
  'Comment SecureCookieSessionInterface.open_session charge-t-il un cookie signé et gère-t-il une signature invalide ? Vérifie le code et cite fichier:ligne.',
  'Où render_template récupère-t-il un template Jinja et déclenche-t-il son rendu ? Vérifie la chaîne et cite fichier:ligne.',
];
for (const [index, question] of questions.entries()) {
  current = index + 1;
  if (index) await page.getByRole('button', { name: 'Nouvelle conversation', exact: true }).click();
  const input = page.getByRole('textbox', { name: 'Message à envoyer au chat' });
  await input.fill(question);
  const started = Date.now();
  await page.getByRole('button', { name: 'Envoyer le message', exact: true }).click();
  console.log(`QUESTION_${current}_START`);
  if (index === 0) {
    await page
      .locator('.message-card-assistant .prose')
      .filter({ hasText: /./ })
      .first()
      .waitFor({ timeout: 60000 })
      .catch(() => {});
    await page.screenshot({ path: `${out}/02-flux-en-cours.png` });
  }
  await page
    .getByRole('button', { name: 'Annuler la requête en cours', exact: true })
    .waitFor({ state: 'hidden', timeout: 310000 });
  await page.waitForFunction((n) => window.__chatStreams.length >= n, current);
  const sse = await page.evaluate((n) => window.__chatStreams[n - 1], current);
  await fs.writeFile(`${out}/question-${current}.sse`, sse);
  const answer = await page.locator('.message-card-assistant').last().innerText();
  const citations = await page
    .locator(
      '.message-card-assistant button[title="Ouvrir dans l’explorateur Code Explorer"], .message-card-assistant button[title="Ouvrir dans l\'explorateur Code Explorer"]'
    )
    .allTextContents();
  transcripts.push({ question, answer, citations, seconds: (Date.now() - started) / 1000 });
  await page.screenshot({ path: `${out}/0${current + 2}-question-${current}.png`, fullPage: true });
  console.log(
    JSON.stringify({
      question: current,
      seconds: transcripts.at(-1).seconds,
      answer: answer.slice(0, 3200),
      citations,
    })
  );
  await fs.writeFile(`${out}/demo-transcripts.json`, JSON.stringify(transcripts, null, 2));
  if (index === 0) {
    const citation = page
      .locator('.message-card-assistant button[title="Ouvrir dans l\'explorateur Code Explorer"]')
      .first();
    if (await citation.count()) {
      await citation.click();
      await page.locator('[data-source-line]').first().waitFor({ timeout: 15000 });
      await page.screenshot({ path: `${out}/08-citation-ouverte.png` });
      const close = page.getByRole('button', { name: "Fermer l'explorateur", exact: true });
      if (await close.count()) await close.first().click();
    }
  }
}
console.log('BROWSER_ERRORS', errors);
const storage = await page.evaluate(() => JSON.stringify(localStorage));
console.log('TOKEN_PERSISTED', storage.includes(token));
// Persisted data is checked, but not exported: it may contain source excerpts.
await fs.writeFile(
  `${out}/browser-checks.json`,
  JSON.stringify(
    { errors, tokenPersisted: storage.includes(token), browser: await browser.version() },
    null,
    2
  )
);
await browser.close();
