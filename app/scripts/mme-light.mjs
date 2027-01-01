// An untextured, deterministic PMX calibration scene. No external assets.
import {writeFileSync, mkdirSync} from 'node:fs';
import {resolve} from 'node:path';
import {deflateSync} from 'node:zlib';
const dir=resolve(process.argv[2]);
// Add visible outline weights and projected shadows to the same camera path.
const roles=process.argv[3]==='--roles';
mkdirSync(dir);
const out=(name,bytes)=>writeFileSync(resolve(dir,name),bytes,{flag:'wx'});
const TAU=2*Math.PI;
let v=[], groups=new Map();
const sub=(a,b)=>a.map((x,i)=>x-b[i]);
function face(a,b,c,color) {
 const A=v[a], U=sub(v[b],A), V=sub(v[c],A);
 const sign=[0,1,2].reduce((acc,i)=>acc+A[i+3]*(U[(i+1)%3]*V[(i+2)%3]-U[(i+2)%3]*V[(i+1)%3]),0);
 if(!groups.has(color))groups.set(color,[]);
 groups.get(color).push(a,...(sign>0?[b,c]:[c,b]));
}
function patch(uCount,vCount,point,color){
 const start=v.length;
 for(let j=0;j<=vCount;j++)for(let i=0;i<=uCount;i++){
  const a=v.length,b=a-uCount-1;
  v.push(point(i/uCount,j/vCount));
  if(i&&j){face(a,a-1,b,color);face(b,b-1,a-1,color)}
 }
}
function oval(x,y,z,a,b,c,color,shape=1,n=24) {
 const pow=(t,q)=>Math.sign(t)*Math.pow(Math.abs(t),q);
 patch(n,n/2,(u,t)=>{
  const r=Math.cos((t-0.5)*Math.PI);
  const f=[Math.sin(u*TAU)*r,Math.sin((t-.5)*Math.PI),-Math.cos(u*TAU)*r];
  const m=f.map((d,i)=>pow(d,2-shape)/[a,b,c][i]),k=Math.hypot(...m);
  return [x+a*pow(f[0],shape),y+b*pow(f[1],shape),z+c*pow(f[2],shape),...m.map(t=>t/k)]
 },color);
}
function box(x,y,z,a,b,c,color){
 for(let i=0;i<3;i++)for(let s of [-1,1])patch(1,1,(u,t)=>{
  const d=[0,0,0];d[i]=s;d[(i+1)%3]=2*u-1;d[(i+2)%3]=2*t-1;
  return [x+a*d[0],y+b*d[1],z+c*d[2],...d.map((_,j)=>i===j?s:0)];
 },color);
}
const white='fff1d0',navy='172637',deep='101725',blue='178590',red='e45526',metal='485469',aqua='59f8fc!',gold='ffc046!',sun='ff8b41';
function writePmx(name){
 const data=Buffer.alloc(6*1024*1024);let o=0;
 const u8=x=>{data[o++]=x},u16=x=>{data.writeUInt16LE(x,o);o+=2};
 const int=x=>{data.writeInt32LE(x,o);o+=4},f=x=>{data.writeFloatLE(x,o);o+=4};
 const str=x=>{const b=Buffer.from(x,'utf16le');int(b.length);o+=b.copy(data,o)};
 if(v.length>65535)throw Error('Too many vertices');
 for(const i of Buffer.from('PMX '))u8(i);
 f(2);[8,0,0,2,1,1,1,1,1].forEach(u8);
 [name,name,'Light study','Light study'].forEach(str);int(v.length);
 for(const vert of v){vert.forEach(f);f(0);f(0);u8(0);u8(0);f(roles?1:0)}
 int([...groups.values()].reduce((a,b)=>a+b.length,0));
 for(const g of groups.values())g.forEach(u16);
 int(0);int(groups.size);
 for(const [color,ids] of groups){
  const rgb=color.match(/../g).map(x=>parseInt(x,16)/255),lit=color.endsWith('!');
  str(color);str(color);
  rgb.map(x=>x*(lit?0.5:0.88)).forEach(f);f(1);const k=lit?0:color===metal?.40:.085;
  [k,k,k,lit?110:16].forEach(f);rgb.map(x=>x*(lit?0.9:.42)).forEach(f);
  const ink=roles&&name==='Lamp';
  u8(ink?30:12);(ink?[1,0,1,1,3]:[0,0,0,1,0]).forEach(f);[255,255,0,1,0].forEach(u8);str('');int(ids.length);
 }
 int(1);str('Root');str('Root');[0,0,0].forEach(f);u8(255);int(0);u16(30);[0,1,0].forEach(f);
 int(0);int(2);str('Root');str('Root');u8(1);int(1);u8(0);u8(0);
 str('表情');str('Exp');u8(1);int(0);int(0);int(0);
 out(name+'.pmx',data.subarray(0,o));v=[];groups.clear();
}
// Enamel survey drone with articulated feet, a visor and marker lamps.
oval(0,3.9,0,1.54,1.46,1.06,blue,.69,40);
oval(0,3.86,-.59,1.32,1.28,.66,white,.72,36);
oval(0,4.02,-1.19,.77,.56,.114,metal,.48);
for(let i=-1;i<2;i++)box(i*.36,4.04,-1.31,.083,.28,.02,i===1?gold:blue);
oval(0,5.5,0,.69,.69,.69,navy);
oval(0,7.18,0,2.32,1.80,1.52,white,.64,48);
oval(0,7.12,-.91,2.18,1.58,.87,blue,.63,40);
oval(0,7.06,-1.24,2.06,1.46,.72,deep,.62,40);
for(const s of [-1,1]){
 oval(s*.86,7.1,-1.914,.27,.54,.065,aqua,.88);
 oval(s*2.32,7.0,0,.53,.94,.86,red,.60);
 oval(s*2.8,7,0,.17,.64,.57,metal,.65);
 oval(s*1.79,4.35,0,.56,.56,.56,navy);
 oval(s*2.11,3.55,.02,.57,.94,.62,red,.8);
 oval(s*2.11,2.65,-.04,.52,.48,.57,metal,.75);
 oval(s*.89,2.23,0,.54,.92,.58,navy);
 oval(s*.89,1.43,0,.66,.7,.66,white,.68);
 oval(s*.89,.63,-.36,.82,.64,1,blue,.52);
 oval(s*.89,.25,-.36,.86,.26,1.05,navy,.42);
 oval(s*1.12,8.77,0,.28,.32,.28,metal);
}
box(1.12,9.36,0,.062,.6,.062,metal);
oval(1.12,9.94,0,.34,.34,.34,gold);
for(const [x,y,z,r,co] of [[-5.4,2,1,1.45,red],[5.7,1.3,-.45,1.3,blue],[-8,.88,-1,.88,white],[8,2.3,3,1.69,sun]]){
 oval(x,y,z,r,r,r,co,1,32);if(y>r+.01)box(x,(y-r+.35)*.5,z,r*.77,(y-r+.35)*.5,r*.77,metal);
}
for(let i=-4;i<=4;i++){
 const x=i*4.05;box(x,7,12,2,10,.4,i%2?'273951':'33445d');
 for(let j=0;j<4;j++)box(x+1.65,1.1+j*3.2,11.55,.074,1.03,.08,(i+j)%3===0?aqua:metal);
 for(let j=0;j<3;j++)oval(x-.4,3+j*3.5,11.5,.24,.24,.13,(j+i)%2?gold:aqua,1,12);
}
for(const s of [-1,1]){
 box(9.6*s,3.9,-4,.27,4,.26,blue);
 for(let i=0;i<4;i++) oval(9.6*s,2+i*1.8,-4,.49,.49,.49,i%2?gold:aqua);
}
writePmx('Lamp');
for(let i=-7;i<7;i++)for(let j=-5;j<5;j++)
 box((i+.5)*3.6,-.105,(j+.5)*3.6,1.783,.10,1.783,(i+j)%2?'53657a':'627487');
