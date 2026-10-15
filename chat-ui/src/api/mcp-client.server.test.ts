/// <reference types="node" />
import { afterEach, expect, it } from 'vitest';
import { spawn, type ChildProcess } from 'node:child_process';
import { createServer } from 'node:net';
import { mkdtemp, mkdir, rm } from 'node:fs/promises';
import { resolve, join } from 'node:path';
import { MCPClient } from './mcp-client';

let child: ChildProcess | undefined;
let directory: string | undefined;
afterEach(async () => {
  localStorage.removeItem('code-explorer.httpToken');
  if (child && child.exitCode === null) {
    const exited = new Promise<void>((done) => child!.once('exit', () => done()));
    child.kill('SIGTERM');
    await exited;
  }
  if (directory) await rm(directory, { recursive: true, force: true });
});

it('explains provider probes unavailable on the authenticated serve router', async () => {
  const repo = resolve('..');
  const qa = join(repo, '_qa/reprise-2');
  await mkdir(qa, { recursive: true });
  directory = await mkdtemp(join(qa, 'chat-http-'));
  const listener = createServer();
  await new Promise<void>((done) => listener.listen(0, '127.0.0.1', done));
  const address = listener.address() as { port: number };
  await new Promise<void>((done) => listener.close(() => done()));
  const base = `http://127.0.0.1:${address.port}`;
  const token = 'reprise-local-fixture-authentication-token';
  child = spawn(process.env.CODE_EXPLORER_TEST_BINARY || join(repo, 'target/debug/code-explorer'),
    ['serve', '--host', '127.0.0.1', '--port', String(address.port)], {
      cwd: repo, stdio: 'ignore', env: { ...process.env, HOME: directory,
        CODE_EXPLORER_HOME: directory, CODE_EXPLORER_HTTP_TOKEN: token },
    });
  for (let i = 0; i < 100; i++) {
    try { if ((await fetch(`${base}/health`)).ok) break; } catch { /* starting */ }
    if (i === 99) throw new Error('local Rust server did not start');
    await new Promise((done) => setTimeout(done, 20));
  }
  expect((await fetch(`${base}/mcp`, {method:'POST'})).status).toBe(401);
  localStorage.setItem('code-explorer.httpToken', token);
  const client = new MCPClient(base);
  const update = { provider: 'ollama', baseUrl: 'http://127.0.0.1:9/v1', model: 'fixture' };
  await expect(client.listLlmModels(update)).rejects.toThrow(/indisponible.*serve-chat/);
  await expect(client.testLlmConfig(update)).rejects.toThrow(/indisponible.*serve-chat/);
}, 10000);
