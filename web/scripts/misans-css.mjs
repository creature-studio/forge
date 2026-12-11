// Select official Xiaomi webfont slices without modifying or redistributing font binaries.
import { readFile, mkdir, writeFile, rename } from 'node:fs/promises';
import { homedir } from 'node:os';
import path from 'node:path';

const endpoint = 'https://cdn-font.hyperos.mi.com/font/css?family=MiSans:0:Chinese_Simplify,Latin&display=swap';
const cache = path.join(process.env.XDG_CACHE_HOME || path.join(homedir(), '.cache'), 'forge-fonts', 'misans-official.css');
const weights = [400, 500, 700];
function parse(css, codepoints) {
  const result = [];
  const covered = new Map(weights.map(w => [w, new Set()]));
  for (const match of css.matchAll(/@font-face\s*\{([^}]+)\}/g)) {
    const rule = match[1];
    const weight = Number(rule.match(/font-weight:\s*(\d+)\s*;/i)?.[1]);
    if (!weights.includes(weight)) continue;
    const url = rule.match(/url\(["']?(https:\/\/cdn-file\.hyperos\.mi\.com\/[^"'\s)]+\.woff2)["']?\)/i)?.[1];
    const range = rule.match(/unicode-range:\s*([^;]+);/i)?.[1];
    if (!url || !range) continue;
    const intervals = [...range.matchAll(/U\+([0-9a-f]+)(?:-([0-9a-f]+))?/gi)].map(m => [parseInt(m[1],16), parseInt(m[2] || m[1],16)]);
    const selected = codepoints.filter(cp => intervals.some(([lo,hi]) => cp >= lo && cp <= hi));
    if (!selected.length) continue;
    selected.forEach(cp => covered.get(weight).add(cp));
    result.push('@font-face{font-family:"Forge MiSans";font-weight:' + weight + ';font-style:normal;font-display:swap;src:url("' + url + '") format("woff2");unicode-range:' + selected.map(cp => 'U+' + cp.toString(16).toUpperCase()).join(',') + ';}');
  }
  if (!result.length || weights.some(w => covered.get(w).size === 0)) throw new Error('Invalid MiSans official font manifest');
  console.log('MiSans official: ' + result.length + ' selected font slices; coverage per weight ' + weights.map(w => w + ':' + covered.get(w).size + '/' + codepoints.length).join(', ') + '. Local Noto subset covers remaining characters.');
  return result.join('\n') + '\n';
}
export async function misansCss(codepoints) {
  let css;
  try { css = await readFile(cache, 'utf8'); }
  catch (error) {
    if (error.code !== 'ENOENT') throw error;
    const response = await fetch(endpoint, { signal: AbortSignal.timeout(30000) });
    if (!response.ok) throw new Error('MiSans official CSS HTTP ' + response.status);
    css = await response.text();
    const result = parse(css, codepoints);
    await mkdir(path.dirname(cache), {recursive:true});
    const tmp = cache + '.' + process.pid + '.tmp';
    await writeFile(tmp, css);
    await rename(tmp, cache);
    return result;
  }
  return parse(css, codepoints);
}
