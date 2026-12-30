import {useEffect,useLayoutEffect,useRef,useState} from 'react'
import type {PointerEvent as PE} from 'react'
import {createPortal} from 'react-dom'
import {Grip} from './Dock'
import {useMedia} from './Media'
import {Btn,Icon,Menu,NumberBox,Switch,divider} from './widgets'
import type {MenuItem} from './widgets'
import {clamp,playhead,send,shared,t,timecode} from './store'
import type {Workspace} from './store'
import {drag} from './compositeEditor'
import {names,preset,presetKeys,makeEffect,addLayer,tools,ids,effectParams,luts} from './compositeModel'
import type {Stack,Preset,Kind} from './compositeModel'
import {composing} from './typing'
import {commandKey} from './platform'
import './sequence.css'

type SceneItem={id:number,name:string,end:number,models:number,cameras:number,effects:number,audio:boolean}
export type Piece={id:number,scene:number,offset:number,length:number,sourceLength:number,start:number,blend:number,follow:boolean,effects:Stack,thumbnail:number,customThumbnail:boolean}
export type Project={active:number,cover:{scene:number,frame:number}|null,lastScene:number,name:string,scenes:SceneItem[],selected:number|null,cuts:Piece[],end:number}
export const editProject=(s:Workspace,kind:string,args:Record<string,unknown>={})=>send('sequence',{command:{kind,...args}},s.tab)
const byId=(s:Workspace,id:number)=>s.project.scenes.find(a=>a.id===id)!
const activeCut=(s:Workspace)=>s.project.cuts.find(c=>c.id===s.project.selected)
const at=(s:Workspace,frame:number)=>s.project.cuts.filter(c=>c.start<=frame&&frame<c.start+c.length).at(-1)
const openSource=(s:Workspace,c:Piece)=>editProject(s,'open',{id:c.scene,cut:c.id})
// A project row can point to an unused scene. Browsing it must not select or
// modify a timeline cut. Share only the choice with a detached Project panel.
const rowChoice=shared<{tab:string,cut:number|null,id:number}|null>('project-row',null)
function sceneForEdit(s:Workspace,row=rowChoice.get()){
  if(s.project.active)return s.project.active
  if(row?.tab===s.tab&&row.cut===s.project.selected&&byId(s,row.id))return row.id
  return activeCut(s)?.scene??s.project.lastScene
}
export function selectCut(s:Workspace,c:Piece,jump=false){
  rowChoice.set(null)
  if(c.id!==s.project.selected||jump)return editProject(s,'select',{id:c.id,jump})
}
// With one untrimmed scene there is no separate cut context or source clock.
function fullSceneCut(p:Project){
  const only=p.cuts[0]
  return p.scenes.length===1&&p.cuts.length===1&&only.follow&&!only.offset?only:undefined
}
function openScope(s:Workspace,id:number){
  if(s.project.active===id)return
  const only=fullSceneCut(s.project)
  if(only&&(id===0||id===only.scene))return editProject(s,'open',{id,cut:only.id})
  const cut=!s.project.active&&activeCut(s)
  if(cut&&cut.scene===id)return openSource(s,cut)
  return editProject(s,'open',{id})
}
const timeSpan=(p:Piece)=>p.start+' – '+(p.start+p.length-1)+' F'
const renameLabel=()=>t('名前を変更…','Rename…')
const importLabel=()=>t('ファイルからシーンを取り込む…','Import scene from file…')
export function sceneActions(s:Workspace):MenuItem[]{
  const p=s.project
  const items:MenuItem[]=[
    {label:t('シーンを追加','New scene'),icon:'plus',run:()=>editProject(s,'add')},
    {label:importLabel(),icon:'open',run:()=>editProject(s,'import')},
    {label:p.active?t('シーケンスを開く','Open sequence'):t('シーンを開く','Open scene'),icon:p.active?'sequence':'scene',
      run:()=>openScope(s,p.active?0:sceneForEdit(s))},
  ]
  if(!p.active)items.push({label:t('選択したシーンを末尾に追加','Append selected scene'),icon:'plus',
    disabled:s.compositeOpen,run:()=>editProject(s,'insert',{scene:sceneForEdit(s)})})
  return items
}
function Rename({s,id,close}:{s:Workspace,id:number,close:()=>void}){
  const el=useRef<HTMLDialogElement>(null)
  const input=useRef<HTMLInputElement>(null)
  const current=id?byId(s,id).name:s.project.name
  const [name,set]=useState(current)
  const duplicate=!!id&&s.project.scenes.some(a=>a.id!==id&&a.name===name.trim())
  const label=id?t('シーン名','Scene name'):t('シーケンス名','Sequence name')
  const confirm=async()=>{
    if(!duplicate&&name.trim()&&await editProject(s,'rename',{id,name:name.trim()}))close()
  }
  useLayoutEffect(()=>{
    const view=el.current!
    view.showModal()
    input.current?.select()
    return ()=>view.close()
  },[])
  return createPortal(<dialog ref={el} className="project-rename" aria-label={label} onCancel={e=>{e.preventDefault();close()}}>
    <label>{label}<input spellCheck={false} ref={input} value={name} maxLength={80} onChange={e=>set(e.target.value)}
      onKeyDown={e=>{if(e.key==='Enter'&&!composing(e)){e.preventDefault();void confirm()}}}/></label>
    {duplicate&&<p role="alert">{t('同じ名前のシーンがあります。別の名前を入力してください。','A scene with this name already exists. Enter another name.')}</p>}
    <div><button onClick={close}>{t('キャンセル','Cancel')}</button>
      <button className="prominent" onClick={confirm} disabled={duplicate||!name.trim()}>{t('変更','Rename')}</button></div>
  </dialog>,document.body)
}
export function ProjectNav({s}:{s:Workspace}){
  const p=s.project,scene=p.active!==0
  const source=byId(s,sceneForEdit(s,rowChoice.use()))
  useLayoutEffect(()=>{
    const pick=rowChoice.get()
    if(pick&&(pick.tab!==s.tab||pick.cut!==p.selected))rowChoice.set(null)
  },[s.tab,p.selected])
  const [rename,setRename]=useState<{tab:string,id:number}|null>(null)
  const open=(id:number)=>openScope(s,id)
  const uses=scene?p.cuts.filter(c=>c.scene===source.id):[]
  const scenes:MenuItem[]=[
    t('シーン一覧','Scenes'),...p.scenes.map(a=>({label:a.name,checked:a.id===source.id,icon:'scene' as const,run:()=>open(a.id)})),
    '',...sceneActions(s).slice(0,2),
    {label:t('シーンを複製','Duplicate scene'),icon:'copy',run:()=>editProject(s,'add',{copy:source.id})},
    {label:t('シーン名を変更…','Rename scene…'),icon:'rename',run:()=>setRename({tab:s.tab,id:source.id})},
  ]
  const positions:MenuItem[]=[
    t('シーケンスでの使用箇所','Uses in sequence'),
    ...uses.map(c=>({label:timeSpan(c),icon:'sequence' as const,
      hint:p.name+'　'+timeSpan(c),run:()=>editProject(s,'open',{id:0,cut:c.id})})),
  ]
  const sequence:MenuItem[]=[
    {label:t('シーケンス名を変更…','Rename sequence…'),icon:'rename',run:()=>setRename({tab:s.tab,id:0})},
    ...(!scene&&p.cuts.length?['',t('カットへ移動','Go to cut'),...p.cuts.map(c=>({
      label:timeSpan(c)+'　'+byId(s,c.scene).name,checked:c.id===p.selected,icon:'sequence' as const,
      run:()=>selectCut(s,c,true),
    }))]:[]),
  ]
  const name=scene?source.name:p.name
  const sceneLabel=t('シーン','Scene'),sequenceLabel=t('シーケンス','Sequence')
  const tip=scene?t('シーン一覧・使用箇所・名前の変更','Scenes, uses and rename'):
    t('シーケンス名の変更・カットやシーンへ移動','Rename sequence or go to a cut or scene')
  const items=scene?(uses.length?[...scenes,'',...positions]:scenes):[...sequence,'',...scenes]
  return <nav className="project-nav" aria-label={t('編集対象の切り替え','Editing scope')}>
    <Switch className="scope-switch" label={t('編集対象','Edit')} value={scene?'scene':'sequence'}
      change={value=>open(value==='scene'?source.id:0)} options={[
        ['scene',sceneLabel,{icon:'scene',className:scene?'scope-current':'scope-go',tip:sceneLabel+'　'+source.name,content:<span>{sceneLabel}</span>}],
        ['sequence',sequenceLabel,{icon:'sequence',className:scene?'scope-go':'scope-current',tip:sequenceLabel+'　'+p.name,content:<span>{sequenceLabel}</span>}],
      ]}/>
    <Menu key={s.tab+':'+p.active} className="scope-name" tip={name+'　'+tip} items={items}>
      <span className="text">{name}</span>
    </Menu>
    <span className="sr-label" role="status" aria-atomic="true">{(scene?sceneLabel:sequenceLabel)+'　'+name}</span>
    {divider}
    {rename?.tab===s.tab&&<Rename s={s} id={rename.id} close={()=>setRename(null)}/>}
  </nav>
}
function startSceneDrag(e:PE,s:Workspace,item:SceneItem){
  const track=document.querySelector<HTMLElement>('.assembly-row')
  if(!track||e.button!==0)return
  const first=e.clientX
  const last=e.clientY
  let marker:HTMLDivElement|undefined
  const clear=()=>{marker?.remove();track.removeAttribute('data-drop')}
  drag(e,(ev,final)=>{
    const r=track.getBoundingClientRect()
    if(!marker&&Math.hypot(ev.clientX-first,ev.clientY-last)<5)return
    const over=ev.clientX>=r.left&&ev.clientX<=r.right&&ev.clientY>=r.top-6&&ev.clientY<=r.bottom+6
    const target=[...track.querySelectorAll<HTMLElement>('[data-cut]')].find(el=>{
      const box=el.getBoundingClientRect()
      return ev.clientX<box.left+box.width/2
    })
    if(final){
      clear()
      if(over)void editProject(s,'insert',{scene:item.id,before:target?Number(target.dataset.cut):null})
    }else{
      if(!marker){marker=document.createElement('div');marker.className='assembly-ghost';document.body.appendChild(marker)}
      marker.style.left=clamp(ev.clientX+10,0,innerWidth-160)+'px'
      marker.style.top=clamp(ev.clientY+8,0,innerHeight-34)+'px'
      marker.textContent=item.name
      if(over){
        track.dataset.drop='true'
        track.style.setProperty('--insert',clamp((target?.getBoundingClientRect().left??r.right)-r.left,1,r.width-2)+'px')
      }else track.removeAttribute('data-drop')
    }
  },clear)
}
export function ProjectPanel({s}:{s:Workspace}){
  const p=s.project,media=useMedia()
  const id=sceneForEdit(s,rowChoice.use())
  const choose=(n:number)=>{if(id!==n)rowChoice.set({tab:s.tab,cut:p.selected,id:n})}
  const [renaming,rename]=useState<number|null>(null)
  const item=byId(s,id)
  const uses=p.cuts.filter(c=>c.scene===id)
  const prevCount=useRef(p.scenes.length)
  useEffect(()=>{
    if(p.scenes.length>prevCount.current)choose(p.scenes.at(-1)!.id)
    prevCount.current=p.scenes.length
  },[p.scenes.length])
  const append=(scene:number)=>{media.close();void editProject(s,'insert',{scene})}
  const open=(id:number)=>openScope(s,id)
  return <section className="project-panel">
    <header className="heading"><Grip panel="scene"/>{t('プロジェクト','Project')}<span className="spring"/>
      <Btn tip={t('空のシーンを追加','Create an empty scene')} icon="plus" onClick={()=>editProject(s,'add')}/>
      <Btn tip={importLabel()} icon="open" onClick={()=>editProject(s,'import')}/>
    </header>
    <div className="project-list">
      <h3>{t('シーン','Scenes')} <span>({p.scenes.length})</span><span className="spring"/><span className="usage-header">{t('使用回数','Uses')}</span></h3>
      {p.scenes.map(a=><div key={a.id} className="project-row" data-selected={id===a.id}>
        <button aria-current={id===a.id} title={a.name+t('　ダブルクリックするとシーンを編集できます。トラックにドラッグするとシーケンスに追加できます。','Double-click to edit this scene, or drag it to a track to add it to the sequence.')}
          onPointerDown={e=>{if(e.button===0){choose(a.id);startSceneDrag(e,s,a)}}}
          onClick={()=>choose(a.id)} onDoubleClick={()=>open(a.id)}>
          <Icon name="scene" size={15}/><span className="text">{a.name}</span>
          <span className="usage">{p.cuts.filter(c=>c.scene===a.id).length}</span>
        </button>
        <Btn icon="plus" size={14} tip={a.name+t(' を末尾に追加',' · Append to sequence')} onClick={()=>append(a.id)}/>
      </div>)}
      <div className="project-details">
        <div><strong className="text" title={item.name}>{item.name}</strong><span className="spring"/>
          <Menu icon="more" arrow={false} tip={t('シーンの操作','Scene actions')} items={[
            {label:renameLabel(),icon:'rename',run:()=>rename(id)},
            {label:t('シーンを複製','Duplicate scene'),icon:'copy',run:()=>editProject(s,'add',{copy:id})},
            {label:t('シーンを削除','Delete scene'),icon:'delete',disabled:!!uses.length||p.scenes.length<2,
             hint:uses.length?t('このシーンを使っているカットを先に削除してください。','Remove the cuts that use this scene first.'):undefined,
             run:()=>editProject(s,'remove',{id})}
          ]}/>
        </div>
        <span className="scene-summary">
          <span>{t('モデル '+item.models,item.models+(item.models===1?' model':' models'))}</span>
          <span>{t('カメラ '+item.cameras,item.cameras+(item.cameras===1?' camera':' cameras'))}</span>
          <span>{item.audio?t('音声あり','Audio'):t('音声なし','No audio')}</span>
        </span>
        <span>{item.end+1} F　{timecode(item.end+1)}</span>
        <div className="project-pair">
          <Btn icon="scene" tip={t('シーンを開く','Open scene')+'　'+item.name} onClick={()=>open(id)}>{t('開く','Open')}</Btn>
          <Btn icon="plus" tip={t('シーケンスの末尾に追加','Append to sequence')} onClick={()=>append(id)}>{t('末尾に追加','Append')}</Btn>
        </div>
      </div>
      <h3>{t('使用箇所','Used in sequence')}<span>{uses.length}</span></h3>
      {uses.map(c=><button key={c.id} aria-current={p.selected===c.id&&!media.layer} className="project-occurrence"
        onClick={()=>{media.close();selectCut(s,c,true)}} title={t('このカットへ移動','Go to cut')}>
        <Icon name="sequence" size={14}/><span className="text">{timeSpan(c)}</span><Icon name="right" size={14}/>
      </button>)}
      {!uses.length&&<p className="project-note">{t('まだ使われていません','Not used yet')}</p>}
    </div>
    {renaming!=null&&<Rename s={s} id={renaming} close={()=>rename(null)}/>}
  </section>
}

