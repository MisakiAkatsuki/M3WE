import {commandKey} from './platform'
import {composing} from './typing'
import {useEffect,useRef,useState} from 'react'
import type {PointerEvent as PEvent} from 'react'
import {createPortal} from 'react-dom'
import {Panel} from './Panel'
import {clock,send,t,scratch,equal,overlay,navigate,selectedMode} from './store'
import type {Workspace,Target,Args} from './store'
import {Btn,CommandStrip,Menu,divider} from './widgets'
import './handles.css'
import {PathDrawing} from './Paths'

type XY=[number,number]
type Joint=[XY,string,string,number,boolean]
export type GuideData={path:import('./Paths').PathData,tab:string,target:Target,actor:number,stamp:number,frame:number,size:XY,
  axes:[number,XY[]][],bodies:string[],lines:[XY,XY,number][],joints:Joint[],position:XY|null,ready:boolean,movement:[number,number]|null}
export type Tools={path:import('./Paths').PathOptions,translate:boolean,bones:boolean,global:boolean,sets:[number,string,number,boolean][],
  paste:boolean,picked:string[],drafts:number}

export function pose(cmd:string,args:Args={},tab?:string){return send('handles',{command:{cmd,...args}},tab)}

const xy=(e:PEvent<SVGSVGElement>,size:XY):XY=>{
  const r=e.currentTarget.getBoundingClientRect()
  return [(e.clientX-r.left)*size[0]/r.width,(e.clientY-r.top)*size[1]/r.height]
}
const squared=([x,y]:XY,b:XY)=>(x-b[0])**2+(y-b[1])**2
const color=['#f77170','#51d491','#60aaff']
type Drag={ptr:number,key:number,start:XY,axis:number,tab:string,active:boolean,pending?:Args,editor:GuideData}
let gesture=0
// Keep the latest absolute pointer position even if the GPU is still finishing the previous draw.
async function drain(g:Drag,first=false){
  g.active=true
  if(first&&!await pose('grab',{axis:g.axis,key:g.key,x:g.start[0],y:g.start[1],stamp:g.editor.stamp},g.tab)){
    g.pending=undefined
    return
  }
  while(g.pending){
    const update=g.pending
    g.pending=undefined
    if(!await pose(update.cancel?'abort':'slide',update,g.tab)){
      await pose('abort',{key:g.key},g.tab)
      break
    }
  }
  g.active=false
}
const move=(g:Drag,[x,y]:XY,end:boolean,slow:boolean,cancel=false)=>{
  g.pending={x,y,key:g.key,end,slow,cancel}
  if(!g.active)void drain(g)
}
const rect=([a,b]:XY,[u,v]:XY)=>({x:Math.min(a,u),y:Math.min(b,v),width:Math.abs(u-a),height:Math.abs(v-b)})
function nearest(points:Joint[],at:XY){
  let best=100,index=-1
  for(let i=0;i<points.length;i++){
    const gap=squared(at,points[i][0])
    if(gap<best){index=i;best=gap}
  }
  return index<0?null:points[index]
}

