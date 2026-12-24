// The only persistent state is Stack. Presentation choices (wipe, picker,
// selection, zoom and disclosure) belong to the current workspace.
export type Name=[string,string]
export const names={
  natural:['ナチュラル','Natural'],portrait:['背景ぼかし','Portrait'],
  live:['ライブ','Live'],sunset:['夕暮れ','Sunset'],
  pastel:['淡い光','Soft light'],retro:['レトロフィルム','Vintage film'],
  mono:['モノクロ','Monochrome'],plain:['未適用','None']
} satisfies Record<string,Name>
export type Preset=keyof typeof names
export const presetKeys=(Object.keys(names) as Preset[]).filter(key=>key!=='plain')
export const presetHints:Record<Preset,Name>={
  natural:['暗部を明るく、色は控えめに','Lift shadows gently'],
  portrait:['モデルを残して背景とステージをぼかす','Blur the background and stage only'],
  live:['現在のフレームでグローが最大','Glow peaks at the playhead'],
  sunset:['暖かい夕暮れの光','Warm evening light'],
  pastel:['淡い色と柔らかな光','Soft pastel tones'],
  retro:['暖色と細かな粒子','Warm tones and fine grain'],
  mono:['白黒で明暗を強調','High-contrast black and white'],
  plain:['調整レイヤーをすべて削除','Remove all adjustment layers']
}
export const modes:Record<string,Name>={normal:['通常','Normal'],multiply:['乗算','Multiply'],dark:['比較（暗）','Darken'],screen:['スクリーン','Screen'],add:['加算','Add'],light:['比較（明）','Lighten'],overlay:['オーバーレイ','Overlay'],soft:['ソフトライト','Soft light'],hard:['ハードライト','Hard light'],diff:['差の絶対値','Difference']}
export const luts:Record<string,Name>={film:['フィルム','Film'],sky:['青空','Blue sky'],dusk:['夕焼け','Golden hour'],faded:['淡いトーン','Faded']}
export const colors=['#83aaff','#64c9b0','#b395ee','#dfaa6e','#81bfdd','#ca889a']
export const ALL=-1, STAGE=-2, MISSING=-3
export type Kind='color'|'curve'|'grade'|'glow'|'blur'|'vignette'|'grain'|'lut'|'focus'|'noise'
export type Channel={value:number,keys:[number,number][]}
export type Effect={id:number,enabled:boolean,kind:Kind,params:Record<string,Channel>,dark?:number[],light?:number[],only?:boolean,lut?:string,focus?:number,depthMap?:boolean,backgroundOnly?:boolean,colored?:boolean,animated?:boolean}
export type Title={body:string,font:string,bold:boolean,size:number,spacing:number,leading:number,
  align:'left'|'center'|'right',fill:number[],outline:number[],stroke:number,shadow:number,
  x:Channel,y:Channel,scale:Channel,rotation:Channel}
export type Layer={id:number,name:string,enabled:boolean,color:number,target:number,start:number,end:number,mode:string,opacity:Channel,effects:Effect[],
  text?:Title,fadeIn:number,fadeOut:number,join?:{next:number,frames:number}}
