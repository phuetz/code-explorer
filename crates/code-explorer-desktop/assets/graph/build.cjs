const fs = require('node:fs');
const esbuild = require('esbuild');
fs.mkdirSync('licenses', {recursive: true});
for (const [name, source, target] of [
  ['graphology', 'dist/graphology.umd.min.js', 'graphology.min.js'],
  ['sigma', 'dist/sigma.min.js', 'sigma.min.js'],
]) {
  fs.copyFileSync(`node_modules/${name}/${source}`, target);
}
esbuild.buildSync({ entryPoints: ['node_modules/graphology-layout-forceatlas2/index.js'],
  outfile: 'forceatlas2.min.js', bundle: true, minify: true, format: 'iife', globalName: 'forceAtlas2' });
for (const name of ['graphology', 'sigma', 'graphology-layout-forceatlas2', 'graphology-utils']) {
  fs.copyFileSync(`node_modules/${name}/LICENSE.txt`, `licenses/${name}.txt`);
}
// Keep upstream bytes intact; fail if an asset could close its inline script.
for (const name of ['graphology.min.js', 'sigma.min.js', 'forceatlas2.min.js']) {
  if (/<\/script/i.test(fs.readFileSync(name, 'utf8'))) throw new Error(`Unsafe inline asset: ${name}`);
}