export function Handles({s,interactive}:{s:Workspace,interactive:boolean}){
  const data=overlay.use(),tick=clock.use()
  const current=useRef<Drag|null>(null)
  const [area,setArea]=useState<ReturnType<typeof rect>|null>(null)
  const [hint,setHint]=useState<Joint|null>(null)
  const [active,highlight]=useState(-1)
  const [choose,pick]=useState<Joint[]>([])
  function abort(){
    const g=current.current
    current.current=null
    if(g&&g.axis>=0)move(g,g.start,true,false,true)
    setArea(null);highlight(-1);pick([]);setHint(null)
  }
  useEffect(()=>{
    const key=(e:KeyboardEvent)=>{
      if(!composing(e)&&e.key==='Escape'&&(current.current||choose.length)){e.preventDefault();e.stopImmediatePropagation();abort()}
    }
    window.addEventListener('keydown',key,true)
    window.addEventListener('blur',abort)
    return ()=>{window.removeEventListener('keydown',key,true);window.removeEventListener('blur',abort)}
  },[choose.length])
  useEffect(()=>()=>{const g=current.current;if(g&&g.axis>=0)move(g,g.start,true,false,true);current.current=null},[s.tab])
  if(!data||data.tab!==s.tab||tick.playing||s.camera||data.actor!==s.actor||!equal(s.target,data.target))return null
  const {size,joints,axes,position,movement}=data
  const select=(names:string[],e:{shiftKey:boolean,ctrlKey:boolean,metaKey?:boolean})=>{
    if(names.length)void pose('pick',{actor:s.actor,names,extend:e.shiftKey,toggle:commandKey(e)},s.tab)
  }
  function begin(e:PEvent<SVGSVGElement>){
    if(!data||!interactive||current.current||e.button!==0)return
    const axis=Number((e.target as Element).closest('[data-axis]')?.getAttribute('data-axis')??-1)
    if(axis<0&&!s.handles.bones)return
    e.preventDefault()
    e.stopPropagation()
    setHint(null);pick([])
    const g:Drag={tab:s.tab,axis,ptr:e.pointerId,key:++gesture,start:xy(e,size),active:false,editor:data}
    current.current=g
    e.currentTarget.setPointerCapture(g.ptr)
    if(g.axis>=0){highlight(g.axis);void drain(g,true)}
  }
  function onMove(e:PEvent<SVGSVGElement>){
    if(!interactive)return
    const g=current.current,p=xy(e,size)
    if(!g){
      setHint(e.buttons===0?nearest(joints,p):null)
      return
    }
    if(e.pointerId!==g.ptr)return
    if(g.axis>=0)move(g,p,false,e.shiftKey)
    else if(squared(p,g.start)>9)setArea(rect(g.start,p))
  }
  function finish(e:PEvent<SVGSVGElement>){
    const g=current.current
    if(!g||e.pointerId!==g.ptr)return
    current.current=null
    setArea(null);highlight(-1)
    const p=xy(e,size)
    if(g.axis>=0){move(g,p,true,e.shiftKey);return}
    if(squared(g.start,p)>9){
      const b=rect(g.start,p)
      select(joints.filter(([[x,y]])=>x>=b.x&&y>=b.y&&x<=b.x+b.width&&y<=b.y+b.height).map(j=>j[1]),e)
    }else{
      const hit=nearest(joints,p)
      if(!hit){if(!commandKey(e)&&!e.shiftKey)void pose('select',{mode:'clear'});return}
      const list=joints.filter(j=>squared(hit[0],j[0])<=9)
      if(e.altKey&&list.length>1)pick(list)
      else{
        const i=list.findIndex(j=>j[4])
        const joint=i>=0&&!commandKey(e)&&!e.shiftKey?list[(i+1)%list.length]:hit
        select([joint[1]],e)
      }
    }
  }
  return <>
    <svg className="object-handles" viewBox={'0 0 '+size.join(' ')} preserveAspectRatio="none"
      onPointerDown={begin} onPointerMove={onMove} onPointerUp={finish} onPointerCancel={abort}
      onLostPointerCapture={e=>{if(current.current){abort();e.stopPropagation()}}}
      onPointerLeave={()=>setHint(null)}
      onDoubleClick={e=>{if(s.handles.bones||(e.target as Element).closest('[data-axis]'))e.stopPropagation()}}>
      <g pointerEvents="none">
        {[0,2,1].map(role=><path key={role} className={'rig-line rig-'+role}
          d={linesOf(data.lines,role)}/>)}
        {data.bodies.map((d,i)=>d?<path key={'body'+i} d={d} stroke={['#9aeaff','#ffbd67','#ff7e96','#e899fe'][i]} strokeWidth={1.2} fill="none"/>:null)}
        {joints.map(([[x,y],,label,type,picked],i)=>{
          const r=hint===joints[i]?5:picked?4:3
          return <g key={i} stroke="#1e283c" strokeWidth="1" fill={picked?'#ffb458':hint===joints[i]?'white':type===2?'#85ffa5':'#87c5ff'}>
            <title>{label}</title>
            {type?<rect x={x-r} y={y-r} width={r*2} height={r*2} rx="1"/>:<circle cx={x} cy={y} r={r}/>}
          </g>
        })}
        {position&&<circle cx={position[0]} cy={position[1]} r="3.25" fill="#ffbd64" stroke="#31281a"/>}
      </g>
      {axes.map(([n,points])=>{
        const path='M'+points.map(p=>p.join(',')).join('L')
        const [x,y]=points.at(-1)!
        return <g key={n} data-axis={n} className={active===n?'dragging':''} pointerEvents={interactive?'visiblePainted':'none'}
          fill="none" style={{color:color[n%3]}}>
          <title>{'XYZ'[n%3]+' '+(n<3?t('移動','Move'):t('回転','Rotate'))+t('　Shiftで微調整','  Hold Shift for precision')}</title>
          <path d={path} stroke="#182032" opacity=".65" strokeWidth="3.5"/>
          <path d={path} stroke="currentColor" strokeWidth="2"/>
          <path d={path} stroke="transparent" strokeWidth="10"/>
          {n<3&&<><circle cx={x} cy={y} r="8" fill="currentColor" stroke="#192330"/>
            <text x={x} y={y+3.5} fill="#101820" fontSize={10} textAnchor="middle" fontWeight={700}>{'XYZ'[n]}</text></>}
        </g>
      })}
      {data.path&&<PathDrawing data={data} interactive={interactive}/>}
      {area&&<rect {...area} stroke="#a1ceff" fill="#80b6ff33" pointerEvents="none"/>}
    </svg>
    {!!hint&&active<0&&!area&&<div className="floating point-hint" style={offset(hint[0],size)}>{hint[2]}</div>}
    {movement&&position&&<div className="floating point-hint" style={offset([position[0]+39,position[1]+43],size)}>
      {'XYZ'[movement[0]%3]}　{movement[1].toFixed(2)}{movement[0]>=3?'°':''}</div>}
    {!!choose.length&&<div className="floating joint-choice" style={offset(choose[0][0],size)}>
      {choose.map(j=><button key={j[1]} title={j[2]} aria-pressed={j[4]} onClick={e=>{select([j[1]],e);pick([])}}><span className="text">{j[2]}</span></button>)}
    </div>}
  </>
}
const linesOf=(lines:GuideData['lines'],type:number)=>lines.filter(l=>l[2]===type).map(([a,b])=>'M'+a.join(',')+'L'+b.join(',')).join('')
const offset=(p:XY,size:XY)=>({left:Math.max(0,Math.min(p[0]+12,size[0]-155)),top:Math.max(0,Math.min(p[1]-26,size[1]-120))})

