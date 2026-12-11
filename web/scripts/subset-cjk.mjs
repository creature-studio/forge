// Build-only Chinese font subset: scan final HTML and client JS, never ship the source TTF.
import { createHash } from 'node:crypto';
import { mkdir, readFile, readdir, rename, rm, writeFile } from 'node:fs/promises';
import { homedir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import subsetFont from 'subset-font';
import * as fontkit from 'fontkit';
import { misansCss } from './misans-css.mjs';

const dist = fileURLToPath(new URL('../dist/', import.meta.url));
const revision = '2894aab31764f10f29c421bdfd2340d3b382d384';
const upstream = 'https://raw.githubusercontent.com/google/fonts/' + revision + '/ofl/notosanssc/';
const cache = path.join(process.env.XDG_CACHE_HOME || path.join(homedir(), '.cache'), 'forge-fonts', revision);
const sha = bytes => createHash('sha256').update(bytes).digest('hex');
const assets = [
  ['NotoSansSC.ttf', 'NotoSansSC%5Bwght%5D.ttf', 'a3041811a78c361b1de50f953c805e0244951c21c5bd412f7232ef0d899af0da'],
  ['OFL.txt', 'OFL.txt', '1c05c68c34f9708415aada51f17e1b0092d2cea709bf4a94cd38114f9e73d7d9'],
];

async function cachedAsset([name, upstreamName, expected]) {
  const local = path.join(cache, name);
  try {
    const data = await readFile(local);
    if (sha(data) === expected) return data;
  } catch (error) {
    if (error.code !== 'ENOENT') throw error;
  }
  for (let attempt = 1; attempt <= 3; attempt++) {
    try {
      const response = await fetch(upstream + upstreamName, { signal: AbortSignal.timeout(90000) });
      if (!response.ok) throw new Error('HTTP ' + response.status);
      const data = Buffer.from(await response.arrayBuffer());
      if (sha(data) !== expected) throw new Error('SHA-256 mismatch: ' + name);
      await mkdir(cache, { recursive: true });
      const tmp = local + '.' + process.pid + '.tmp';
      await writeFile(tmp, data);
      await rename(tmp, local);
      return data;
    } catch (error) {
      if (attempt === 3) throw new Error('Unable to fetch pinned font asset ' + name, { cause: error });
      console.warn('Retrying font download:', name, error.message);
    }
  }
}

async function walk(dir) {
  const result = [];
  for (const entry of await readdir(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) result.push(...await walk(full));
    else if (/\.(?:html|m?js)$/i.test(entry.name)) result.push(full);
  }
  return result.sort();
}

function decodeEscapes(text) {
  // HTML numeric entities and JS Unicode escapes can contain characters not present literally.
  return text.replace(/&#(?:x([0-9a-f]+)|([0-9]+));?/gi, (whole, hex, dec) => {
    const cp = hex ? parseInt(hex, 16) : Number(dec);
    return cp <= 0x10ffff ? String.fromCodePoint(cp) : whole;
  }).replace(/\\u(?:\{([0-9a-f]{1,6})\}|([0-9a-f]{4}))/gi, (whole, long, short) => {
    const cp = parseInt(long || short, 16);
    return cp <= 0x10ffff ? String.fromCodePoint(cp) : whole;
  });
}

const cjk = /[\p{Script=Han}\u3000-\u303f\u3100-\u312f\u31a0-\u31bf\ufe10-\ufe1f\ufe30-\ufe4f\uff00-\uffef]/u;
const files = await walk(dist);
const pages = files.filter(file => path.basename(file) === 'index.html');
if (!pages.length) throw new Error('No generated HTML found; run Astro before subsetting.');
const used = new Set();
for (const file of files) {
  for (const char of decodeEscapes(await readFile(file, 'utf8'))) {
    if (cjk.test(char)) used.add(char.codePointAt(0));
  }
}
const codepoints = [...used].sort((a, b) => a - b);
const output = path.join(dist, 'assets/fonts/cjk');
await rm(output, { recursive: true, force: true });
if (!codepoints.length) {
  console.log('CJK subset: no CJK characters found.');
  process.exit(0);
}
const [source, license] = await Promise.all(assets.map(cachedAsset));
const font = fontkit.create(source);
const missing = codepoints.filter(cp => !font.hasGlyphForCodePoint(cp));
if (missing.length) {
  throw new Error('Pinned font lacks site characters: ' + missing.map(cp => 'U+' + cp.toString(16)).join(', '));
}
const subset = await subsetFont(source, codepoints.map(cp => String.fromCodePoint(cp)).join(''), {
  targetFormat: 'woff2',
  variationAxes: { wght: { min: 400, max: 700, default: 400 } },
  preserveNameIds: [0, 13, 14],
});
const actual = fontkit.create(subset);
const missingAfter = codepoints.filter(cp => !actual.hasGlyphForCodePoint(cp));
if (missingAfter.length) throw new Error('Font subset lost required glyphs: ' + missingAfter.join(', '));
const hex = cp => cp.toString(16).toUpperCase();
const ranges = [];
for (let i = 0; i < codepoints.length; i++) {
  const start = codepoints[i];
  let end = start;
  while (codepoints[i + 1] === end + 1) end = codepoints[++i];
  ranges.push('U+' + hex(start) + (end === start ? '' : '-' + hex(end)));
}
const filename = 'noto-sans-sc-' + sha(subset).slice(0, 16) + '.woff2';
const css = '@font-face{font-family:"Forge CJK";src:url("./' + filename + '") format("woff2");font-style:normal;font-weight:400 700;font-display:swap;ascent-override:104.4%;descent-override:28.2%;line-gap-override:0%;unicode-range:' + ranges.join(',') + ';}\n';
const combinedCss = css + await misansCss(codepoints);
const cssName = 'subset-' + sha(combinedCss).slice(0, 16) + '.css';
await mkdir(output, { recursive: true });
await Promise.all([
  writeFile(path.join(output, filename), subset),
  writeFile(path.join(output, cssName), combinedCss),
  writeFile(path.join(output, 'OFL.txt'), license),
]);
for (const file of pages) {
  const html = await readFile(file, 'utf8');
  if (!html.includes('</head>')) throw new Error('Missing document head: ' + file);
  const link = '<link rel="stylesheet" data-forge-cjk href="/assets/fonts/cjk/' + cssName + '">';
  await writeFile(file, html.replace(/<link\b[^>]*\bdata-forge-cjk\b[^>]*>/g, '').replace('</head>', link + '</head>'));
}
console.log('CJK subset: ' + codepoints.length + ' unique codepoints, ' + actual.characterSet.length + ' encoded glyphs, ' + subset.length + ' bytes WOFF2 (source ' + source.length + ' bytes); ' + pages.length + ' pages.');
