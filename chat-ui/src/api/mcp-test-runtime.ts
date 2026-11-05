import { access, mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

/** Resolve the Rust fixture independently of the runner's working directory. */
export async function createTestRuntime(moduleUrl: string, env: NodeJS.ProcessEnv = process.env) {
  const repo = resolve(fileURLToPath(new URL('../../../', moduleUrl)));
  const target = resolve(repo, env.CARGO_TARGET_DIR || 'target');
  const binary = env.CODE_EXPLORER_TEST_BINARY
    ? resolve(repo, env.CODE_EXPLORER_TEST_BINARY)
    : join(target, 'debug', process.platform === 'win32' ? 'code-explorer.exe' : 'code-explorer');
  try {
    await access(binary);
  } catch {
    throw new Error(`Missing test binary ${binary}; build with cargo build -p code-explorer-cli or set CODE_EXPLORER_TEST_BINARY.`);
  }
  const directory = await mkdtemp(join(tmpdir(), 'code-explorer-chat-http-'));
  return { repo, binary, directory, cleanup: () => rm(directory, { recursive: true, force: true }) };
}