function dissolveLimit(p:Project,c:Piece){
  const i=p.cuts.findIndex(a=>a.id===c.id)
  if(i<1)return 0
  const prev=p.cuts[i-1]
  return Math.min(prev.length-prev.blend-1,c.length-1-(p.cuts[i+1]?.blend??0))
}
// Each transition is stored on its incoming cut. On the first cut, both
// the toolbar and the inspector operate on its outgoing transition.
function transition(p:Project,c?:Piece){
  const outgoing=c===p.cuts[0]
  const join=outgoing?p.cuts[1]:c
  const max=join?dissolveLimit(p,join):0
  const tip=!join?t('シーケンスにシーンを2つ以上並べてください。','Add at least two scenes to the sequence.'):
    outgoing?t('次のカットとのディゾルブ','Dissolve into next cut'):t('前のカットとのディゾルブ','Dissolve from previous cut')
  return {join,max,outgoing,tip}
}
function canSplit(p:Project,c:Piece,f:number){
  const next=p.cuts[p.cuts.indexOf(c)+1]
  return f>c.start+c.blend&&f<c.start+c.length-(next?.blend??0)
}
type Occurrence={piece:Piece,index:number}
type SourceUsage={items:Occurrence[],current:Occurrence,gaps:[number,number][]}
export function sourceUsage(p:Project):SourceUsage|null{
  if(!p.active||fullSceneCut(p))return null
  const items=p.cuts.flatMap((piece,i)=>piece.scene===p.active?[{piece,index:i+1}]:[])
  if(!items.length)return null
  const current=items.find(c=>c.piece.id===p.selected)??items[0]
  // Merge ranges used more than once before shading gaps in the scene.
  const gaps:[number,number][]=[]
  let edge=-Infinity
  for(const {piece:c} of [...items].sort((a,b)=>a.piece.offset-b.piece.offset)){
    if(c.offset>edge)gaps.push([edge,c.offset])
    edge=Math.max(edge,c.offset+c.sourceLength)
  }
  gaps.push([edge,Infinity])
  return {items,current,gaps}
}