export function ToolsBar({s,pointer}:{s:Workspace,pointer:()=>void}){
  const h=s.handles
  const view=overlay.use()
  const tick=clock.use()
  if(s.startScreen||s.camera||tick.playing||s.library?.preview!=null||s.dialogue)return null
  const edit=(args:Args)=>{pointer();void pose('tool',args)}
  const movable=view?.ready&&view.tab===s.tab&&equal(view.target,s.target)
  const lamp=s.target==='Light'
  const focus=(light:boolean)=>{pointer();void pose('focus',{light})}
  return <div className="floating edit-bar"><CommandStrip className="edit-commands">
    {s.actors[s.actor]&&!s.actors[s.actor].accessory&&
      <Btn icon="bone" tip={t('ボーンの選択　ドラッグで範囲選択、Alt＋クリックで重なりを選択','Bones · Drag a box or Alt+click an overlap')} active={h.bones} onClick={()=>edit({bones:!h.bones})}>{t('ボーン','Bones')}</Btn>}
    {movable&&<>
      {divider}
      {lamp?<span>{s.rig.lights[s.rig.light].kind==='Point'?t('位置','Position'):t('方向','Direction')}</span>:<>
        <Btn active={h.translate} tip={t('XYZ軸で移動','Move along axes')} onClick={()=>edit({translate:true})}>{t('移動','Move')}</Btn>
        <Btn active={!h.translate} tip={t('XYZ軸で回転','Rotate on axes')} onClick={()=>edit({translate:false})}>{t('回転','Rotate')}</Btn>
        <Btn icon="grid" active={h.global} tip={t('座標系を切り替え','Switch coordinate space')} onClick={()=>edit({global:!h.global})}>{h.global?t('ワールド','World'):t('ローカル','Local')}</Btn>
      </>}
      <Btn icon="focus" className={view?.position?'':'bring-in'} tip={t('選択対象を画面中央に表示','Frame selection')} onClick={()=>pose('frame')}>{!view?.position?t('選択に寄る','Frame selection'):null}</Btn>
    </>}
    {divider}
    <Btn icon="camera" active={s.target==='Camera'} tip={t('操作ビューでカメラの位置と構図を調整','Edit camera in work view')} onClick={()=>focus(false)}/>
    <Btn icon="light" active={lamp} disabled={s.rig.lights[s.rig.light]?.kind==='Ambient'} tip={t('操作ビューでライトを調整','Edit light in work view')} onClick={()=>focus(true)}/>
    {movable&&h.translate&&!view?.axes.length&&view?.position&&<span>{t('移動不可','Fixed position')}</span>}
  </CommandStrip></div>
}

