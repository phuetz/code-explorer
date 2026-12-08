import { describe, expect, it } from 'vitest';
import {
  extractSourceReferences,
  linkifySourceReferences,
  parseSourceReferenceHref,
} from './source-references';
describe('clickable file:line citations', () => {
  it('links plain and inline-code citations without changing code blocks', () => {
    for (const value of ['src/flask/app.py:904-920', '`src/flask/app.py:904-920`']) {
      expect(linkifySourceReferences(value)).toBe(
        '[src/flask/app.py:904-920](#code-explorer-source?path=src%2Fflask%2Fapp.py&start=904&end=920)'
      );
    }
    const block = '```python\n# src/flask/app.py:904\n```';
    expect(linkifySourceReferences(block)).toBe(block);
  });
  it('links bold citations and existing Markdown source links', () => {
    expect(linkifySourceReferences('**src/flask/app.py:1511**')).toContain(
      '**[src/flask/app.py:1511](#code-explorer-source?'
    );
    expect(linkifySourceReferences('[appel](src/flask/app.py#L1511)')).toBe(
      '[appel](#code-explorer-source?path=src%2Fflask%2Fapp.py&start=1511&end=1511)'
    );
    expect(linkifySourceReferences('[doc](https://example.org/app.py)')).toBe(
      '[doc](https://example.org/app.py)'
    );
  });
  it('links files at the repository root and C/C++ without partial extensions', () => {
    expect(linkifySourceReferences('app.py:12')).toBe(
      '[app.py:12](#code-explorer-source?path=app.py&start=12&end=12)'
    );
    expect(linkifySourceReferences('src/main.cpp:9')).toContain('path=src%2Fmain.cpp&start=9');
    expect(linkifySourceReferences('app.jsonld:12')).toBe('app.jsonld:12');
  });
  it('only treats standalone paths inside inline code as citations', () => {
    const expression = '`render_template("auth/login.html")`';
    const source = '`src/flask/app.py:18`';
    expect(extractSourceReferences(`${expression} dans ${source}`)).toEqual([
      { path: 'src/flask/app.py', startLine: 18, endLine: 18 },
    ]);
    expect(linkifySourceReferences(expression)).toBe(expression);
  });
  it('preserves source line ranges for navigation', () => {
    expect(
      parseSourceReferenceHref('#code-explorer-source?path=src%2Fflask%2Fapp.py&start=904&end=920')
    ).toEqual({ path: 'src/flask/app.py', startLine: 904, endLine: 920 });
    expect(parseSourceReferenceHref('https://evil.test')).toBeNull();
  });
});
