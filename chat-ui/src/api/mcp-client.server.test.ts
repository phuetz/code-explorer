/// <reference types="node" />
import { afterEach, expect, it } from 'vitest';
import { spawn, type ChildProcess } from 'node:child_process';
import { createServer } from 'node:net';
import { rm } from 'node:fs/promises';
import { createTestRuntime } from './mcp-test-runtime';
import { MCPClient } from './mcp-client';

let child: ChildProcess | undefined;
let directory: string | undefined;
afterEach(async () => {
  localStorage.removeItem('code-explorer.httpToken');
  if (child?.pid && child.exitCode === null && child.signalCode === null) {
    const exited = new Promise<void>((done) => child!.once('exit', () => done()));
    child.kill('SIGTERM');
    await exited;
  }
  if (directory) await rm(directory, { recursive: true, force: true });
});

it('explains provider probes unavailable on the authenticated serve router', async () => {
  const runtime = await createTestRuntime(import.meta.url);
  const { binary } = runtime;
  directory = runtime.directory;
  const listener = createServer();
  await new Promise<void>((done) => listener.listen(0, '127.0.0.1', done));
  const address = listener.address() as { port: number };
  await new Promise<void>((done) => listener.close(() => done()));
  const base = `http://127.0.0.1:${address.port}`;
  const token = 'reprise-local-fixture-authentication-token';
  child = spawn(binary,
    ['serve', '--host', '127.0.0.1', '--port', String(address.port)], {
      cwd: directory, stdio: 'ignore', env: { ...process.env, HOME: directory,
        USERPROFILE: directory, CODE_EXPLORER_HOME: directory, CODE_EXPLORER_HTTP_TOKEN: token },
    });
  let spawnError: Error | undefined;
  child.once('error', (error) => { spawnError = error; });
  for (let i = 0; i < 100; i++) {
    if (spawnError) throw spawnError;
    if (child.exitCode !== null) throw new Error(`local Rust server exited: ${child.exitCode}`);
    try { if ((await fetch(`${base}/health`)).ok) break; } catch { /* starting */ }
    if (i === 99) throw new Error('local Rust server did not start');
    await new Promise((done) => setTimeout(done, 20));
  }
  expect((await fetch(`${base}/mcp`, {method:'POST'})).status).toBe(401);
  localStorage.setItem('code-explorer.httpToken', token);
  const client = new MCPClient(base);
  const update = { provider: 'ollama', baseUrl: 'http://127.0.0.1:9/v1', model: 'fixture' };
  await expect(client.listLlmModels(update)).rejects.toThrow(/indisponible.*manuellement/);
  await expect(client.testLlmConfig(update)).rejects.toThrow(/indisponible.*manuellement/);
}, 10000);