function BoneFields({s,close}:{s:Workspace,close:()=>void}){
  const [initial]=useState(()=>({version:s.version,actor:s.actor,names:s.handles.picked,
    frame:Math.floor(clock.get().at),manual:s.flags.manual,tab:s.tab}))
  const [row,write]=useState(()=>Array<string>(6).fill(''))
  const now=clock.use()
  const changed=initial.tab!==s.tab||initial.actor!==s.actor||initial.version!==s.version||initial.frame!==Math.floor(now.at)
    ||initial.manual!==s.flags.manual||initial.names.length!==s.handles.picked.length||initial.names.some((v,i)=>v!==s.handles.picked[i])||now.playing
  const values=row.map(v=>v.trim()?Number(v.normalize('NFKC').replace('−','-')):null)
  const valid=(v:number|null)=>v==null||Number.isFinite(v)&&Math.abs(v)<=1e6
  const invalid=!values.every(valid)
  function set(i:number,value:string){write(a=>a.map((v,k)=>k===i?value:v))}
  const apply=async()=>{
    if(changed||invalid||!values.some(n=>n!=null))return
    if(await pose('values',{values,guard:initial},initial.tab))close()
  }
  return createPortal(<Panel width={330} title={t('ボーンの数値入力','Bone values')+'  ·  '+initial.frame+' F'} close={close}>
    <div className="strip">
      <strong className="text">{s.actors[s.actor]?.name}</strong><span className="spring"/>
      <span>{t('選択 ','Selected ')}{initial.names.length}{t('本','')}</span>
    </div>
    <p>{t('入力した軸だけ、選択中のボーンに同じ値を設定します。','Only filled axes are set on all selected bones.')}</p>
    {[0,3].map(base=><section key={base}>
      <div className="strip"><strong>{base?t('回転  °','Rotation  °'):t('移動','Position')}</strong><span className="spring"/>
        <Btn tip={base?t('回転の3軸を0°に','Reset all rotation axes'):t('移動の3軸を0に','Reset all position axes')}
          onClick={()=>write(a=>a.map((v,i)=>i>=base&&i<base+3?'0':v))}>{t('ゼロ','Zero')}</Btn>
        <Btn tip={t('この3軸の入力を消す','Clear these fields')} onClick={()=>write(a=>a.map((v,i)=>i>=base&&i<base+3?'':v))}>{t('クリア','Clear')}</Btn>
      </div>
      <div className="axis-values">{[0,1,2].map(i=>{
        const k=base+i
        return <label className={'ch'+i} key={i}>{'XYZ'[i]}
          <input type="text" className="number" inputMode="decimal" maxLength={20} placeholder="—"
            aria-label={s.labels[k]} aria-invalid={!valid(values[k])} title={s.labels[k]} value={row[k]}
            onKeyDown={e=>{if(composing(e))return
              if(e.key==='Escape'){e.preventDefault();close()}
              if(e.key==='Enter'){e.preventDefault();void apply()}
            }} onChange={e=>set(k,e.target.value)}/>
        </label>
      })}</div>
    </section>)}
    {changed?<p className="danger">{t('選択や時刻が変わりました。数値入力を開き直してください。','Selection or time changed. Reopen the editor.')}</p>:
      invalid?<p className="danger">{t('±1,000,000以内の数値で入力してください。','Enter values between −1,000,000 and 1,000,000.')}</p>:null}
    <div className="strip"><span className="spring"/>
      <button onClick={close}>{t('キャンセル','Cancel')}</button>
      <button className="prominent" disabled={changed||invalid||!values.some(n=>n!=null)} onClick={apply}>
        {initial.manual?t('ポーズに反映','Apply to pose'):t('キー登録','Set keys')}
      </button>
    </div>
  </Panel>,document.body)
}

