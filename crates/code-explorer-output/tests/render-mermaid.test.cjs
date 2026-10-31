const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

// Execute the real entry point with a local browser double: no installation,
// network, display or host-specific sandbox support is required by CI.
for (const [label, env, sandbox] of [
  ['default', {}, true],
  ['zero does not opt out', { CODE_EXPLORER_PDF_NO_SANDBOX: '0' }, true],
  ['only literal 1 opts out', { CODE_EXPLORER_PDF_NO_SANDBOX: 'true' }, true],
  ['PDF opt-out', { CODE_EXPLORER_PDF_NO_SANDBOX: '1' }, false],
  ['Chromium opt-out', { CODE_EXPLORER_CHROMIUM_NO_SANDBOX: '1' }, false],
]) {
  test(label, async () => {
    let observed;
    let closed = false;
    const done = new Promise((resolve, reject) => {
      const browser = {
        newContext: async () => ({
          route: async () => {}, addInitScript: async () => {},
          newPage: async () => ({ on: () => {}, setViewportSize: async () => {},
            setContent: async () => {}, waitForFunction: async () => {} }),
        }),
        close: async () => { closed = true; resolve(); },
      };
      vm.runInNewContext(fs.readFileSync(path.join(__dirname, '../src/render-mermaid.js'), 'utf8'), {
        require: name => {
          if (name === 'path') return path;
          if (name === 'fs') return { readFileSync: name => name.endsWith('diagrams.json') ? '[]' : '' };
          if (name === 'playwright') return { chromium: {} };
          if (name === './browser-runtime.cjs') return { launchOfflineBrowser: async (_, options) => { observed = options; return browser; } };
          throw new Error(`Unexpected module: ${name}`);
        },
        console: { log() {}, error: reject },
        process: { env, argv: ['node', 'render-mermaid.js', '/fixture'], exit: code => reject(new Error(`exit ${code}`)) },
      });
    });
    await done;
    assert.equal(closed, true);
    assert.equal(observed.chromiumSandbox, sandbox);
    assert.equal((observed.args || []).includes('--no-sandbox'), !sandbox);
    assert.equal((observed.args || []).includes('--disable-setuid-sandbox'), !sandbox);
  });
}