export const maxLayers=128
export type Stack={layers:Layer[],preset?:Preset|null}
export type Param={label:Name,min:number,max:number,initial:number,step:number,unit:string}
const p=(ja:string,en:string,min:number,max:number,initial:number,step=1,unit=''):Param=>({label:[ja,en],min,max,initial,step,unit})
const percent=(ja:string,en:string,initial:number,max=100)=>p(ja,en,0,max,initial,1,'%')
export const opacity=percent('不透明度','Opacity',100)
export const tools:Record<Kind,{name:Name,params:Record<string,Param>}>={
  color:{name:['色調補正','Color correction'],params:{
    ev:p('露出','Exposure',-2,2,0,.01),con:p('コントラスト','Contrast',-100,100,0),
    hi:p('ハイライト','Highlights',-100,100,0),lo:p('シャドウ','Shadows',-100,100,0),
    sat:p('彩度','Saturation',-100,100,0),temp:p('色温度','Temperature',-100,100,0)}},
  curve:{name:['トーンカーブ','Tone curve'],params:{p1:percent('暗部','Shadows',25),p2:percent('中間調','Midtones',50),p3:percent('明部','Highlights',75)}},
  grade:{name:['グラデーションマップ','Gradient map'],params:{mix:percent('適用量','Amount',50),middle:p('中間点','Midpoint',10,90,50,1,'%')}},
  lut:{name:['カラーLUT','Color LUT'],params:{mix:percent('適用量','Amount',75)}},
  glow:{name:['グロー','Glow'],params:{threshold:percent('しきい値','Threshold',70),radius:p('半径','Radius',1,80,28),power:percent('強さ','Intensity',115,300)}},
  blur:{name:['ぼかし','Blur'],params:{radius:p('半径','Radius',0,32,5,.1),mix:percent('適用量','Amount',70)}},
  focus:{name:['被写界深度','Depth of field'],params:{radius:p('ぼけの半径','Blur radius',0,40,6,.1),mix:percent('適用量','Amount',100)}},
  vignette:{name:['周辺減光','Vignette'],params:{power:percent('強さ','Intensity',42),width:percent('範囲','Extent',58),soft:percent('ぼかし','Feather',70)}},
  grain:{name:['フィルム粒子','Film grain'],params:{power:percent('強さ','Intensity',22),size:p('粒の大きさ','Size',1,5,1)}},
  noise:{name:['ノイズ','Noise'],params:{
    power:percent('強さ','Intensity',10),size:p('粒の大きさ','Size',1,12,1),seed:p('シード値','Seed',0,9999,0)}}
}
export const bound=(v:number,lo:number,hi:number)=>Math.max(lo,Math.min(hi,v))
export const ids=(stack:Stack)=>{
  let n=stack.layers.reduce((v,l)=>Math.max(v,l.id,...l.effects.map(f=>f.id)),0)
  return ()=>++n
}
export const channel=(value:number):Channel=>({value,keys:[]})
export const depthParams={
  offset:p('ピント位置','Focus offset',-100,100,0,.1),
  falloff:p('変化の幅','Falloff',.1,100,12,.1)
}
export function setDepthMap(effect:Effect,enabled:boolean) {
  effect.depthMap=enabled
  if(enabled) {
    effect.params.offset??=channel(depthParams.offset.initial)
    effect.params.falloff??=channel(depthParams.falloff.initial)
  }
}
export function title(body:string,[w,h]:number[]):Title{
  const size=bound(Math.round(h/14),14,320)
  return {body,font:'Yu Gothic UI',bold:true,size,spacing:0,leading:0,align:'center',fill:[255,255,255],
    outline:[24,28,38],stroke:Math.round(size/28),shadow:60,x:channel(w/2),y:channel(Math.round(h*.8)),
    scale:channel(100),rotation:channel(0)}
}
export function at(c:Channel,t:number){
  const keys=c.keys
  if(!keys.length)return c.value
  const n=keys.findIndex(([x])=>x>=t)
  if(n===-1)return keys[keys.length-1][1]
  if(n===0)return keys[0][1]
  const [x,a]=keys[n-1],[y,b]=keys[n]
  return a+(b-a)*((t-x)/(y-x))
}
export function setValue(c:Channel,t:number,value:number,add=false){
  if(!c.keys.length&&!add){c.value=value;return}
  const existing=c.keys.find(k=>k[0]===t)
  if(existing)existing[1]=value
  else{c.keys.push([t,value]);c.keys.sort((a,b)=>a[0]-b[0])}
}
export function toggle(c:Channel,t:number){
  const j=c.keys.findIndex(k=>k[0]===t)
  if(j===-1)setValue(c,t,at(c,t),true)
  else{c.value=c.keys[j][1];c.keys.splice(j,1)}
}
export function channels(l:Layer){return [l.opacity,...(l.text?[l.text.x,l.text.y,l.text.scale,l.text.rotation]:[]),...l.effects.flatMap(f=>Object.values(f.params))]}
export const lengthOf=(l:Layer)=>l.end-l.start+1
export const joinWidth=(a:Layer,b:Layer)=>Math.min(a.join?.frames??0,lengthOf(a),lengthOf(b))
export function normalizeLayers(layers:Layer[]){
  for(const [i,l] of layers.entries()){
    const b=layers[i+1]
    if(l.join&&(!b||l.join.next!==b.id||l.end+1!==b.start||!!l.text!==!!b.text))delete l.join
    l.fadeIn=bound(l.fadeIn??0,0,l.end-l.start)
    l.fadeOut=bound(l.fadeOut??0,0,l.end-l.start)
  }
}
// A split is lossless at every time sample. Keep handles outside each trim
// so widening a clip also restores the source interpolation.
export function splitLayer(layers:Layer[],id:number,frame:number,uid:()=>number){
  const i=layers.findIndex(l=>l.id===id),a=layers[i]
  if(!a||frame<=a.start||frame>a.end||layers.length>=maxLayers)return
  const b=structuredClone(a)
  b.id=uid();b.effects.forEach(f=>f.id=uid())
  a.end=frame-1;b.start=frame;a.fadeOut=0;b.fadeIn=0
  a.join={next:b.id,frames:0}
  layers.splice(i+1,0,b)
  return b
}
export function roll(a:Layer,b:Layer,frame:number){
  b.start=bound(frame,a.start+1,b.end);a.end=b.start-1
}
export function setDissolve(a:Layer,b:Layer,frames:number){
  if(a.end+1!==b.start||!!a.text!==!!b.text)return
  a.join={next:b.id,frames:bound(Math.round(frames),0,Math.min(lengthOf(a),lengthOf(b)))}
  if(frames>0){a.fadeOut=0;b.fadeIn=0}
}
export function layerGroups(layers:Layer[]){
  const groups:Layer[][]=[]
  for(const layer of layers){
    const g=groups.at(-1)
    if(g?.at(-1)?.join?.next===layer.id)g.push(layer)
    else groups.push([layer])
  }
  return groups
}
export function markers(l:Layer){
  return [...new Set(channels(l).flatMap(c=>c.keys.map(k=>k[0])))].sort((a,b)=>a-b)
}
export function trim(l:Layer,side:'start'|'end',frame:number,end:number){
  if(side==='start')l.start=bound(frame,0,Math.min(l.end,end))
  else l.end=bound(frame,l.start,Math.max(end,l.start))
}
// The same delta applies to both sides of a cut, including keys outside
// each trim. Alt explicitly separates a clip from the rest of its row.
export function moveGroup(layers:Layer[],id:number,delta:number,end:number,detach:boolean){
  const group=detach?layers.filter(l=>l.id===id):layerGroups(layers).find(g=>g.some(l=>l.id===id))
  if(!group?.length)return
  let low=Infinity,high=0
  for(const l of group){
    low=Math.min(low,l.start);high=Math.max(high,l.end)
    for(const c of channels(l))for(const [t] of c.keys){
      low=Math.min(low,t);high=Math.max(high,t)
    }
  }
  const n=bound(delta,-low,Math.max(0,end-high))
  for(const l of group){
    l.start+=n;l.end+=n
    for(const c of channels(l))for(const k of c.keys)k[0]+=n
  }
}
export function moveKey(l:Layer,t:number,newTime:number){
  const tracks=channels(l).filter(c=>c.keys.some(k=>k[0]===t))
  if(tracks.some(c=>c.keys.some(k=>k[0]===newTime)))return t
  for(const c of tracks){
    c.keys.find(k=>k[0]===t)![0]=newTime
    c.keys.sort((a,b)=>a[0]-b[0])
  }
  return newTime
}
export function makeEffect(id:number,kind:Kind,focus:number,values:Record<string,number>={}):Effect{
  const params=Object.fromEntries(Object.entries(tools[kind].params).map(([k,d])=>[k,channel(values[k]??d.initial)]))
  const effect:Effect={id,kind,params,enabled:true}
  if(kind==='grade')return {...effect,dark:[23,37,76],light:[253,219,192]}
  if(kind==='focus'){
    effect.focus=focus
    effect.backgroundOnly=true
    setDepthMap(effect,true)
    return effect
  }
  if(kind==='lut')return {...effect,lut:'film'}
  if(kind==='noise')return {...effect,colored:false,animated:true}
  return effect
}
export function addLayer(id:number,name:string,end:number,color:number,effects:Effect[]):Layer{
  return {id,name,enabled:true,color:color%colors.length,target:ALL,start:0,end,mode:'normal',opacity:channel(100),effects,fadeIn:0,fadeOut:0}
}
export function preset(key:Preset,actor:number,end:number,frame:number,english=false):{stack:Stack,selected:number}{
  const label=(ja:string,en:string)=>english?en:ja
  let seq=0
  const fx=(kind:Kind,values?:Record<string,number>)=>makeEffect(++seq,kind,actor,values)
  const layer=(name:string,color:number,effects:Effect[])=>addLayer(++seq,name,end,color,effects)
  if(key==='plain')return {stack:{preset:key,layers:[]},selected:0}
  const stackOf=(selected:Layer,...layers:Layer[])=>({stack:{preset:key,layers},selected:selected.id})
  if(key==='natural'){
    // One full-frame color operation. No ID pass, blur or time keys.
    const tone=layer(label('明るさと色調','Light and color'),1,[
      fx('color',{ev:.16,con:3,hi:-22,lo:27,sat:4,temp:3})])
    return stackOf(tone,tone)
  }
  if(key==='portrait'){
    const focus=layer(label('背景ぼかし','Background blur'),4,[fx('focus',{radius:6.5,mix:100})])
    return stackOf(focus,focus)
  }
  if(key==='retro'){
    const lut=fx('lut',{mix:68})
    lut.lut='faded'
    const warmth=layer(label('フィルムの色','Film tones'),3,[
      fx('color',{ev:.08,con:12,hi:-15,lo:6,sat:-26,temp:37}),lut])
    const texture=layer(label('粒子と周辺減光','Grain and vignette'),0,[
      fx('grain',{power:13,size:1}),fx('vignette',{power:34,width:47,soft:78})])
    return stackOf(warmth,texture,warmth)
  }
  if(key==='mono'){
    const bw=layer(label('モノクロ','Monochrome'),0,[
      fx('color',{con:22,sat:-100,ev:.08,lo:4,hi:-16}),fx('grain',{power:24}),fx('vignette',{width:68})])
    return stackOf(bw,bw)
  }
  // A look has no implicit subject. Only the depth-of-field preset needs a focal model.
  const sunset=key==='sunset',pale=key==='pastel'
  const tone=fx('color',pale?{ev:.19,con:-17,hi:-6,lo:28,sat:-9,temp:6}:
    sunset?{ev:.08,con:9,hi:-19,lo:14,sat:10,temp:32}:
    {ev:.03,con:12,hi:-20,lo:12,sat:14,temp:-10})
  const grade=fx('grade',{mix:sunset?32:pale?22:19,middle:pale?49:43})
  grade.dark=sunset?[53,20,61]:pale?[132,111,174]:[12,22,76]
  grade.light=sunset?[255,178,97]:pale?[255,245,237]:[186,211,255]
  const base=layer(label('色調と明るさ','Color and light'),sunset?3:pale?2:4,[tone,grade])
  if(!pale)base.effects.push(fx('vignette',{power:sunset?24:28,width:43,soft:78}))
  const glow=fx('glow',{threshold:pale?55:70,radius:34,power:pale?115:145})
  glow.only=true
  const lights=layer(label('光のにじみ','Light bloom'),0,[glow])
  lights.mode='screen'
  const peak=pale?38:sunset?42:56
  lights.opacity.value=peak
  lights.start=Math.max(0,frame-28);lights.end=Math.min(end,frame+26)
  if(!pale){
    if(frame>0)lights.opacity.keys.push([Math.max(0,frame-26),0])
    lights.opacity.keys.push([frame,peak])
    if(frame<end)lights.opacity.keys.push([Math.min(end,frame+23),0])
  }
  return stackOf(base,lights,base)
}

// Piecewise cubic Hermite interpolation shared with composite.wgsl.
export function curvePath(v:number[]){
  const d=v.slice(1).map((y,i)=>y-v[i])
  const slopes=[d[0],...d.slice(1).map((y,i)=>d[i]*y<=0?0:2*d[i]*y/(d[i]+y)),d[3]]
  return d.reduce((s,_,i)=>s+' C'+(i*25+25/3)+' '+(100-v[i]-slopes[i]/3)+' '+(i*25+50/3)+' '+(100-v[i+1]+slopes[i+1]/3)+' '+(25*i+25)+' '+(100-v[i+1]),'M0 100')
}