export function BoneControls({s}:{s:Workspace}){
  const [numeric,toggle]=useState(false)
  const h=s.handles
  const [name,rename]=useState<string|null>(null)
  const [set,setIndex]=useState<number|null>(null)
  const selected=h.sets.find(v=>v[3])
  const disabled=!h.picked.length
  const one=(label:string,mode:string)=>({label,run:()=>pose('select',{mode})})
  const verb=(method:string,index=selected?.[0],mode=0,value?:string)=>pose('set',{method,index,mode,name:value})
  const save=async()=>{
    if(name?.trim()&&await verb(set==null?'create':'rename',set??undefined,0,name.trim()))rename(null)
  }
  const selectName=(v:string,index:number|null)=>{rename(v);setIndex(index)}
  return <div className="pose-tools">
    <div className="strip">
      <Menu tip={t('選択範囲を変更','Change selection')} items={[
        one(t('親ボーン','Parent'),'parent'),one(t('子ボーン','Children'),'children'),one(t('子孫を含める','With descendants'),'branch'),'',
        one(t('反対側に切り替え','Opposite side'),'opposite'),one(t('左右を選択','Both sides'),'both'),'',
        one(t('すべてのボーン','All bones'),'all'),one(t('未登録のボーン','Pending bones'),'draft'),one(t('選択を1本に戻す','Keep active bone'),'clear')
      ]}>{t('選択 ','Selected ')}{h.picked.length}{t('本','')}</Menu>
      <Btn icon="list" tip={t('選択ボーンのキーを一覧で選択','Select keys of picked bones')} onClick={async()=>{
        if(await pose('reveal')){selectedMode.set('list');navigate('boneKeys')}
      }}/>
      <span className="spring"/>
      <Btn icon="copy" tip={t('選択ボーンのポーズをコピー','Copy selected pose')} disabled={disabled} onClick={()=>pose('copy')}/>
      <Btn icon="paste" tip={t('ポーズを貼り付け','Paste pose')} disabled={!h.paste} onClick={()=>pose('paste',{mirror:false})}/>
      <Menu icon="more" arrow={false} tip={t('ポーズの操作','Pose actions')} items={[
        {label:t('数値入力…','Enter values…'),disabled,run:()=>toggle(true)},
        ...(!s.shelf?[{label:t('一時ポーズ…','Pose shelf…'),run:()=>scratch(s,'open')}]:[]),'',
        {label:t('左右反転して貼り付け','Mirror and paste'),disabled:!h.paste,run:()=>pose('paste',{mirror:true})},'',
        {label:t('移動を初期化','Reset position'),run:()=>pose('reset',{mask:7})},
        {label:t('回転を初期化','Reset rotation'),run:()=>pose('reset',{mask:56})},
        {label:t('移動と回転を初期化','Reset transform'),run:()=>pose('reset',{mask:63})}
      ]}/>
    </div>
    <div className="strip">
      {name!=null?<><input autoFocus value={name} maxLength={120} aria-label={t('選択セット名','Selection set name')} onChange={e=>rename(e.target.value)}
        onFocus={e=>e.target.select()} onKeyDown={e=>{if(composing(e))return;if(e.key==='Enter')void save();if(e.key==='Escape')rename(null)}}/>
        <Btn icon="check" tip={t('決定','Apply')} disabled={!name.trim()} onClick={save}/>
        <Btn icon="close" tip={t('キャンセル','Cancel')} onClick={()=>rename(null)}/></>:<>
        <Menu className="set-list" tip={t('ボーンの選択セット','Bone selections')} items={[
          ...h.sets.map(([i,n,len])=>({label:n+' · '+len,checked:i===selected?.[0],run:()=>verb('use',i)})),'',
          {label:t('選択セットを作成…','Create set…'),run:()=>selectName(s.title,null)},
          ...(selected?[
            {label:t('セットを追加選択','Extend from set'),run:()=>verb('use',selected[0],1)},
            {label:t('セットを選択から除外','Subtract set'),run:()=>verb('use',selected[0],-1)},'',
            {label:t('選択ボーンをセットに追加','Add bones to set'),run:()=>verb('add')},
            {label:t('選択ボーンをセットから除外','Remove bones from set'),run:()=>verb('subtract')},
            {label:t('セット名を変更…','Rename set…'),run:()=>selectName(selected[1],selected[0])},
            {label:t('セットを削除','Delete set'),run:()=>verb('remove'),danger:true}
          ]:[]),{label:t('セットの編集を元に戻す','Undo set edit'),run:()=>verb('undo')}
        ]}><span className="text">{selected?.[1]??t('ボーン選択セット','Bone selections')}</span></Menu>
        <Btn icon="plus" tip={t('選択セットを作成','Create selection set')} disabled={disabled} onClick={()=>selectName(s.title,null)}/>
      </>}
    </div>
    {numeric&&<BoneFields s={s} close={()=>toggle(false)}/>}
    {h.drafts>0&&<div className="strip">
      <span>{t('未登録 ','Pending ')}{h.drafts}{t('本','')}</span><span className="spring"/>
      <Btn tip={t('このモデルのボーンだけ登録','Record pending bones on this model')} onClick={()=>pose('finish',{record:true})}>{t('登録','Key')}</Btn>
      <Btn tip={t('このモデルの未登録のボーンを戻す','Revert unkeyed bones on this model')} onClick={()=>pose('finish',{record:false})}>{t('戻す','Revert')}</Btn>
    </div>}
  </div>
}

export function editValue(s:Workspace,axis:number,value:number){
  if(s.handles.picked.length>1&&typeof s.target==='object'&&'Bone' in s.target&&!s.dialogue){
    return pose('values',{values:Array.from({length:6},(_,n)=>n===axis?value:null)})
  }
  return send('property',{target:s.target,axis,value})
}
