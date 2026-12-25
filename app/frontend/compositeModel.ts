// The only persistent state is Stack. Presentation choices (wipe, picker,
// selection, zoom and disclosure) belong to the current workspace.
export type Name=[string,string]
const looks={
  clean:['ナチュラル','Natural'],
  clear:['クリア','Clear'],
  softPortrait:['ポートレート','Portrait'],
  anime:['劇場アニメ','Cinematic anime'],
  cel:['セルアニメ','Cel animation'],
  memory:['回想','Memory'],
  teal:['ティール＆オレンジ','Teal & orange'],
  bleach:['銀残し','Bleach bypass'],
  blueHour:['ブルーアワー','Blue hour'],
  goldenHour:['ゴールデンアワー','Golden hour'],
  highKey:['ハイキー','High key'],
  concert:['ライブステージ','Live stage'],
  duotone:['デュオトーン','Duotone'],
  cel90:['90年代アニメ','90s anime'],
  film8:['8mmフィルム','8 mm film'],
  instant:['インスタント','Instant film'],
} satisfies Record<string,Name>
export type Look=keyof typeof looks
export const names={
  ...looks,
  natural:['ナチュラル','Natural'],portrait:['背景ぼかし','Portrait'],
  live:['ライブ','Live'],sunset:['夕暮れ','Sunset'],
  pastel:['淡い光','Soft light'],retro:['レトロフィルム','Vintage film'],
  mono:['モノクロ','Monochrome'],plain:['未適用','None']
} satisfies Record<string,Name>
export type Preset=keyof typeof names
export const presetKeys=Object.keys(looks) as Look[]
export const presetHints:Record<Preset,Name>={
  clean:['肌の影と白い床の明るさを整える','Gently balance highlights and shadows'],
  clear:['澄んだ白と鮮やかな青','Bright whites and vivid blues'],
  softPortrait:['人物を残し、背景を柔らかく','Soft background and warm skin'],
  anime:['紺色の影と金色の光','Deep blue shadows and golden light'],
  cel:['段階的な陰影と鮮明な色','Stepped shading and crisp colors'],
  memory:['白い縁取りと淡い暖色','Pale warm tones and white edges'],
  teal:['青緑の影とオレンジの光','Cool shadows and warm highlights'],
  bleach:['低彩度と硬いコントラスト','Muted color and hard contrast'],
  blueHour:['夕闇の青と暖かい照明','Indigo dusk and warm lights'],
  goldenHour:['赤茶色の影と琥珀色の光','Amber light and russet shadows'],
  highKey:['明るく透明感のある白','Airy, luminous whites'],
  concert:['暗いステージに人物と照明を浮かべる','Emphasize performers and stage lights'],
  duotone:['濃い紫とコーラルの2色','Violet and coral'],
  cel90:['温かい白と細かな粒子','Warm whites and fine grain'],
  film8:['暗い四隅と粗い粒子','Dark corners and coarse grain'],
  instant:['ミント色の影と淡いクリーム色の光','Mint shadows and creamy whites'],
  natural:['暗部を明るく、色は控えめに','Lift shadows gently'],
  portrait:['モデルを残して背景とステージをぼかす','Blur the background and stage only'],
  live:['ステージの光を強調','Emphasize stage lighting'],
  sunset:['暖かい夕暮れの光','Warm evening light'],
  pastel:['淡い色と柔らかな光','Soft pastel tones'],
  retro:['暖色と細かな粒子','Warm tones and fine grain'],
  mono:['白黒で明暗を強調','High-contrast black and white'],
  plain:['調整レイヤーをすべて削除','Remove all adjustment layers']
}
export const modes:Record<string,Name>={normal:['通常','Normal'],multiply:['乗算','Multiply'],dark:['比較（暗）','Darken'],screen:['スクリーン','Screen'],add:['加算','Add'],light:['比較（明）','Lighten'],overlay:['オーバーレイ','Overlay'],soft:['ソフトライト','Soft light'],hard:['ハードライト','Hard light'],diff:['差の絶対値','Difference']}
export const luts:Record<string,Name>={...looks,film:['フィルム','Film'],sky:['青空','Blue sky'],dusk:['夕焼け','Sunset'],faded:['淡いトーン','Faded']}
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
  vignette:{name:['ビネット','Vignette'],params:{
    amount:p('強さ','Amount',-100,100,-35,1,'%'),size:percent('範囲','Size',50),soft:percent('ぼかし','Feather',75),
    roundness:p('丸み','Roundness',-100,100,0,1,'%'),centerX:percent('中心 X','Center X',50),
    centerY:percent('中心 Y','Center Y',50),protect:percent('明部の保護','Protect highlights',24)}},
  grain:{name:['フィルム粒子','Film grain'],params:{power:percent('強さ','Intensity',22),size:p('粒の大きさ','Size',1,5,1)}},
  noise:{name:['ノイズ','Noise'],params:{
    power:percent('強さ','Intensity',10),size:p('粒の大きさ','Size',1,12,1),seed:p('シード値','Seed',0,9999,0)}}
}
const legacyVignette={power:percent('強さ','Intensity',42),width:percent('範囲','Extent',58),soft:percent('ぼかし','Feather',70)}
export function effectParams(f:Effect):Record<string,Param>{
  return f.kind==='vignette'&&f.params.power?legacyVignette:tools[f.kind].params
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
// Joined segments share a track. Moving just one would break its dissolve.
export function moveTrack(layers:Layer[],id:number,destination:number){
  const groups=layerGroups(layers)
  const position=(key:number)=>groups.findIndex(g=>g.some(l=>l.id===key))
  const from=position(id),to=position(destination)
  if(from<0||to<0||from===to)return false
  groups.splice(to,0,...groups.splice(from,1))
  layers.splice(0,layers.length,...groups.flat())
  return true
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
  if(kind==='vignette')return {...effect,dark:[0,0,0],light:[255,255,255]}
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
// A single layer controls the strength of a look. Its effects stay independently editable.
const recipes:Record<Look,[amount:number,size:number,feather:number,haze:number,bloom:number,grain:number]>={
  clean:[0,54,72,0,0,0],
  clear:[-13,62,80,0,0.11,0],
  softPortrait:[-32,49,85,0,0.32,0],
  anime:[-23,56,80,0,0.59,0],
  cel:[0,57,57,0,0,0],
  memory:[70,37,88,0.24,0.64,1],
  teal:[-32,45,86,0,0.22,1],
  bleach:[-39,48,55,0,0.07,5],
  blueHour:[-35,49,78,0,0.5,1],
  goldenHour:[-19,58,70,0.04,0.54,1],
  highKey:[28,53,80,0.06,0.32,0],
  concert:[-60,41,73,0,0.63,0],
  duotone:[-18,48,67,0,0,1],
  cel90:[-26,49,85,0.29,0.24,5],
  film8:[-73,39,42,0.3,0.22,12],
  instant:[-23,55,75,0.11,0.17,4],
}
const aliases={natural:'clean',portrait:'softPortrait',sunset:'goldenHour',pastel:'memory',live:'concert',retro:'film8'} as const
export function preset(key:Preset,actor:number,end:number,_frame:number,english=false):{stack:Stack,selected:number}{
  if(key==='plain')return {stack:{preset:key,layers:[]},selected:0}
  const effects:Effect[]=[]
  const add=(kind:Kind,values?:Record<string,number>)=>{
    const effect=makeEffect(effects.length+2,kind,actor,values)
    effects.push(effect)
    return effect
  }
  if(key==='mono')add('color',{con:22,sat:-100,ev:.08,lo:4,hi:-16})
  else{
    const look=Object.hasOwn(aliases,key)?aliases[key as keyof typeof aliases]:key as Look
    const [amount,size,soft,haze,bloom,grain]=recipes[look]
    if(look==='softPortrait'&&actor>=0)add('focus',{radius:9,mix:100})
    else if(haze||look==='softPortrait')add('blur',{radius:6,mix:Math.round((haze||.12)*100)})
    add('lut',{mix:100}).lut=look
    if(bloom)add('glow',{threshold:look==='concert'?78:70,radius:34,power:Math.round(bloom*(look==='concert'?155:100))})
    if(grain)add('grain',{power:grain*2,size:look==='film8'?2:1})
    if(amount)add('vignette',{amount,size,soft})
  }
  const layer=addLayer(1,names[key][english?1:0],end,1,effects)
  return {stack:{preset:key,layers:[layer]},selected:layer.id}
}

// Piecewise cubic Hermite interpolation shared with composite.wgsl.
export function curvePath(v:number[]){
  const d=v.slice(1).map((y,i)=>y-v[i])
  const slopes=[d[0],...d.slice(1).map((y,i)=>d[i]*y<=0?0:2*d[i]*y/(d[i]+y)),d[3]]
  return d.reduce((s,_,i)=>s+' C'+(i*25+25/3)+' '+(100-v[i]-slopes[i]/3)+' '+(i*25+50/3)+' '+(100-v[i+1]+slopes[i+1]/3)+' '+(25*i+25)+' '+(100-v[i+1]),'M0 100')
}
