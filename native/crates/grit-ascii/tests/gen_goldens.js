// Runs the real renderAscii() sliced out of index.html and records the glyph
// grid, plus the HTML tool's default config.
//   node native/crates/grit-ascii/tests/gen_goldens.js
// Canvas sampling is stubbed: drawImage(.., w, h) yields testImage(w, h), so no
// browser resampling is involved. Glyph metrics are stubbed at 0.6em.
const fs = require('fs'), path = require('path'), zlib = require('zlib');
const h = fs.readFileSync(path.join(__dirname, '../../../../index.html'), 'utf8');
const js = h.match(/<script>([\s\S]*?)<\/script>/)[1];
function region(from, to){
  const a = js.indexOf(from), b = js.indexOf(to);
  if(a < 0 || b < 0 || b <= a) throw new Error(`region not found: ${from} .. ${to}`);
  return js.slice(a, b);
}
const R = n => `/* ---------- ${n}`;
const src = [
  region(R('algorithms'), R('font catalogue')),
  region(R('looks (presets)'), R('state')),
  region(R('palette resolution'), R('effects')),
  region(R('effects'), '/* Build the stack once'),
  region(R('quantize'), R('output scale')),
  region(R('render: ascii'), R('status bar')),
].join('\n');

const DEF = {};
for(const m of h.matchAll(/<input\b[^>]*\bid="([\w-]+)"[^>]*>/g)){
  const val = /value="([^"]*)"/.exec(m[0]);
  DEF[m[1]] = /type="checkbox"/.test(m[0]) ? /\bchecked\b/.test(m[0]) : (val ? val[1] : '');
}
for(const m of h.matchAll(/<select\b[^>]*\bid="([\w-]+)"[^>]*>([\s\S]*?)<\/select>/g)){
  const o = /<option value="([^"]*)"[^>]*selected/.exec(m[2]) || /<option value="([^"]*)"/.exec(m[2]);
  DEF[m[1]] = o ? o[1] : '';
}
// populated from script at boot
Object.assign(DEF, {algo:'ed:fs', palette:'duo', charset:'classic', sizepreset:'sq1080', cmyk:false,
  font:'"Cascadia Mono", ui-monospace, monospace',
  fxorder:'blur,sharp,edge,post,bloom,chroma,jpeg,wave,sort,slice,scan,vig'});
for(const k of DEF.fxorder.split(',')) DEF['fx'+k] = '0';
const ids = new Function(region('const CFG_IDS', '// A control listed here') + 'return CFG_IDS;')();
const defaults = {mode:'dither', colormode:'mono'};
for(const id of ids){ if(!(id in DEF)) throw new Error('no default for '+id); defaults[id] = DEF[id]; }

const prelude = `
let ctl = {}, colormode = 'mono', extracted = null, img = null;
let lastGrid=null, lastLines=null, lastColors=null, lastText='', isVideo=false, lastScale=1;
const v = id => { if(!(id in ctl)) throw new Error('unknown control '+id); return ctl[id]; };
const num = id => parseFloat(v(id));
const CANVAS_LIMIT = 8192;
const mkctx = () => { let cur = null; return {
  clearRect(){}, drawImage(_s,x,y,w,hh){ cur = testImage(w,hh); },
  getImageData(){ return cur; }, putImageData(){} }; };
const work = {}, wctx = mkctx(), samp = {}, sctx = mkctx();
const out = {}, octx = {measureText:()=>({width:6}), setTransform(){}, clearRect(){}, fillRect(){}, fillText(){}};
const $ = () => ({});
`;
const tail = `
paintSwatches = () => {};
function previewCols(){ return Infinity; }
function exportScale(){ return 1; }
function setStatus(){}
const _blue = blueNoiseTile;
blueNoiseTile = N => { const save = Math.random; Math.random = mulberry(1); const m = _blue(N); Math.random = save; return m; };
return { ED, ORD, CHARSETS, LOOKS,
  render(over, frame, size){
    ctl = over; colormode = over.colormode; img = size;
    isVideo = frame != null; frameIndex = frame || 0;
    distMode = v('dist'); _okSrc = null;
    frameSeed = temporal().seed; fxSeed = Math.round(num('fxseed')) + frameSeed;
    Math.random = mulberry(fxSeed);
    renderAscii();
    return {lines: lastLines.map(l=>l.join('')), colors: lastColors};
  }};`;
// same generator as tests/parity.rs
let M;
function testImage(w, hh){
  const d = new Uint8ClampedArray(w*hh*4);
  const rnd = M.mulberry(12345);
  for(let y=0;y<hh;y++) for(let x=0;x<w;x++){
    const i=(y*w+x)*4, g=Math.round(x/(w-1)*255);
    let c;
    if(y < hh/4) c=[g,g,g];
    else if(y < hh/2) c=[g, 255-g, Math.round(y/(hh-1)*255)];
    else if(y < hh*3/4) c = ((x>>3)+(y>>3))&1 ? [230,40,60] : [20,180,200];
    else c=[rnd()*256|0, rnd()*256|0, rnd()*256|0];
    d.set([...c,255], i);
  }
  return {width:w, height:hh, data:d};
}
M = new Function('testImage', prelude + src + tail.replace('return { ED,', 'return { mulberry, ED,'))(testImage);

const cases = [];
function add(name, over={}, frame=null){
  const o = {acols:'48', ...over};
  const ctl = {...defaults, ...o};
  const size = {width:96, height:80};
  const r = M.render(ctl, frame, size);
  const cols = Math.round(+ctl.acols);
  const rows = Math.max(1, Math.round(cols*(size.height/size.width)*(6/Math.max(1, +ctl.fsize*+ctl.lh))));
  const braille = !!M.CHARSETS[ctl.charset].braille;
  let colors = null;
  // braille samples dots and colours at different sizes; both stubbed sizes still apply
  if(r.colors){ colors=[]; const a=r.colors.data; for(let i=0;i<a.length;i+=4) colors.push([a[i],a[i+1],a[i+2]]); }
  cases.push({name, cfg:o, frame, cols, rows, braille, lines:r.lines, colors});
}
// fsize 10 keeps the stubbed cell at 6 x 10
const base = {fsize:'10'};
for(const k of Object.keys(M.CHARSETS)){
  add(`charset ${k}`, {...base, charset:k});
  add(`charset inverted ${k}`, {...base, charset:k, rampinv:true, algo:'ord:bayer4'});
}
const algos = [...Object.keys(M.ED).map(k=>'ed:'+k), ...Object.keys(M.ORD).map(k=>'ord:'+k)];
for(const a of algos){
  add(`algo ${a}`, {...base, algo:a});
  add(`braille ${a}`, {...base, algo:a, charset:'braille', acols:'30'});
}
for(const d of ['2','3','5','9','32']){
  add(`depth ${d}`, {...base, charset:'dense', cdepth:d});
  add(`depth+offset ${d}`, {...base, cdepth:d, choff:'-27'});
}
for(const o of ['-100','-33','40','100']) add(`offset ${o}`, {...base, choff:o});
add('light paper', {...base, afg:'#111111', abg:'#f4f1e8'});
add('transparent', {...base, atrans:true, afg:'#404040'});
add('custom', {...base, charset:'custom', custom:'ABCdef. '});
add('custom empty', {...base, charset:'custom', custom:''});
add('custom single', {...base, charset:'custom', custom:'#'});
add('adjusted', {...base, bright:'14', contrast:'30', gamma:'1.6', noise:'25', invert:true, fxseed:'99', fxblur:'1', fxsharp:'40', fxscan:'30'});
add('dither controls ignored', {...base, palette:'sweetie', palmap:'luma', depth:'5', cmyk:true, algo:'ord:screen', dist:'perceptual', strength:'80', bias:'11', spread:'1.4', serp:false});
for(const ink of ['source','palette']){
  add(`ink ${ink}`, {...base, acolor:ink, palette:'sweetie'});
  add(`ink ${ink} adjusted`, {...base, acolor:ink, palette:'pico8', dist:'perceptual', sat:'160', contrast:'25', noise:'20', invert:true, colormode:'mono'});
  add(`ink ${ink} duo`, {...base, acolor:ink, levels:'5', rampcurve:'film'});
}
for(const t of ['noise','drift','jitter','flicker'])
  add(`temporal ${t}`, {...base, tvar:t, tvamt:'65', algo:'ord:bayer8', noise:'15'}, 13);
const looks = {};
for(const [k,l] of Object.entries(M.LOOKS)){
  const cfg = {...defaults, ...l.cfg, mode:l.mode, colormode:l.cm};
  looks[k] = cfg;
  if(l.mode==='ascii') add(`look ${k}`, {...l.cfg, mode:l.mode, colormode:l.cm});
}
fs.writeFileSync(path.join(__dirname, 'fixtures/goldens.json.gz'),
  zlib.gzipSync(JSON.stringify({defaults, looks, cases}), {level:9}));
console.log(`${cases.length} cases, ${Object.keys(looks).length} looks`);