function SequenceClock({s,c}:{s:Workspace,c:Piece}){
  const delta=Math.floor(playhead.use())-c.offset
  const inside=delta>=0&&delta<c.sourceLength
  const f=c.start+(inside?delta:0)
  const label=inside?t('シーケンスの同じ位置を開く','Open this frame in the sequence'):t('シーケンスでカットの先頭を開く','Open the cut start in the sequence')
  return <Btn className="source-clock" tip={label+'　'+f+' F'} onClick={()=>editProject(s,'open',{id:0,cut:c.id})}>
    <span className="text">{inside?f+' F':t('範囲外','Outside')}</span>
  </Btn>
}
type SourceScale={usage:SourceUsage,x:(frame:number)=>number,w:number}
export function SourceContext({s,usage,x,w,wheel,reveal}:SourceScale & {s:Workspace,reveal:(from:number,to:number)=>void,
  wheel:(deltaX:number,deltaY:number,ctrl:boolean,shift:boolean,mx:number)=>void}){
  const {items,current}=usage
  const focus=async(c:Piece)=>{
    if(await editProject(s,'focus',{id:c.id}))reveal(c.offset,c.offset+c.sourceLength-1)
  }
  const name=({piece:c,index}:Occurrence)=>'#'+index+'　'+timeSpan(c)
  const hint=(u:Occurrence)=>t('シーン内 ','Source ')+u.piece.offset+' – '+(u.piece.offset+u.piece.sourceLength-1)+' F　→　'+s.project.name+'　'+name(u)
  return <div className="source-context">
    <div className="source-actions">
      <Menu icon="sequence" tip={t('シーケンスでの使用箇所','Uses in sequence')+'　'+hint(current)}
        items={[t('シーケンスでの使用箇所','Uses in sequence'),...items.map(u=>({
          label:name(u),hint:hint(u),checked:current===u,run:()=>focus(u.piece)}))]}>
        <span className="text">{t('カット ','Cut ')+current.index}</span>
      </Menu>
      <SequenceClock s={s} c={current.piece}/>
      <Btn icon="play" tip={t('前後のカットを含めて再生し、このシーンに戻る','Play with adjacent cuts, then return to this scene')}
        onClick={()=>editProject(s,'review',{id:current.piece.id})}><span>{t('前後再生','Review')}</span></Btn>
    </div>
    <div className="source-spans" onWheel={e=>wheel(e.deltaX,e.deltaY,commandKey(e)||e.altKey,e.shiftKey,e.clientX-e.currentTarget.getBoundingClientRect().left)}>
      {items.map(u=>{
        const c=u.piece,left=Math.max(0,x(c.offset-.5)),right=Math.min(w,x(c.offset+c.sourceLength-.5))
        return right>left&&<button key={c.id} aria-current={current===u} aria-label={hint(u)} title={hint(u)}
          style={{left,width:Math.max(1,right-left)}} onClick={()=>focus(c)}>
          <span className="text">{name(u)}</span></button>
      })}
    </div>
  </div>
}
export function SourceShade({usage,x,w,top}:{top:number}&SourceScale){
  return <div className="source-shade" style={{top}} aria-hidden>
    {usage.gaps.map(([a,b],i)=>{
      const left=a===-Infinity?0:Math.max(0,x(a-.5)),right=b===Infinity?w:Math.min(w,x(b-.5))
      return right>left&&<i key={i} style={{left,width:right-left}}/>
    })}
  </div>
}
const reused=(s:Workspace,c:Piece)=>s.project.cuts.some(p=>p.id!==c.id&&p.scene===c.scene)
const uniqueTip=()=>t('このカットのシーンを複製し、ほかのカットに影響を与えずに編集できるようにします。','Create a separate copy of the scene for this cut. Other cuts keep using the original.')

