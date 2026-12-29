const {chromium}=require('playwright'),fs=require('fs');
const STYLES=['ascii','mac','win','material'],MODES=['dark','light'];
(async()=>{const dir=__dirname,b=await chromium.launch({args:['--allow-file-access-from-files']}),base='file://'+dir+'/app.html';const errs=[];
 const open=async(q,o={})=>{const c=await b.newContext({viewport:{width:1440,height:900},...o}),p=await c.newPage();p.on('pageerror',e=>errs.push(e.message));await p.goto(base+'?'+q);await p.waitForFunction(()=>document.title==='ready');return [p,c]};
 for(const s of STYLES)for(const t of MODES){let [p,c]=await open(`style=${s}&t=${t}`,{deviceScaleFactor:2});await p.screenshot({path:`${dir}/${s}-${t}.png`});await c.close();
  [p,c]=await open(`style=${s}&t=${t}&sheet=1`,{deviceScaleFactor:1.5});await p.screenshot({path:`${dir}/panels-${s}-${t}.png`,fullPage:true});await c.close()}
 // nothing may stick out of its panel, in any style
 const over={};for(const s of STYLES){const [p,c]=await open(`style=${s}&sheet=1`);const n=await p.evaluate(()=>[...document.querySelectorAll('#sheet .panel')].flatMap(pn=>{const b=pn.getBoundingClientRect();return [...pn.querySelectorAll('*')].filter(e=>{const r=e.getBoundingClientRect();return r.width&&!e.classList.contains('k')&&(r.right>b.right+1||r.left<b.left-1||(e.classList.contains('t')&&e.scrollWidth>e.parentElement.clientWidth+1&&e.parentElement.classList.contains('row')))}).map(e=>pn.querySelector('h2').textContent)}));if(n.length)over[s]=[...new Set(n)];await c.close()}
 // every transition must end exactly where a fresh load of the target style starts
 const snap=p=>p.evaluate(()=>[...document.querySelectorAll('body *:not(script)')].map(e=>{const s=getComputedStyle(e),r=e.getBoundingClientRect();return [s.backgroundColor,s.color,s.borderTopLeftRadius,s.borderTopWidth,s.fontFamily,s.opacity,s.display,Math.round(r.x),Math.round(r.y),Math.round(r.width),Math.round(r.height)].join(',')}));
 const want={};for(const s of STYLES)for(const t of MODES){const [p,c]=await open(`style=${s}&t=${t}&ob=1`);await p.waitForTimeout(400);want[s+t]=await snap(p);await c.close()}
 let n=0,bad=[],mid=0;const [p,c]=await open('style=ascii&t=dark&ob=1');await p.waitForTimeout(400);
 for(const a of Object.keys(want))for(const z of Object.keys(want))if(a!==z){const f=k=>[k.replace(/dark|light/,''),k.match(/dark|light/)[0]];
  await p.evaluate(([s,t])=>morph(s,t),f(a));await p.waitForTimeout(120);
  const running=p.evaluate(([s,t])=>morph(s,t),f(z));await p.waitForTimeout(420);
  if(await p.evaluate(()=>document.getAnimations().length))mid++;await running;await p.waitForTimeout(150);
  const got=await snap(p),d=got.filter((v,i)=>v!==want[z][i]).length;n++;if(d)bad.push(`${a}->${z}: ${d}`)}
 await c.close();
 const [v,vc]=await open('style=ascii&t=dark&ob=1',{recordVideo:{dir:dir+'/vid',size:{width:1440,height:900}}});await v.evaluate(()=>onboard());const path=await v.video().path();await vc.close();fs.renameSync(path,dir+'/onboarding.webm');
 console.log(JSON.stringify({transitions:n,animatedMidway:mid,mismatched:bad.slice(0,8),badCount:bad.length,errors:errs.slice(0,3),overflow:over}));await b.close()})();
