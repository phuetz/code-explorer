# Embedded graph viewer

The HTML export embeds these pinned browser libraries and their MIT notices. It
does not load scripts, fonts or styles from a CDN. Rust builds need no Node.js:
the generated JavaScript is committed here.

To update deliberately, change the exact versions in `package.json`, regenerate
the lockfile, then run `npm ci && npm run build` in this directory. Review the
lockfile, upstream licenses and generated assets together. ForceAtlas2 is bundled
as an IIFE because its npm package has no browser-ready `build/` distribution.

`build.cjs` refuses assets containing a closing script tag. The exporter also
escapes embedded graph JSON independently of these trusted library assets.