export function cutActions(s:Workspace):MenuItem[]{
  const c=activeCut(s),disabled=!c||s.compositeOpen
  return [
    '',{label:t('シーンを編集','Edit scene'),icon:'scene',disabled,run:()=>c&&openSource(s,c)},
    {label:t('カットを分割','Split scene cut'),keywords:'区間を分割',icon:'split',disabled:disabled||!c||!canSplit(s.project,c,Math.floor(s.tick.at)),
      run:()=>{const at=Math.floor(playhead.get());if(c&&canSplit(s.project,c,at))return editProject(s,'split',{id:c.id,at})}},
    {label:t('カットを複製（シーンを共有）','Duplicate cut with shared scene'),keywords:'区間を複製',icon:'copy',disabled,run:()=>c&&editProject(s,'duplicate',{id:c.id})},
    {label:t('このカットを独立','Make cut unique'),hint:uniqueTip(),disabled:disabled||!c||!reused(s,c),run:()=>c&&editProject(s,'detach',{id:c.id})},
    {label:t('カットを削除','Remove scene cut'),keywords:'区間を削除',icon:'delete',disabled,run:()=>c&&editProject(s,'delete',{id:c.id})}
  ]
}
export function SequenceInsert({s,scroll}:{s:Workspace,scroll:()=>void}){
  const media=useMedia()
  return <Menu tip={t('シーンを末尾に追加','Append scene')} icon="plus" items={s.project.scenes.map(a=>({
    label:a.name,run:()=>{scroll();media.close();return editProject(s,'insert',{scene:a.id})}
  }))}>{t('シーン','Scene')}</Menu>
}
export function SequenceTools({s}:{s:Workspace}){
  const c=activeCut(s)
  const frame=Math.floor(playhead.use())
  const {join,max,tip}=transition(s.project,c)
  return <div className="tl-group">
      <Btn icon="split" tip={t('現在位置でカットを分割','Split scene at playhead')} disabled={!c||!canSplit(s.project,c,frame)}
        onClick={()=>c&&editProject(s,'split',{id:c.id,at:frame})}>{t('分割','Split')}</Btn>
      <Btn icon="dissolve" disabled={!join||max<1} active={!!join?.blend} tip={tip}
        onClick={()=>join&&editProject(s,'dissolve',{id:join.id,frames:join.blend?0:Math.min(12,max)})}>
        {t('ディゾルブ','Dissolve')}{!!join?.blend&&' '+join.blend+' F'}</Btn>
      {divider}<Btn icon="copy" disabled={!c} tip={t('元のシーンを共有してカットを複製　Ctrl＋D','Duplicate cut with shared scene  Ctrl+D')} onClick={()=>c&&editProject(s,'duplicate',{id:c.id})}/>
      <Btn icon="delete" disabled={!c} tip={t('カットだけを削除して元のシーンを残す　Delete','Delete the cut and keep its source scene  Delete')} onClick={()=>c&&editProject(s,'delete',{id:c.id})}/>
    </div>
}
export function SequenceHeading({s}:{s:Workspace}){
  const f=playhead.use()
  const c=at(s,f)
  return <><Icon name="sequence"/><strong className="text">{t('プレビュー','Preview')}</strong>
    {c&&<>{divider}
      <Btn className="preview-source" icon="scene" tip={t('表示中のシーンをこの位置で開く','Open the visible scene at this frame')+'　'+byId(s,c.scene).name}
        onClick={()=>openSource(s,c)}><span className="text">{byId(s,c.scene).name}</span><Icon name="pop" size={14}/></Btn></>}
  </>
}
export function SequenceTrackName({s}:{s:Workspace}){
  const m=useMedia()
  return <div className="track-row media-name" aria-current={!m.layer}><i/>
    <button title={t('現在位置のカットを選択','Select the scene cut at the playhead')} onClick={()=>{m.close();const c=at(s,playhead.get());if(c)selectCut(s,c)}}>
      <Icon name="sequence" size={15}/><span className="text">{t('シーン','Scenes')}</span><span className="usage">{s.project.cuts.length}{t(' カット',s.project.cuts.length===1?' cut':' cuts')}</span>
    </button>
  </div>
}

