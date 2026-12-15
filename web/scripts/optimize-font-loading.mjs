// Production-only font loading optimizations. Keep licensed upstream source files unchanged.
import { readFile, readdir, writeFile } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import subsetFont from 'subset-font';
import * as fontkit from 'fontkit';

const dist = fileURLToPath(new URL('../dist/', import.meta.url));
const sha = x => createHash('sha256').update(x).digest('hex').slice(0,16);
async function walk(dir) {
  const files = [];
  for (const e of await readdir(dir,{withFileTypes:true})) {
    const p = path.join(dir,e.name);
    if (e.isDirectory()) files.push(...await walk(p));
    else if (/\.(html|css|m?js)$/.test(e.name)) files.push(p);
  }
  return files.sort();
}
const files = await walk(dist);
const pages = files.filter(p => path.basename(p) === 'index.html');
const texts = new Map(await Promise.all(files.map(async p => [p,await readFile(p,'utf8')])));
const used = new Set();
for (const [file, text] of texts) {
  if (file.endsWith('.css')) continue;
  const decoded = text.replace(/&#(?:x([a-f0-9]+)|(\d+));/gi,(m,h,d)=>{
    const cp=h?parseInt(h,16):Number(d);
    return cp<=0x10ffff?String.fromCodePoint(cp):m;
  }).replace(/\\u(?:\{([a-f0-9]{1,6})\}|([a-f0-9]{4}))/gi,(m,h,s)=>{
    const cp=parseInt(h||s,16);
    return cp<=0x10ffff?String.fromCodePoint(cp):m;
  });
  for (const char of decoded) used.add(char.codePointAt(0));
}
// Preserve ASCII, Latin-1, common punctuation (including named HTML entities),
// arrows and terminal box drawing, in addition to the actual site character set.
for (const [lo,hi] of [[0x20,0xff],[0x2000,0x206f],[0x2190,0x21ff],[0x2500,0x259f]]) {
  for (let cp=lo;cp<=hi;cp++) used.add(cp);
}
const replacements = new Map();
for (const style of ['Regular','Medium','Bold','Italic']) {
  const name = 'OpenMono-'+style+'.woff2';
  const original = path.join(dist,'assets/fonts/openmono',name);
  const bytes = await readFile(original);
  const source = fontkit.create(bytes);
  const chars = source.characterSet.filter(cp=>used.has(cp));
  const subset = await subsetFont(bytes,chars.map(cp=>String.fromCodePoint(cp)).join(''),{
    targetFormat:'woff2',preserveNameIds:[0,13,14]
  });
  const result = fontkit.create(subset);
  if (chars.some(cp=>!result.hasGlyphForCodePoint(cp))) throw new Error('OpenMono subset lost required glyphs: '+name);
  const output = 'OpenMono-'+style+'-'+sha(subset)+'.woff2';
  await writeFile(path.join(path.dirname(original),output),subset);
  replacements.set(name,output);
  console.log('OpenMono '+style+': '+chars.length+' codepoints; '+bytes.length+' -> '+subset.length+' bytes');
}

// Preload one local variable Chinese font instead of dozens of CDN slices.
const cjkFile = files.find(p=>p.includes('/assets/fonts/cjk/subset-')&&p.endsWith('.css'));
const cjk = cjkFile ? texts.get(cjkFile) : '';
const miMatch = cjk.match(/font-family:"Forge MiSans";src:url\("\.\/([^"]+)"\)/);
const miURL = miMatch ? '/assets/fonts/cjk/'+miMatch[1] : '';
const fontLink = url => '<link data-forge-font-hint rel="preload" href="'+url+'" as="font" type="font/woff2" crossorigin>';
const cssPaths = new Map();
for (const [file, original] of texts) {
  if (!file.endsWith(".css")) continue;
  let rewritten = original;
  for (const [from,to] of replacements) rewritten = rewritten.replaceAll("/assets/fonts/openmono/"+from,"/assets/fonts/openmono/"+to);
  if (rewritten === original) continue;
  const target = file.slice(0,-4)+"."+sha(rewritten)+".css";
  await writeFile(target,rewritten);
  cssPaths.set("/"+path.relative(dist,file),"/"+path.relative(dist,target));
}
for (const [file,original] of texts) {
  if (!/\.(html|m?js)$/.test(file)) continue;
  let text=original;
  for (const [from,to] of cssPaths) text=text.replaceAll(from,to);
  for (const [from,to] of replacements) text=text.replaceAll('/assets/fonts/openmono/'+from,'/assets/fonts/openmono/'+to);
  if (pages.includes(file)) {
    const zh=/<html\b[^>]*\blang="zh(?:-CN)?"/i.test(text);
    const links=(zh&&miURL?fontLink(miURL):'')
      +fontLink('/assets/fonts/openmono/'+replacements.get('OpenMono-Regular.woff2'))
      +fontLink('/assets/fonts/openmono/'+replacements.get('OpenMono-Bold.woff2'));
    // Put hints immediately after charset, before the CSS. No script or blank screen.
    text=text.replace(/<link\b[^>]*data-forge-font-hint[^>]*>/g,"").replace(/(<meta\s+charset="[^"]+"\s*\/?>)/i,'$1'+links);
  }
  if(text!==original) await writeFile(file,text);
}
console.log('Font preload hints injected into '+pages.length+' pages (one local CJK font per Chinese page).');
