// Tauri beforeBuildCommand: build and stage the CLI for the requested platform.
import { execFileSync } from 'node:child_process';
import { copyFileSync, chmodSync, mkdirSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const desktop = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const root = resolve(desktop, '../..');
const host = execFileSync('rustc', ['-vV'], { encoding: 'utf8' }).match(/^host: (.+)$/m)[1];
const target = process.env.TAURI_ENV_TARGET_TRIPLE || process.env.CARGO_BUILD_TARGET || host;
const explicitTarget = target !== host || !!process.env.CARGO_BUILD_TARGET;
const cargoArgs = ['build', '--locked', '--release', '-p', 'code-explorer-cli'];
if (explicitTarget) cargoArgs.push('--target', target);
execFileSync('cargo', cargoArgs, { cwd: root, stdio: 'inherit' });
const targetDir = resolve(root, process.env.CARGO_TARGET_DIR || 'target');
const extension = target.includes('windows') ? '.exe' : '';
const binary = resolve(targetDir, explicitTarget ? target : '', 'release', `code-explorer${extension}`);
mkdirSync(resolve(desktop, 'binaries'), { recursive: true });
const sidecar = resolve(desktop, 'binaries', `code-explorer-${target}${extension}`);
copyFileSync(binary, sidecar);
chmodSync(sidecar, 0o755);
console.log(`CLI sidecar ready: ${sidecar}`);