box(0,-.24,0,26,.1,19,navy);writePmx('Tiles');
const actor=(name)=>({path:resolve(dir,name+'.pmx'),motion:{name,hidden_all:false,bones:{},faces:{},camera:[],lights:[],switches:[],shadows:[],physics_off:{}},accessory:[]});
const keys=[0,30,60].map((frame,i)=>({frame,target:[0,4.55,0],distance:i===1?-24:-28,fov:29,rotation:[-.16,(i-1)*.28,0],perspective:true,curves:Array(6).fill([20,20,107,107])}));
const scene={format:'M3WE',version:2,width:640,height:360,end:60,actors:[actor('Lamp'),actor('Tiles')],camera:keys,lights:[{frame:0,color:[.602,.602,.602],direction:[-.5,-1,.5]}],shadows:[{frame:0,mode:0,distance:.01125}],settings:{source_folder:dir,actor_guids:['155fd7f7-0064-4ae8-be1e-ae50fd350d58','417b90c7-8aca-4c42-be18-558633780fa8'],pmm_view:{info:false,axes:false,display_end:60},job:{width:640,height:360,start:0,end:60,fps:30,scale:1,style:{look:'mmd',edges:false,ground:false,shadows:'off'},transparent:false}}};
if(roles){
 scene.shadows[0].mode=1;
 Object.assign(scene.settings.job.style,{edges:true,ground:true,shadows:'scene'});
}
const bytes=Buffer.from(JSON.stringify(scene)),header=Buffer.from('4d3357450d0a1a0a0200000000000000','hex');header.writeUInt32LE(bytes.length,12);
out('Light.m3we',Buffer.concat([header,deflateSync(bytes)]));
