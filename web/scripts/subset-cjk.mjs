// Build-time glyph subsetting from the unmodified official MiSans variable font.
// The site owner confirmed permission for glyph-only web embedding.
// No source TTF or standalone font package is included in the published site.
import { createHash } from 'node:crypto';
import { mkdir, readFile, readdir, rename, rm, writeFile } from 'node:fs/promises';
import { homedir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { inflateRawSync } from 'node:zlib';
import subsetFont from 'subset-font';
import * as fontkit from 'fontkit';

const dist = fileURLToPath(new URL('../dist/', import.meta.url));
const cache = path.join(process.env.XDG_CACHE_HOME || path.join(homedir(), '.cache'), 'forge-fonts');
const sha = bytes => createHash('sha256').update(bytes).digest('hex');
const miHash = '0ddef90648998900175cfdca9a6f087a2544c182f130b0ad4f7e94a03a115e79';
const notoRevision = '2894aab31764f10f29c421bdfd2340d3b382d384';
const notoURL = 'https://raw.githubusercontent.com/google/fonts/' + notoRevision + '/ofl/notosanssc/';

async function verifiedCache(local, expected, download) {
  try {
    const data = await readFile(local);
    if (sha(data) === expected) return data;
  } catch (error) {
    if (error.code !== 'ENOENT') throw error;
  }
  for (let attempt=1; attempt<=3; attempt++) {
    try {
      const data = await download();
      if (sha(data) !== expected) throw new Error('SHA-256 mismatch: ' + local);
      await mkdir(path.dirname(local),{recursive:true});
      const tmp = local + '.' + process.pid + '.tmp';
      await writeFile(tmp,data);
      await rename(tmp,local);
      return data;
    } catch (error) {
      if (attempt===3) throw new Error('Unable to obtain pinned font: ' + local,{cause:error});
      console.warn('Retrying font download:',error.message);
    }
  }
}

async function miSource() {
  // The upstream archive is 228 MB; fetch only its pinned VF member (~14 MB).
  // Fail closed if the publisher changes the archive; never silently use another font.
  return verifiedCache(path.join(cache,'misans-vf','MiSansVF.ttf'),miHash,async()=>{
    const r=await fetch('https://hyperos.mi.com/font-download/MiSans.zip',{
      headers:{Range:'bytes=213458452-227869411','Accept-Encoding':'identity'},
      signal:AbortSignal.timeout(90000)
    });
    if(r.status!==206 || r.headers.get('content-range')!=='bytes 213458452-227869411/227880072'){
      await r.body?.cancel();
      throw new Error('Pinned MiSans archive range unavailable; verify the new official release.');
    }
    const b=Buffer.from(await r.arrayBuffer());
    if(b.length!==14410960 || b.readUInt32LE(0)!==0x04034b50 || b.readUInt16LE(8)!==8) throw new Error('Invalid ZIP entry');
    const n=b.readUInt16LE(26), e=b.readUInt16LE(28), start=30+n+e;
    if(b.subarray(30,30+n).toString('utf8')!=='MiSans/可变字体/MiSansVF.ttf') throw new Error('Unexpected ZIP member');
    return inflateRawSync(b.subarray(start,start+14410630),{maxOutputLength:20093424});
  });
}

async function notoAsset(name,urlName,hash) {
  return verifiedCache(path.join(cache,notoRevision,name),hash,async()=>{
    const r=await fetch(notoURL+urlName,{signal:AbortSignal.timeout(90000)});
    if(!r.ok)throw new Error('Noto source HTTP '+r.status);
    return Buffer.from(await r.arrayBuffer());
  });
}

async function walk(dir) {
  const result=[];
  for(const entry of await readdir(dir,{withFileTypes:true})){
    const full=path.join(dir,entry.name);
    if(entry.isDirectory())result.push(...await walk(full));
    else if(/\.(?:html|m?js)$/i.test(entry.name))result.push(full);
  }
  return result.sort();
}
function decodeEscapes(text) {
  return text.replace(/&#(?:x([0-9a-f]+)|([0-9]+));?/gi,(whole,hex,dec)=>{
    const cp=hex?parseInt(hex,16):Number(dec);
    return cp<=0x10ffff?String.fromCodePoint(cp):whole;
  }).replace(/\\u(?:\{([0-9a-f]{1,6})\}|([0-9a-f]{4}))/gi,(whole,long,short)=>{
    const cp=parseInt(long||short,16);
    return cp<=0x10ffff?String.fromCodePoint(cp):whole;
  });
}
function ranges(cps) {
  const result=[];
  const hex=cp=>cp.toString(16).toUpperCase();
  for(let i=0;i<cps.length;i++){
    const start=cps[i];let end=start;
    while(cps[i+1]===end+1)end=cps[++i];
    result.push('U+'+hex(start)+(end===start?'':'-'+hex(end)));
  }
  return result.join(',');
}
const cjk=/[\p{Script=Han}\u3000-\u303f\u3100-\u312f\u31a0-\u31bf\ufe10-\ufe1f\ufe30-\ufe4f\uff00-\uffef]/u;
const files=await walk(dist);
const pages=files.filter(file=>path.basename(file)==='index.html');
if(!pages.length)throw new Error('No generated HTML found; run Astro before subsetting.');
const used=new Set();
for(const file of files)for(const char of decodeEscapes(await readFile(file,'utf8')))if(cjk.test(char))used.add(char.codePointAt(0));
const codepoints=[...used].sort((a,b)=>a-b);
const output=path.join(dist,'assets/fonts/cjk');
await rm(output,{recursive:true,force:true});
await mkdir(output,{recursive:true});
if(!codepoints.length){console.log('CJK subset: no CJK characters found.');process.exit(0);}
const source=await miSource();
const mi=fontkit.create(source);
const covered=codepoints.filter(cp=>mi.hasGlyphForCodePoint(cp));
const missing=codepoints.filter(cp=>!mi.hasGlyphForCodePoint(cp));
let css='';
async function emitSubset(bytes,cps,family,prefix,weight,metrics=''){
  if(!cps.length)return;
  // Do not change weight axes, outlines, hinting or design; only select glyphs and encode WOFF2.
  const subset=await subsetFont(bytes,cps.map(cp=>String.fromCodePoint(cp)).join(''),{
    targetFormat:'woff2',preserveNameIds:[0,13,14]
  });
  const result=fontkit.create(subset);
  if(cps.some(cp=>!result.hasGlyphForCodePoint(cp)))throw new Error('Subset lost required glyphs: '+family);
  if(JSON.stringify(fontkit.create(bytes).variationAxes)!==JSON.stringify(result.variationAxes))throw new Error('Variation axes changed: '+family);
  const filename=prefix+'-'+sha(subset).slice(0,16)+'.woff2';
  await writeFile(path.join(output,filename),subset);
  css+='@font-face{font-family:"'+family+'";src:url("./'+filename+'") format("woff2");font-style:normal;font-weight:'+weight+';font-display:swap;'+metrics+'unicode-range:'+ranges(cps)+';}\n';
  console.log(family+': '+cps.length+' codepoints, '+subset.length+' bytes WOFF2 (source '+bytes.length+' bytes).');
}
if(!covered.length)throw new Error('MiSans has no required glyphs.');
await emitSubset(source,covered,'Forge MiSans','misans-vf','150 700');
if(missing.length){
  const [noto,license]=await Promise.all([
    notoAsset('NotoSansSC.ttf','NotoSansSC%5Bwght%5D.ttf','a3041811a78c361b1de50f953c805e0244951c21c5bd412f7232ef0d899af0da'),
    notoAsset('OFL.txt','OFL.txt','1c05c68c34f9708415aada51f17e1b0092d2cea709bf4a94cd38114f9e73d7d9')
  ]);
  if(missing.some(cp=>!fontkit.create(noto).hasGlyphForCodePoint(cp)))throw new Error('Missing CJK codepoints in both source fonts.');
  await emitSubset(noto,missing,'Forge CJK','noto-sans-sc','100 900','ascent-override:104.4%;descent-override:28.2%;line-gap-override:0%;');
  await writeFile(path.join(output,'OFL.txt'),license);
}
const cssName='subset-'+sha(css).slice(0,16)+'.css';
await writeFile(path.join(output,cssName),css);
for(const file of pages){
  const html=await readFile(file,'utf8');
  if(!html.includes('</head>'))throw new Error('Missing document head: '+file);
  const link='<link rel="stylesheet" data-forge-cjk href="/assets/fonts/cjk/'+cssName+'">';
  await writeFile(file,html.replace(/<link\b[^>]*\bdata-forge-cjk\b[^>]*>/g,'').replace('</head>',link+'</head>'));
}
console.log('CJK: '+codepoints.length+' unique codepoints; '+covered.length+' MiSans, '+missing.length+' fallback; '+pages.length+' pages.');
