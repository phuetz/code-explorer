import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, mkdir, writeFile, rm, access } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { createTestRuntime } from '../chat-ui/src/api/mcp-test-runtime.ts';

test('test runtime resolves from the test module and removes its temporary HOME', async () => {
  const root = await mkdtemp(join(tmpdir(), 'mcp-runtime-contract-'));
  try {
    const repo = join(root, 'project');
    const moduleUrl = pathToFileURL(join(repo, 'chat-ui/src/api/mcp-client.server.test.ts')).href;
    const binary = join(repo, 'target/debug/code-explorer' + (process.platform === 'win32' ? '.exe' : ''));
    await mkdir(join(repo, 'target/debug'), { recursive: true });
    await writeFile(binary, 'fixture');
    const runtime = await createTestRuntime(moduleUrl, {});
    assert.equal(runtime.repo, repo);
    assert.equal(runtime.binary, binary);
    assert.ok(!runtime.directory.startsWith(repo + '/'));
    await access(runtime.directory);
    await runtime.cleanup();
    await assert.rejects(access(runtime.directory));
    await assert.rejects(access(join(repo, '_qa')));
    const custom = await createTestRuntime(moduleUrl, { CODE_EXPLORER_TEST_BINARY: binary });
    assert.equal(custom.binary, binary);
    await custom.cleanup();
    const target = await createTestRuntime(moduleUrl, { CARGO_TARGET_DIR: 'target' });
    assert.equal(target.binary, binary);
    await target.cleanup();
    await assert.rejects(createTestRuntime(moduleUrl, { CODE_EXPLORER_TEST_BINARY: join(root, 'missing') }), /build|binary/i);
  } finally { await rm(root, { recursive: true, force: true }); }
});
