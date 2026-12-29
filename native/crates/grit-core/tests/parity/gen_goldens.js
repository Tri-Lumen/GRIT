// Runs the real functions sliced out of index.html and writes golden outputs.
//   node native/crates/grit-core/tests/parity/gen_goldens.js
// Math.random is replaced by mulberry(seed) so blue noise and white noise are
// reproducible; the Rust port uses the same seeds.
const fs = require('fs'), path = require('path'), zlib = require('zlib');
const ROOT = path.resolve(__dirname, '../../../../..');
const OUT = path.join(__dirname, 'fixtures');
const h = fs.readFileSync(path.join(ROOT, 'index.html'), 'utf8');
const js = h.match(/<script>([\s\S]*?)<\/script>/)[1];
function region(from, to){
  const a = js.indexOf(from), b = js.indexOf(to);
  if(a < 0 || b < 0 || b <= a) throw new Error(`region not found: ${from} .. ${to}`);
  return js.slice(a, b);
}
const R = n => `/* ---------- ${n}`;
const src = [
  region(R('algorithms'), R('charsets')),
  region(R('palette resolution'), R('effects')),
  region(R('effects'), '/* Build the stack once'),
  region(R('quantize'), R('output scale')),
  region(R('render: dither'), R('render: ascii')),
].join('\n');

