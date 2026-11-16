#!/usr/bin/env node
// Execute both real launchers with a recording Playwright dependency. No browser
// or network is started; launch options are inspected at the actual call site.
const fs = require('fs');
const path = require('path');
const cp = require('child_process');
const assert = require('assert/strict');
const root = path.resolve(__dirname, '..');
const tmp = fs.mkdtempSync(path.join(require('os').tmpdir(), 'ce-pdf-sandbox-'));
try {
  const modules = path.join(tmp, 'node_modules');
  fs.mkdirSync(path.join(modules, 'playwright'), { recursive: true });
  fs.writeFileSync(path.join(modules, 'playwright/index.js'), `exports.chromium = {launch: async (options) => { console.log('LAUNCH=' + JSON.stringify(options)); throw new Error('recording launch only'); }};`);
  for (const script of ['crates/code-explorer-cli/src/commands/generate/print-pdf.js', 'crates/code-explorer-mcp/src/transport/native-print-pdf.js']) {
    const staged = path.join(tmp, path.basename(script));
    fs.copyFileSync(path.join(root, script), staged);
    fs.copyFileSync(path.join(root, 'crates/code-explorer-output/src/browser-runtime.cjs'), path.join(tmp, 'browser-runtime.cjs'));
    for (const insecure of [false, true]) {
      const env = {...process.env, NODE_PATH: modules};
      delete env.CODE_EXPLORER_PDF_NO_SANDBOX;
      delete env.CODE_EXPLORER_CHROMIUM_NO_SANDBOX;
      if (insecure) env.CODE_EXPLORER_PDF_NO_SANDBOX = '1';
      const run = cp.spawnSync(process.execPath, [staged, path.join(tmp, 'input.html'), path.join(tmp, 'out.pdf')], {env, encoding:'utf8'});
      const record = run.stdout.split('\n').find(line => line.startsWith('LAUNCH='));
      assert.ok(record, `${script}: no launch recorded: ${run.stderr}`);
      const options = JSON.parse(record.slice(7));
      assert.equal(options.chromiumSandbox, !insecure, `${script}: sandbox=${options.chromiumSandbox} insecure=${insecure}`);
      assert.equal(options.args.includes('--no-sandbox'), insecure);
      console.log(`PASS ${script}: chromiumSandbox=${options.chromiumSandbox}`);
    }
  }
} finally { fs.rmSync(tmp, {recursive:true, force:true}); }