export function SequenceLane({x,dx,w}:{x:(f:number)=>number,dx:number,w:number}){
  const m=useMedia(),s=m.desk.s
  const row=useRef<HTMLDivElement>(null)
  const [edge,showEdge]=useState<{at:number,label:string}|null>(null)
  const cuts=s.project.cuts
  const choose=(c:Piece,jump=false)=>{
    m.close()
    selectCut(s,c,jump)
  }
  const begin=(e:PE,c:Piece,part:'head'|'tail'|'body'|'join')=>{
    if(e.button!==0)return
    const first=e.clientX
    const b=row.current!.getBoundingClientRect()
    const end=byId(s,c.scene).end
    const name=byId(s,c.scene).name
    const show=(at:number,label:string)=>showEdge({at:clamp(x(at),1,w-2),label})
    let moved=false
    drag(e,(ev,final)=>{
      if(final)showEdge(null)
      if(!moved&&Math.abs(ev.clientX-first)<4){if(final)choose(c);return}
      moved=true
      const n=Math.round((ev.clientX-first)/Math.max(.001,dx))
      if(part==='body'){
        const target=cuts.find(other=>other!==c&&ev.clientX-b.left<x(other.start+other.length/2))
        if(!final)show(target?.start??s.end+1,name)
        else if(ev.clientY>=b.top-36&&ev.clientY<=b.bottom+36){
          m.close();void editProject(s,'move',{id:c.id,before:target?.id??null})
        }
      }else if(part==='join'){
        const frames=clamp(c.blend-n,0,dissolveLimit(s.project,c))
        if(!final)show(c.start+c.blend-frames,t('ディゾルブ ','Dissolve ')+frames+' F')
        else {m.close();void editProject(s,'dissolve',{id:c.id,frames})}
      }else{
        const delta=part==='head'?clamp(n,-c.offset,c.sourceLength-1):clamp(n,1-c.length,Math.max(0,end+1-c.offset-c.length))
        const length=c.length+(part==='head'?-delta:delta)
        const offset=c.offset+(part==='head'?delta:0)
        if(!final)show(c.start+(part==='head'?0:c.length)+delta,length+' F')
        else if(delta){m.close();void editProject(s,'trim',{id:c.id,offset,length})}
      }
    },()=>showEdge(null))
  }
  return <div className="assembly-row" ref={row}>
    {!cuts.length&&<span className="project-note">{t('「プロジェクト」からシーンをドラッグするか、シーン名の横の「＋」を押して追加してください。','Drag a scene from Project or click the + next to its name to add it.')}</span>}
    {cuts.map((c,i)=>{
      const left=x(c.start),right=x(c.start+c.length),width=right-left
      if(right<=0||left>=w)return null
      const item=byId(s,c.scene),mix=c.blend*dx
      const nextMix=(cuts[i+1]?.blend??0)*dx
      const label=item.name+'　'+timeSpan(c)
      return <div className="assembly-cut" key={c.id} data-cut={c.id} data-selected={!m.layer&&c.id===s.project.selected}
          style={{left,width:Math.max(2,width)}}>
        <button className="assembly-main" title={label+t('　ドラッグしてカットを並べ替えます。ダブルクリックすると元のシーンを編集できます。','Drag to reorder cuts. Double-click a cut to edit its source scene.')}
          onPointerDown={e=>begin(e,c,'body')} onClick={e=>{if(!e.detail)choose(c,true)}} onDoubleClick={()=>openSource(s,c)}>
          <span style={{marginLeft:Math.max(mix,-left,0),maxWidth:Math.max(0,Math.min(width-nextMix,w-left)-Math.max(mix,-left,0)-14)}}>
            <strong className="text">{item.name}</strong>
            {width>135&&<span>{c.length} F</span>}
            {!!c.effects.layers.length&&<Icon name="settings" size={13}/>}
          </span>
        </button>
        {width-mix-nextMix>22&&<>
          <button className="assembly-edge first" style={{left:mix}} onPointerDown={e=>begin(e,c,'head')}
            title={t('元シーンの開始位置を調整','Trim source in point')} aria-label={item.name+t(' の開始位置',' start')}/>
          <button className="assembly-edge last" style={{right:nextMix}} onPointerDown={e=>begin(e,c,'tail')}
            title={t('元シーンの終了位置を調整','Trim source out point')} aria-label={item.name+t(' の終了位置',' end')}/>
        </>}
        {mix>0&&<button className="assembly-join" onPointerDown={e=>begin(e,c,'join')}
          style={{width:Math.max(4,mix)}} title={t('ディゾルブの長さ　','Dissolve duration · ')+c.blend+' F'}>
          {mix>=20&&<Icon name="dissolve" size={15}/>}
        </button>}
      </div>
    })}
    {edge&&<div className="assembly-marker" style={{left:edge.at}}><span style={edge.at>w-130?{right:3}:{left:3}}>{edge.label}</span></div>}
  </div>
}