// HTML control defaults
const DEF = {};
for(const m of h.matchAll(/<input\b[^>]*\bid="([\w-]+)"[^>]*>/g)){
  const val = /value="([^"]*)"/.exec(m[0]);
  DEF[m[1]] = /type="checkbox"/.test(m[0]) ? /\bchecked\b/.test(m[0]) : (val ? val[1] : '');
}
for(const m of h.matchAll(/<select\b[^>]*\bid="([\w-]+)"[^>]*>([\s\S]*?)<\/select>/g)){
  const o = /<option value="([^"]*)"[^>]*selected/.exec(m[2]) || /<option value="([^"]*)"/.exec(m[2]);
  DEF[m[1]] = o ? o[1] : '';
}
// selects and sliders that are populated from script at boot
Object.assign(DEF, {algo:'ed:fs', palette:'duo', fxorder:'', cmyk:false});
for(const k of ['blur','sharp','edge','post','bloom','chroma','jpeg','wave','sort','slice','scan','vig']) DEF['fx'+k]='0';

const prelude = `
let ctl = {}, colormode = 'mono', extracted = null, img = null, imgName = '';
let lastGrid=null, lastLines=null, lastColors=null, lastText='', isVideo=false;
let rand = null;
const Math = Object.create(globalThis.Math); Math.random = () => rand();
const v = id => { if(!(id in ctl)) throw new Error('unknown control '+id); return ctl[id]; };
const num = id => parseFloat(v(id));
const CANVAS_LIMIT = 8192;
let stored = null;
const mkctx = () => { let cur = null; return {
  clearRect(){}, drawImage(src,x,y,w,hh){
    if(src.width!==w || src.height!==hh) throw new Error('resample in golden: '+src.width+'x'+src.height+' -> '+w+'x'+hh);
    cur = {width:w, height:hh, data:new Uint8ClampedArray(src.data)}; },
  getImageData(){ return cur; }, putImageData(d){ stored = d; } }; };
const work = {width:0,height:0}, wctx = mkctx(), samp = {}, sctx = mkctx();
const out = {}, octx = {clearRect(){}, drawImage(){}};
`;
const tail = `
paintSwatches = () => {};
function previewCols(){ return Infinity; }
function exportScale(){ return 1; }
function setStatus(){}
const _blue = blueNoiseTile;
blueNoiseTile = N => { const save = rand; rand = mulberry(1); const m = _blue(N); rand = save; return m; };
return {
  ED, ORD, PALETTES, mulberry, currentPalette, extractPalette, FX_ORDER,
  render(image, over, o){
    ctl = over; colormode = o.colormode; extracted = o.extracted || null; img = image;
    isVideo = o.frame != null; frameIndex = o.frame || 0;
    distMode = v('dist'); _okSrc = null;
    frameSeed = temporal().seed; fxSeed = Math.round(num('fxseed')) + frameSeed;
    rand = mulberry(fxSeed); stored = null;
    if(o.mode === 'image') renderImage(); else renderDither();
    return stored;
  },
  thresholds(key, n, w, hh){
    ctl = {...DEF}; const O = ORD[key]; const out = [];
    const fn = O.make ? O.make(w,hh) : O.fn, m = fn ? null : O.m;
    for(let y=0;y<n;y++) for(let x=0;x<n;x++) out.push(fn ? fn(x,y,w,hh) : m[y%m.length][x%m[0].length]);
    return out;
  },
};`;
const M = new Function('DEF', prelude + src + tail)(DEF);

const W = 72, H = 44;
function testImage(w, hh){
  const d = new Uint8ClampedArray(w*hh*4);
  const rnd = M.mulberry(12345);
  for(let y=0;y<hh;y++) for(let x=0;x<w;x++){
    const i=(y*w+x)*4, g=Math.round(x/(w-1)*255);
    let c;
    if(y < hh/4) c=[g,g,g];                                       // luminance ramp
    else if(y < hh/2) c=[g, 255-g, Math.round(y/(hh-1)*255)];     // colour sweep
    else if(y < hh*3/4) c = ((x>>3)+(y>>3))&1 ? [230,40,60] : [20,180,200]; // hard edges
    else c=[rnd()*256|0, rnd()*256|0, rnd()*256|0];               // noise
    d.set([...c,255], i);
  }
  return {width:w, height:hh, data:d};
}
const input = testImage(W, H), square = testImage(96, 96);

const cases = [], blobs = [];
function add(name, over={}, opt={}){
  const o = {colormode:'mono', mode:'dither', ...opt};
  const ctl = {...DEF, cols:String(W), imgres:'src', ...over};
  const d = M.render(input, ctl, o);
  blobs.push(Buffer.from(d.data));
  const kv = Object.entries(over).map(([k,x])=>`${k}=${x}`);
  kv.push(`cols=${W}`, `colormode=${o.colormode}`, `mode=${o.mode}`);
  cases.push([name, d.width, d.height, kv.join(';'), o.frame ?? '',
    (o.extracted||[]).map(c=>c.join(',')).join(' ')].join('|'));
}
const col = {colormode:'color'};
const algos = [...Object.keys(M.ED).map(k=>'ed:'+k), ...Object.keys(M.ORD).map(k=>'ord:'+k)];
for(const a of algos){
  add(`algo ${a}`, {algo:a});
  add(`algo colour ${a}`, {algo:a, palette:'sweetie', strength:'85', spread:'1.37', bias:'-9', serp:false}, col);
  add(`algo perceptual ${a}`, {algo:a, palette:'pico8', dist:'perceptual', bias:'7'}, col);
}
for(const p of Object.keys(M.PALETTES)){
  add(`palette ${p}`, {palette:p}, col);
  add(`palette depth ${p}`, {palette:p, depth:'5', rampcurve:'film', algo:'ord:bayer4'}, col);
}
for(const c of ['linear','gamma','scurve','film']){
  add(`curve duo ${c}`, {levels:'7', rampcurve:c, c0:'#203060', c1:'#fff0c0'}, col);
  add(`curve gray ${c}`, {palette:'gray', levels:'6', rampcurve:c});
  add(`curve depth ${c}`, {palette:'c64', depth:'24', rampcurve:c}, col);
  add(`curve luma ${c}`, {palette:'vapor', depth:'3', rampcurve:c, palmap:'luma'}, col);
}
add('luma fs', {palette:'sweetie', palmap:'luma'}, col);
add('luma bayer', {palette:'gameboy', palmap:'luma', algo:'ord:bayer8'}, col);
add('extracted given', {palette:'custom'}, {...col, extracted:[[10,20,30],[200,30,40],[30,200,90],[250,250,240]]});
for(const s of ['round','square','diamond','ellipse','line','cross'])
  add(`halftone ${s}`, {algo:'ord:screen', htshape:s, htangle:'22', htfreq:'7', htink:'105', htgain:s<'f'?'40':'-35'});
add('cmyk', {algo:'ord:screen', cmyk:true}, col);
add('cmyk params', {algo:'ord:screen', cmyk:true, htangle:'80', ucr:'30', spread:'1.6', htshape:'diamond'}, col);

const adj = {bright:'18', contrast:'37', gamma:'1.73', sat:'155', noise:'33', invert:true, fxseed:'421'};
for(const [k,x] of Object.entries(adj)) add(`adjust ${k}`, {[k]:x}, col);
add('adjust negative', {bright:'-23', contrast:'-41', gamma:'0.45', sat:'20'}, col);
add('adjust contrast max', {contrast:'100'}, col);
add('adjust all', adj, col);
add('adjust mono all', adj);

const img = {mode:'image', colormode:'color'};
const amounts = {blur:['1','4'], sharp:['37','100'], edge:['45','100'], post:['3','7'], bloom:['55','100'],
  chroma:['40','100'], jpeg:['35','100'], wave:['30','100'], sort:['40','100'], slice:['45','100'],
  scan:['33','100'], vig:['50','100']};
for(const [k,[a,b]] of Object.entries(amounts)){
  add(`effect ${k} ${a}`, {['fx'+k]:a}, img);
  add(`effect ${k} ${b}`, {['fx'+k]:b}, img);
}
const every = Object.fromEntries(Object.entries(amounts).map(([k,[a]])=>['fx'+k, a]));
add('effects all', every, img);
add('effects reversed', {...every, fxorder:[...M.FX_ORDER].reverse().join(',')}, img);
add('effects partial order', {...every, fxorder:'vig,sort,bogus'}, img);
add('effects with dither', {...every, algo:'ed:stucki', palette:'cga16', noise:'20'}, col);
for(const t of ['noise','drift','roll','diag','spin','jitter','pulse','flicker','sweep'])
  for(const a of ['ord:bayer8','ed:fs'])
    add(`temporal ${t} ${a}`, {tvar:t, tvamt:'65', algo:a, noise:'15', fxslice:'20'}, {frame:13});

// median cut on a 96x96 source, so no resampling is involved
fs.mkdirSync(OUT, {recursive:true});
const P = new Function('img', `${region(R('median cut extraction'), R('CMYK halftone'))}
  const samp={}, sctx={drawImage(){}, getImageData:()=>({data:img.data})}; return extractPalette;`)(square);
fs.writeFileSync(path.join(OUT,'extract.txt'),
  [2,5,8,16,32].map(n=>`${n}|${P(n).map(c=>c.join(',')).join(' ')}`).join('\n')+'\n');

fs.writeFileSync(path.join(OUT,'cases.txt'), cases.join('\n')+'\n');
fs.writeFileSync(path.join(OUT,'goldens.bin.gz'), zlib.gzipSync(Buffer.concat(
  [Buffer.from(input.data), Buffer.from(square.data), ...blobs]), {level:9}));

// exact threshold values (f64 bit patterns) for every ordered screen
const thr = [], lines = [];
for(const k of Object.keys(M.ORD)){
  if(k==='white') continue;
  const n = /^blue|32$/.test(k) ? 64 : 24;
  const vals = M.thresholds(k, n, W, H);
  lines.push(`${k}|${n}|${W}|${H}`);
  const b = Buffer.alloc(vals.length*8); vals.forEach((x,i)=>b.writeDoubleLE(x, i*8)); thr.push(b);
}
fs.writeFileSync(path.join(OUT,'thresholds.txt'), lines.join('\n')+'\n');
fs.writeFileSync(path.join(OUT,'thresholds.bin.gz'), zlib.gzipSync(Buffer.concat(thr), {level:9}));

// the libm / V8 functions the port depends on
const rnd = M.mulberry(99), mb = [];
for(let i=0;i<2000;i++){
  const a = (rnd()-0.5)*400, b = (rnd()-0.5)*400, u = rnd(), e = rnd()*3+0.3;
  mb.push(a, b, u, e, Math.sin(a), Math.cos(a), Math.atan2(a,b), Math.exp(-u*30), Math.cbrt(u),
          Math.pow(u,e), Math.pow(u, 1/1.6), Math.pow(u,2.4), Math.pow(16,u), Math.hypot(a,b), Math.round(a));
}
const mbuf = Buffer.alloc(mb.length*8); mb.forEach((x,i)=>mbuf.writeDoubleLE(x, i*8));
fs.writeFileSync(path.join(OUT,'math.bin.gz'), zlib.gzipSync(mbuf, {level:9}));
console.log(`${cases.length} image cases, ${lines.length} threshold screens, ${mb.length/15} math samples (node ${process.version})`);
