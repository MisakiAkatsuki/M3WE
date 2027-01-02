import {commandKey} from './platform'
import {composing} from './typing'
import {useState,useRef} from 'react'
import {atom,shared,clamp,send,t} from './store'
import type {Workspace} from './store'
import {Btn,NumberBox,Icon} from './widgets'
import './curves.css'

export const easeOpen=shared('curves',false)
export const shapes=[[20,20,107,107],[53,0,127,127],[0,0,74,127],[53,0,74,127]]
export const shapeNames=()=>[t('リニア','Linear'),t('イーズイン','Ease in'),t('イーズアウト','Ease out'),t('イーズイン・アウト','Ease in/out')]
const linked=atom({target:'',axes:[] as number[]})
const copied=atom<null|{source:(number[]|null)[],fallback:number[],origin:string}>(null)
const lane=(a:number)=>a<3?a:a<6?3:a-2
const axis=(n:number)=>n<4?n:n+2
export function useEase(s:Workspace){
  const remembered=linked.use()
  const id=s.tab+'/'+JSON.stringify(s.target)+'/'+lane(s.axis)
  const basic=[lane(s.axis)]
  const channels=remembered.target===id?remembered.axes:basic
  const axes=channels.map(axis)
  const choose=(values:number[],primary=channels[0])=>{
    linked.set({target:s.tab+'/'+JSON.stringify(s.target)+'/'+primary,axes:values})
    if(lane(s.axis)!==primary)void send('choose',{target:s.target,axis:axis(primary)})
  }
  const curves=s.graph[1]?.curves
  const enabled=!s.curveBlock&&!!curves&&lane(s.axis)<curves.length
  const xyz=enabled&&axes.length===3&&axes.every(a=>a<3)
  const toggle=()=>xyz?choose(basic,lane(s.axis)):choose([0,1,2],s.axis<3?s.axis:0)
  const set=(curve:number[])=>send('ease',{axes,change:{kind:'set',curve}})
  const adjust=(curve:number[],indices:number[])=>send('ease',{axes,change:{kind:'adjust',value:curve.map((v,i)=>indices.includes(i)?v:null)}})
  return {enabled,axes,channels,choose,xyz,toggle,set,adjust}
}
export function Shape({c,fall=false}:{c:number[],fall?:boolean}){
  return <svg width="35" height="18" viewBox="0 0 35 18" aria-hidden style={fall?{transform:"scaleY(-1)"}:undefined}>
    <path d={'M1 17C'+[1+33*c[0]/127,17-16*c[1]/127,1+33*c[2]/127,17-16*c[3]/127,34,1].join(' ')} stroke="currentColor" fill="none" strokeWidth="1.5"/>
  </svg>
}
function Bezier({s,shape,different}:{s:Workspace,shape:number[],different:number[][]}){
  const [ghost,move]=useState<number[]|null>(null)
  const handle=useRef(0)
  const c=ghost??shape
  const {adjust}=useEase(s)
  const path=(a:number[])=>'M0 127C'+[a[0],127-a[1],a[2],127-a[3],127,0].join(' ')
  function at(e:React.PointerEvent<SVGSVGElement>){
    const rect=e.currentTarget.getBoundingClientRect()
    return [e.clientX-rect.left,e.clientY-rect.top].map(v=>clamp(Math.round(v*147/rect.width-10),0,127))
  }
  return <svg className="ease-plot" viewBox="-10 -10 147 147" role="group" aria-label={t('補間曲線の制御点','Curve control points')}
    onPointerDown={e=>{
      if(e.button!==0)return
      const [x,y]=at(e)
      handle.current=Math.hypot(x-c[0],127-y-c[1])<=Math.hypot(x-c[2],127-y-c[3])?0:2
      e.currentTarget.setPointerCapture(e.pointerId);move(c)
    }}
    onPointerMove={e=>{
      if(!e.currentTarget.hasPointerCapture(e.pointerId))return
      const [x,y]=at(e), next=[...shape]
      next[handle.current]=x;next[handle.current+1]=127-y
      move(next)
    }} onPointerUp={e=>{
      if(!ghost||!e.currentTarget.hasPointerCapture(e.pointerId))return
      if(ghost!==shape)void adjust(ghost,[handle.current,handle.current+1])
      move(null)
    }} onLostPointerCapture={()=>move(null)}>
    {[0,31.75,63.5,95.25,127].map(i=><path key={i} d={'M0 '+i+'h127 M'+i+' 0v127'} stroke="var(--line)" strokeWidth=".6"/>)}
    <path d="M0 127L127 0" stroke="var(--faint)" strokeWidth=".7" strokeDasharray="3,3"/>
    {different.map((a,n)=><path key={n} fill="none" stroke="var(--faint)" strokeWidth=".9" d={path(a)}/>)}
    <path d={path(c)} stroke="var(--accent)" fill="none" strokeWidth="1.8"/>
    {[0,2].map(i=><g key={i}><path d={(i?'M127 0':'M0 127')+'L'+c[i]+' '+(127-c[i+1])} stroke="var(--soft)" strokeWidth=".9"/>
      <circle r="3.6" cx={c[i]} cy={127-c[i+1]} fill="var(--layer)" stroke="var(--hot)" strokeWidth="1.35">
        <title>{(i?'2　':'1　')+c[i]+' / '+c[i+1]}</title>
      </circle></g>)}
  </svg>
}
export function EasePanel({s}:{s:Workspace}){
  const {enabled,axes,channels,choose,xyz,toggle,set,adjust}=useEase(s)
  const transfer=copied.use()
  const [name,change]=useState('')
  const [remove,confirm]=useState<string|null>(null)
  const [saving,setSaving]=useState(false)
  if(!enabled||!s.interval||!s.graph.some(k=>k.f===s.interval![1]))return <div className="ins-content ease-panel">
    <div className="ins-title text">{s.title}</div>
    <p className="empty">{s.curveBlock??t('キーが2つ以上ある項目を選んでください。ボーン、カメラ、アクセサリの移動や回転などを調整できます。','Select a channel with at least two keys, such as the position or rotation of a bone, camera or accessory.')}</p>
  </div>
  const [start,end]=s.interval
  const from=s.graph.find(k=>k.f===end)!.curves!
  const curve=from[lane(s.axis)]
  const all=s.rows.filter(r=>r.selected.length&&JSON.stringify(r.target)!==JSON.stringify(s.target))
  const mixed=new Map<string,number[]>()
  for(const k of s.graph.slice(1)){
    if(!k.curves||!(s.selection.length>1?s.selection.includes(k.f):k.f===end))continue
    for(const n of channels){
      const a=k.curves[n]
      if(a&&a.some((v,i)=>curve[i]!==v))mixed.set(a.join(),a)
    }
  }
  const other=[...mixed.values()]
  const labels=['X','Y','Z',t('回転','Rotation'),t('距離','Distance'),t('画角','FOV')]
  const standard=[...shapes,[0,53,127,74],[42,0,85,127],[80,0,47,127]]
  const titles=[...shapeNames(),t('逆S字','Inverted S'),t('イーズ','Ease'),t('強い緩急','Strong ease')]
  const named=s.prefs.curves
  const target=Array.from(s.title.replace(/\s+/g,' ').trim()).slice(0,18).join('')
  const automatic=Array.from(target+' '+labels[lane(s.axis)]+' '+start+'–'+end+' F').slice(0,40).join('')
  const occupied=new Set([...titles,...Object.keys(named)].map(v=>v.toLowerCase()))
  let suggestion=automatic
  for(let i=2;occupied.has(suggestion.toLowerCase());i++)suggestion=automatic+' ('+i+')'
  const next=name.trim()||suggestion
  const duplicate=occupied.has(next.toLowerCase())
  const save=(key:string,curve?:number[])=>send('saveCurve',{name:key,curve,expected:Object.prototype.hasOwnProperty.call(named,key)?named[key]:undefined})
  async function register(){
    if(duplicate||saving)return
    setSaving(true)
    try{if(await save(next,curve))change('')}finally{setSaving(false)}
  }
  return <div className="ins-content ease-panel">
    <div className="ease-heading"><strong className="text" title={s.title}>{s.title}</strong><span className="spring"/>{start} – {end} F</div>
    <div className="ease-lanes">
      {from.map((_,n)=><Btn key={n} tip={(n===3?labels[n]:s.labels[axis(n)])+t('　Ctrl＋クリックで複数選択',' · Ctrl+click to select multiple')} active={channels.includes(n)}
        onClick={e=>{
          if(!(commandKey(e)||e.shiftKey))choose([n],n)
          else if(!channels.includes(n))choose([...channels,n],n)
          else if(channels.length>1){
            const rest=channels.filter(i=>i!==n)
            choose(rest,lane(s.axis)===n?rest[0]:lane(s.axis))
          }
        }}>{labels[n]}</Btn>)}
    </div>
    <div className="ease-lanes">
      <Btn tip={t('移動の3軸をまとめて編集','Edit position axes together')} active={xyz} onClick={toggle}>XYZ</Btn>
      <Btn tip={t('すべての軸をまとめて編集','Edit all channels together')} active={channels.length===from.length} onClick={()=>choose(channels.length===from.length?[lane(s.axis)]:from.map((_,n)=>n),lane(s.axis))}>{t('全軸','All')}</Btn>
      <span className="spring"/>
      <Btn icon="copy" tip={t('選択した軸の補間をコピー','Copy selected curves')} onClick={()=>copied.set({source:Array.from({length:6},(_,n)=>channels.includes(n)?from[n]:null),fallback:curve,origin:s.title+' · '+channels.map(c=>labels[c]).join(', ')+' · '+start+'–'+end+' F'})}/>
      <Btn icon="paste" tip={t('軸ごとに補間を貼り付け','Paste curves by channel')+(transfer?'　'+transfer.origin:'')} disabled={!transfer} onClick={()=>send('ease',{axes,change:{kind:'paste',source:transfer!.source,fallback:transfer!.fallback}})}/>
      <Btn tip={t('始点と終点を入れ替えて加速と減速を反転','Reverse easing on each curve')} onClick={()=>send('ease',{axes,change:{kind:'reverse'}})}>{t('反転','Reverse')}</Btn>
    </div>
    {(mixed.size>0||all.length>0)&&<p className="faint">{all.length>0?t('複数トラックを選択中','Multiple tracks selected'):t('異なる補間を同時に編集中','Editing mixed curves')}</p>}
    <Bezier key={s.tab+'-'+start+'-'+s.axis} s={s} shape={curve} different={other.slice(0,5)}/>
    <div className="control-points">{curve.map((v,i)=>{
      const different=other.some(c=>c[i]!==v),label=['X1','Y1','X2','Y2'][i]
      return <label key={i}>{label}<NumberBox className={different?'mix':''} label={label+(different?t('　異なる値を含む',' (mixed)'):'')} v={v} min={0} max={127} onSet={next=>adjust(curve.map((p,j)=>i===j?next:p),[i])}/></label>
    })}</div>
    <div className="ease-list">{standard.map((a,i)=><button key={i} title={titles[i]+'　'+a.join(' / ')} aria-current={a.every((n,j)=>n===curve[j])} onClick={()=>set(a)}><Shape c={a}/><span className="text">{titles[i]}</span></button>)}</div>
    <div className="ease-heading"><Icon name="graph"/>{t('補間プリセット','Curve presets')}</div>
    <div className="ease-lanes">
      <input type="text" aria-label={t('プリセット名','Preset name')} title={t('省略すると「','Leave blank to use “')+suggestion+t('」で保存','”')} placeholder={suggestion} value={name} maxLength={48}
        onChange={e=>change(e.target.value)} onKeyDown={e=>{
          if(e.key==='Enter'&&!composing(e)){e.preventDefault();void register()}
        }}/>
      <Btn icon="plus" tip={t('表示中の曲線を登録','Save active curve')+'　'+next} disabled={saving||duplicate} onClick={register}>{t('登録','Save')}</Btn>
    </div>
    <p className="ease-validation" role="alert">{duplicate&&t('同名のプリセットがあります。','Preset name already in use.')}</p>
    {Object.entries(named).map(([key,a])=><div className="ease-saved" key={key}>
      {key===remove?<><span className="text">{key}</span><span className="spring"/><button onClick={()=>confirm(null)}>{t('戻る','Cancel')}</button>
        <button className="danger" onClick={async()=>{if(await save(key))confirm(null)}}>{t('削除','Delete')}</button></>:
        <><button title={key+'　'+a.join(' / ')} onClick={()=>set(a)}><Shape c={a}/><span className="text">{key}</span></button>
        <Btn tip={t('プリセットを削除','Remove curve')} icon="delete" onClick={()=>confirm(key)}/></>}
    </div>)}
  </div>
}