function InstanceEffects({s,c}:{s:Workspace,c:Piece}){
  const stack=c.effects
  const apply=(value:Stack)=>editProject(s,'effects',{id:c.id,stack:value})
  const update=(change:(layers:Stack['layers'])=>void)=>{
    const next=structuredClone(stack)
    change(next.layers);next.preset=null
    return apply(next)
  }
  const choose=(key:Preset)=>apply(preset(key,-1,1_000_000,0,s.english).stack)
  const add=(kind:Kind)=>{
    const uid=ids(stack)
    const l=addLayer(uid(),t(...tools[kind].name),1_000_000,0,[makeEffect(uid(),kind,-1)])
    return update(layers=>layers.unshift(l))
  }
  const presetItems:MenuItem[]=['plain' as Preset,...presetKeys].map(k=>({
    label:t(...names[k]),checked:stack.preset===k||k==='plain'&&!stack.layers.length,run:()=>choose(k)
  }))
  return <div className="instance-effects">
    <h3>{t('カットエフェクト','Cut effects')}<span className="spring"/>
      <Menu tip={t('このカットだけにエフェクトを追加','Add an effect to this cut only')} icon="plus" arrow={false} disabled={stack.layers.length>=16}
        items={(Object.keys(tools) as Kind[]).filter(k=>k!=='focus').map(kind=>({label:t(...tools[kind].name),run:()=>add(kind)}))}/>
    </h3>
    <div className="instance-look">
      <span>{t('プリセット','Preset')}</span>
      <Menu tip={t('このカットのエフェクトを置き換え','Replace effects on this cut')} items={presetItems}>
        <span className="text">{stack.preset?t(...names[stack.preset]):stack.layers.length?t('カスタム','Custom'):t('未適用','None')}</span>
      </Menu>
    </div>
    {stack.layers.map((l,i)=><div key={l.id} className="instance-layer">
      <div>
        <Btn icon={l.enabled?'visible':'hidden'} size={14} tip={l.enabled?t('無効にする','Disable'):t('有効にする','Enable')}
          onClick={()=>update(layers=>layers[i].enabled=!l.enabled)}/>
        <strong className="text" title={l.name}>{l.name}</strong>
        <NumberBox v={l.opacity.value} min={0} max={100} label={t('適用量（%）','Amount (%)')} onSet={v=>update(layers=>layers[i].opacity.value=v)}/>
        <span>%</span>
        <Btn icon="delete" size={14} tip={t('この効果を削除','Remove effect')} onClick={()=>update(layers=>layers.splice(i,1))}/>
      </div>
      {l.effects.map((fx,j)=><details key={fx.id}>
        <summary>
          <Btn icon={fx.enabled?'visible':'hidden'} size={14} tip={fx.enabled?t('無効にする','Disable'):t('有効にする','Enable')}
            onClick={e=>{e.preventDefault();update(layers=>layers[i].effects[j].enabled=!fx.enabled)}}/>
          <span className="text" data-enabled={fx.enabled}>{t(...tools[fx.kind].name)}</span>
          <Btn icon="delete" size={14} tip={t('エフェクトを削除','Remove effect')} onClick={e=>{
            e.preventDefault()
            update(layers=>l.effects.length===1?layers.splice(i,1):layers[i].effects.splice(j,1))
          }}/>
        </summary>
        {fx.kind==='lut'&&<label>LUT<select value={fx.lut} onChange={e=>update(layers=>layers[i].effects[j].lut=e.target.value)}>
          {Object.entries(luts).map(([key,label])=><option key={key} value={key}>{t(...label)}</option>)}</select></label>}
        {Object.entries(effectParams(fx)).map(([key,p])=><label key={key}>
          <span className="text">{t(...p.label)}</span>
          <NumberBox v={fx.params[key].value} min={p.min} max={p.max} step={p.step} precision={p.step<.1?2:p.step<1?1:0}
            label={t(...p.label)} onSet={v=>update(layers=>layers[i].effects[j].params[key].value=v)}/>
          <span>{p.unit}</span>
        </label>)}
      </details>)}
    </div>)}
    <p className="project-note">{t('このカットだけに反映します。シーケンス全体の調整は「コンポジット」で行えます。','Only this cut is affected. Use Compositing to adjust the full sequence.')}</p>
  </div>
}
export function SequenceInspector({s}:{s:Workspace}){
  const c=activeCut(s)
  return <section className="project-panel">
    <header className="heading"><Grip panel="properties"/>{t('カット','Scene cut')}</header>
    {c?<CutProperties key={c.id} s={s} c={c}/>:<p className="project-note">{t('トラック上のシーンを選んでください。','Select a scene on the track.')}</p>}
  </section>
}
function CutProperties({s,c}:{s:Workspace,c:Piece}){
  const item=byId(s,c.scene)
  const pos=s.project.cuts.indexOf(c)
  const id=c.id
  const {join,max,tip,outgoing}=transition(s.project,c)
  const last=c.offset+c.sourceLength-1,held=c.length-c.sourceLength
  const trim=(start:number,end:number)=>editProject(s,'trim',{id,offset:start,length:end-start+1})
  const move=(before?:number)=>editProject(s,'move',{id,before:before??null})
  return <div className="cut-properties">
    <div className="cut-summary">
      <strong className="text" title={item.name}>{item.name}</strong>
      <div className="project-pair">
        <span>{t('シーケンス上','In sequence')}　{timeSpan(c)}</span>
        <Btn tip={t('カットの先頭に移動','Go to cut start')} icon="first" onClick={()=>editProject(s,'select',{id,jump:true})}>{t('先頭へ','Go to start')}</Btn>
      </div>
    </div>
    <div className="project-pair cut-source">
      <Menu icon="scene" tip={t('長さ、ディゾルブ、エフェクトを保ってシーンを差し替え','Replace the scene and keep duration, dissolves and effects')}
        disabled={s.project.scenes.length<2} items={s.project.scenes.map(scene=>{
          const freeze=Math.max(0,c.length-scene.end-1)
          const label=scene.name+(freeze&&scene.id!==c.scene?t('　末尾を '+freeze+' F 保持','　Hold last frame for '+freeze+' F'):'')
          return {label,hint:label,checked:scene.id===c.scene,disabled:scene.id===c.scene,run:()=>editProject(s,'replace',{id,scene:scene.id})}
        })}>{t('差し替え','Replace')}</Menu>
      <Btn tip={reused(s,c)?uniqueTip():t('このシーンはほかのカットでは使われていません。','No other cut uses this scene.')}
        icon="copy" disabled={!reused(s,c)} onClick={()=>editProject(s,'detach',{id})}>{t('カットを独立','Make unique')}</Btn>
    </div>
    {held>0&&<p className="project-note cut-hold">{t('最後のフレームを '+held+' F 保持','Last frame held for '+held+' F')}</p>}
    <h3>{t('シーン内の範囲','Source range')}<span className="spring"/>
      <Btn tip={t('シーンの全フレームを使用','Use the entire source scene')} disabled={!c.offset&&c.follow}
        onClick={()=>editProject(s,'trim',{id,offset:0,length:null})}>{t('全体','Full')}</Btn>
    </h3>
    <div className="cut-fields">
      <label>{t('開始','In')}<NumberBox min={0} max={last} v={c.offset} label={t('シーン内の開始フレーム','Source in')} onSet={v=>trim(v,last+held)}/> F</label>
      <label>{t('終了','Out')}<NumberBox min={c.offset} max={item.end} v={last} label={t('シーン内の終了フレーム','Source out')} onSet={v=>trim(c.offset,v)}/> F</label>
      <label>{t('長さ','Duration')}<NumberBox min={1} max={Math.max(c.length,item.end-c.offset+1)} v={c.length} label={t('使用する長さ','Duration')} onSet={length=>editProject(s,'trim',{id,offset:c.offset,length})}/> F</label>
      {join&&<label title={tip}>{outgoing?t('次へディゾルブ','Dissolve out'):t('前からディゾルブ','Dissolve in')}
        <NumberBox min={0} max={max} v={join.blend} disabled={max<1} label={tip}
          onSet={frames=>editProject(s,'dissolve',{id:join.id,frames})}/> F</label>}
    </div>
    <div className="project-pair">
      <Btn icon="left" tip={t('このカットをひとつ前に移動','Move cut earlier')} disabled={pos===0} onClick={()=>move(s.project.cuts[pos-1].id)}>{t('前に移動','Earlier')}</Btn>
      <Btn tip={t('このカットをひとつ後に移動','Move cut later')} disabled={pos===s.project.cuts.length-1} onClick={()=>move(s.project.cuts[pos+2]?.id)}>{t('後に移動','Later')}<Icon name="right" size={14}/></Btn>
    </div>
    <InstanceEffects s={s} c={c}/>
  </div>
}
