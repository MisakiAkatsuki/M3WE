import {composing} from './typing'
import {Component,useRef,useState,useEffect} from 'react'
import type {PointerEvent as PE,ReactNode,CSSProperties} from 'react'
import {Btn,Menu,Popup,GripDots,ScopeTitle,useBounds} from './widgets'
import type {MenuItem} from './widgets'
import {t,send,doc,pane,panelLabel,atom,panelSides} from './store'
import type {Workspace,Args} from './store'

import {Panel as WindowPanel} from './Panel'
import {arrange,edgeAt,geometry,resize,treeOf} from './arrange'
import type {Box,Cut,Tree} from './arrange'

export type Panel='scene'|'properties'|'view'|'timeline'
export type Layout={order:Panel[],detached:Panel[],sizes:number[],tallSides:boolean,tree:Tree|null}
export const detached=panelLabel.startsWith('panel-')?panelLabel.slice(6) as Panel:null
// The enlarged view is temporary. Keep the split tree and each panel's input and scroll state.
export const enlarged=atom<Panel|null>(null)
export function zoomPanel(panel:Panel){
  if(detached||doc.get()?.prefs.layout.detached.includes(panel))return
  enlarged.set(enlarged.get()===panel?null:panel)
}
const dispatch=(kind:string,args:Args={})=>{
  if(kind!=='save'&&kind!=='focus')enlarged.set(null)
  return send('layout',{change:{kind,...args}},null)
}
function name(p:Panel,s:Workspace){
  switch(p){
    case 'scene':return !s.project.active?t('プロジェクト','Project'):s.dialogue?t('セリフ一覧','Phrases'):t('シーン','Scene')
    case 'properties':return s.shelf?t('一時ポーズ','Pose shelf'):s.library?t('プリセット','Presets'):s.dialogue?t('表情調整','Expression settings'):t('プロパティ','Properties')
    case 'view':return t('ビューワー','Viewer')
    case 'timeline':return t('タイムライン','Timeline')
  }
}
function options(s:Workspace,p:Panel):MenuItem[]{
  const l=s.prefs.layout
  const floating=l.detached.includes(p)
  return [name(p,s),...(!floating?[{label:enlarged.get()===p?t('元の大きさに戻す','Restore size'):t('パネルを最大化','Maximize panel'),
      icon:'full' as const,shortcut:p==='timeline'?'Ctrl+Space':undefined,run:()=>zoomPanel(p)}]:[]),floating?
    {label:t('メイン画面に戻す','Dock in main window'),run:()=>dispatch('return',{panel:p})}:
    {label:t('別ウィンドウに移動','Move to new window'),disabled:l.detached.length===3,run:()=>dispatch('float',{panel:p})},
    t('位置を交換','Swap with'),
    ...l.order.filter(k=>k!==p&&!l.detached.includes(k)).map(k=>({label:name(k,s),run:()=>dispatch('swap',{panel:p,with:k})})),
    '',{label:t('初期配置に戻す','Reset layout'),run:()=>dispatch('reset')}]
}

export type NamedLayout={name:string,layout:Layout}
type LayoutEntry={name:string,source:number|null}
function Thumbnail({s,layout}:{s:Workspace,layout:Layout}){
  const regions=geometry(layout,1920,1006)
  return <>
    <div className="layout-map">
      {Array.from(regions.cells,([p,b])=><span key={p} title={name(p,s)} data-primary={p==='view'} style={{
        left:b.left/19.2+'%',top:b.top/10.06+'%',width:b.width/19.2+'%',height:b.height/10.06+'%'}}>
        <small className="text">{name(p,s)}</small>
      </span>)}
    </div>
    {!!layout.detached.length&&<p className="faint">{t('別ウィンドウ','Separate windows')}　{layout.detached.map(p=>name(p,s)).join(' / ')}</p>}
  </>
}

function nextTitle(list:LayoutEntry[]){
  let n=1
  const prefix=t('配置 ','Layout ')
  while(list.some(x=>x.name===prefix+n))n++
  return prefix+n
}

export function LayoutList({s}:{s:Workspace}){
  const [expected]=useState(s.prefs.namedLayouts)
  const [rows,setRows]=useState<LayoutEntry[]>(()=>expected.map(({name},source)=>({name,source})))
  const [index,select]=useState(expected.length?0:-1)
  const [busy,block]=useState(false)
  const entry=rows[index]
  const layout=entry?.source==null?s.prefs.layout:expected[entry.source].layout
  const dirty=rows.length!==expected.length||rows.some((v,i)=>v.source!==i||v.name!==expected[i]?.name)
  const titles=rows.map(v=>v.name.trim().toLowerCase())
  const invalid=rows.some((v,i)=>!titles[i]||v.name.length>30||titles.indexOf(titles[i])!==i)
  const replace=(data:Partial<LayoutEntry>)=>setRows(rows.map((v,i)=>i===index?{...v,...data}:v))
  const close=()=>pane.set(null)
  async function apply(now:boolean){
    if(invalid||busy)return
    block(true)
    const ok=await dispatch('saveList',{items:rows,expected,apply:now?index:null})
    if(ok)close()
    else block(false)
  }
  return <WindowPanel title={t('レイアウトの管理','Manage layouts')} width={410}>
    <div className="strip">
      <strong>{t('保存した配置','Saved layouts')}</strong><span className="faint">{rows.length} / 20</span>
      <span className="spring"/>
      <Btn icon="plus" tip={t('現在の配置を追加','Add current layout')} disabled={busy||rows.length>=20}
        onClick={()=>{setRows([...rows,{name:nextTitle(rows),source:null}]);select(rows.length)}}>
        {t('現在の配置を追加','Add current layout')}</Btn>
    </div>
    {!!rows.length&&<div className="layout-list">
      {rows.map((r,i)=><button key={i} aria-pressed={index===i} className="text"
        title={r.name} ref={el=>{if(el&&index===i)el.scrollIntoView({block:'nearest'})}} onClick={()=>select(i)}>
        <span className="text">{r.name||t('名前なし','Untitled')}</span>
        {r.source==null&&<small>{t('現在の配置','Current layout')}</small>}
      </button>)}
    </div>}
    {entry&&<label className="layout-name">{t('名前','Name')}
      <input maxLength={30} value={entry.name} disabled={busy} onFocus={e=>e.target.select()} onChange={e=>replace({name:e.target.value})}/></label>}
    <Thumbnail s={s} layout={layout}/>
    {entry?<div className="strip">
      <button disabled={busy||entry.source==null} onClick={()=>replace({source:null})}>{t('現在の配置で更新','Use current layout')}</button>
      <span className="spring"/>
      <button disabled={busy} onClick={()=>{setRows(rows.filter((_,i)=>i!==index));select(Math.min(index,rows.length-2))}}>
        {t('一覧から削除','Remove from list')}</button>
    </div>:<p className="faint">{t('今の配置を保存して、後から名前で呼び出せます。','Save this layout to recall it by name.')}</p>}
    {invalid&&<p className="caution">{t('名前が空欄か、同じ名前があります。','Check for empty or duplicate names.')}</p>}
    <section>
      <div className="strip">
        <button onClick={close} disabled={busy}>{t('キャンセル','Cancel')}</button>
        <span className="spring"/>
        <button onClick={()=>apply(false)} disabled={busy||!dirty||invalid}>{t('一覧を保存','Save list')}</button>
        <button className="prominent" onClick={()=>apply(true)} disabled={busy||!entry||invalid}>
          {dirty?t('保存して適用','Save and apply'):t('適用','Apply')}</button>
      </div>
    </section>
  </WindowPanel>
}

export function LayoutMenu({s}:{s:Workspace}){
  const l=s.prefs.layout
  const large=enlarged.use()
  const items:MenuItem[]=[
    t('パネルの配置','Panel arrangement'),
    {label:t('下段を広く','Full-width bottom'),checked:!l.tree&&!l.tallSides,run:()=>dispatch('sides',{tall:false})},
    {label:t('両側を縦長に','Full-height sides'),checked:!l.tree&&l.tallSides,run:()=>dispatch('sides',{tall:true})},
    {label:t('左右を交換','Swap sides'),run:()=>dispatch('swap',{panel:l.order[0],with:l.order[2]})},
    t('作業別の配置','Workspaces'),
    {label:t('アニメーション','Animation'),run:()=>dispatch('preset',{name:'animation'})},
    {label:t('ポーズ','Pose'),run:()=>dispatch('preset',{name:'pose'})},
    {label:t('初期配置に戻す','Reset layout'),run:()=>dispatch('reset')},
    t('別ウィンドウ','Separate windows'),
    ...l.order.map(panel=>({
      label:name(panel,s),checked:l.detached.includes(panel),
      hint:l.detached.includes(panel)?t('メイン画面に戻す','Dock in main window'):t('別ウィンドウに移動','Move to new window'),
      disabled:!l.detached.includes(panel)&&l.detached.length===3,
      run:()=>dispatch(l.detached.includes(panel)?'return':'float',{panel})})),
    {label:t('すべて戻す','Dock all'),disabled:!l.detached.length,run:()=>dispatch('returnAll')},'',
    {label:t('現在の配置を保存','Save layout'),run:()=>dispatch('save')},
    {label:t('保存した配置を呼び出す','Restore saved layout'),disabled:!s.prefs.savedLayout,run:()=>dispatch('restore')},
    t('名前付きレイアウト','Named layouts'),
    {label:t('レイアウトの管理…','Manage layouts…'),run:()=>pane.set('layouts')},
    ...s.prefs.namedLayouts.map(({name})=>({label:name,run:()=>dispatch('apply',{name})})),
  ]
  return <>{l.detached.map(panel=><button key={panel} className="focus-panel" disabled={s.compositeOpen} onClick={()=>dispatch('focus',{panel})}
    title={t('別ウィンドウを表示','Show window')+'　'+name(panel,s)}>{name(panel,s)}</button>)}
    {large&&<Btn className="restore-panel" icon="full" disabled={s.compositeOpen} tip={t('最大化を解除  Esc','Restore layout  Esc')} onClick={()=>enlarged.set(null)}><span>{t('元の大きさに戻す','Restore size')}</span></Btn>}
    <Menu className="layout-switch" icon="layout" disabled={s.compositeOpen} tip={s.compositeOpen?t('編集画面でレイアウトを変更できます','Layout is available in the Edit workspace'):t('パネルの配置と別ウィンドウ','Panel layout and windows')} items={items}><span>{t('レイアウト','Layout')}</span></Menu></>
}

export function Grip({panel}:{panel:Panel}){
  const [popup,show]=useState<{x:number,y:number}|null>(null)
  const s=doc.use()!
  const drag=useRef<{x:number,y:number,started:boolean}|null>(null)
  type Drop={tree:Tree}|{with:Panel}
  const target=useRef<Drop|null>(null)
  const flag=(drop:Drop|null,box?:Box)=>{
    target.current=drop
    const hint=document.querySelector<HTMLElement>('.desk-grid>.dock-hint')
    if(!hint)return
    hint.hidden=!drop||!box
    if(!drop||!box)return
    const label='tree' in drop?t('分割','Split'):t('交換','Swap')
    hint.textContent=name(panel,s)+'　'+label
    const {left,top,width,height}=box
    Object.assign(hint.style,{left:left+'px',top:top+'px',width:width+'px',height:height+'px'})
  }
  function move(e:PE){
    const m=drag.current
    if(!m||detached||enlarged.get())return
    if(!m.started&&Math.hypot(e.clientX-m.x,e.clientY-m.y)<5)return
    m.started=true
    const root=e.currentTarget.closest<HTMLElement>('.desk-grid')
    if(!root)return
    const l=s.prefs.layout,{clientX:x,clientY:y}=e
    const rect=root.getBoundingClientRect(),w=root.clientWidth,h=root.clientHeight
    const outer=edgeAt(rect,x,y,true)
    const node=document.elementFromPoint(x,y)?.closest<HTMLElement>('[data-dock]')
    const dest=node?.dataset.dock as Panel|undefined
    if(!outer&&(!node||!dest||dest===panel))return flag(null)
    const edge=outer??edgeAt(node!.getBoundingClientRect(),x,y)
    if(edge){
      const tree=arrange(l,w,h,panel,outer?null:dest!,edge)
      flag({tree},geometry({...l,tree},w,h,!!s.library).cells.get(panel))
    }else{
      const order=l.order.map(p=>p===panel?dest!:p===dest?panel:p)
      flag({with:dest!},geometry({...l,order},w,h,!!s.library).cells.get(panel))
    }
  }
  const clear=()=>{flag(null);drag.current=null}
  const large=enlarged.use()
  const title=detached?t('パネルの配置と復帰','Panel layout and docking')
    :large?t('パネルの配置とサイズの復元','Panel layout and sizing')
    :t('端で分割、中央で交換、画面外で別ウィンドウ','Drag to an edge to split, the center to swap, or outside to detach')
  return <><button type="button" title={title} aria-label={title} className="grip" aria-haspopup="menu" aria-expanded={!!popup}
    onPointerDown={e=>{
      if(e.button!==0)return
      e.currentTarget.setPointerCapture(e.pointerId)
      drag.current={x:e.clientX,y:e.clientY,started:false}
    }}
    onPointerMove={move} onPointerUp={e=>{
      if(e.button!==0)return
      const started=drag.current?.started,drop=target.current
      clear()
      if(started){
        if(drop&&'tree' in drop)void dispatch('arrange',{order:s.prefs.layout.order,tree:drop.tree})
        else if(drop)void dispatch('swap',{panel,with:drop.with})
        else if(e.clientX<0||e.clientY<0||e.clientX>=innerWidth||e.clientY>=innerHeight)void dispatch('float',{panel})
      }else{
        const r=e.currentTarget.getBoundingClientRect()
        show({x:r.left,y:r.bottom+2})
      }
    }}
    onClick={e=>{if(e.detail===0){const r=e.currentTarget.getBoundingClientRect();show({x:r.left,y:r.bottom+2})}}}
    onLostPointerCapture={clear} onPointerCancel={clear}
    onContextMenu={e=>{e.preventDefault();show({x:e.clientX,y:e.clientY})}}>
    <GripDots/>
  </button>{popup&&<Popup items={options(s,panel)} x={popup.x} y={popup.y} close={()=>show(null)}/>}</>
}

// The compositing workspace has two attached tools. Let each move across
// its own splitter while retaining the preview's aspect ratio and size.
export function EdgeGrip({panel}:{panel:'preview'|'effects'|'layers'|'render'}){
  const sides=panelSides.use()
  const [popup,show]=useState<{x:number,y:number}|null>(null)
  const start=useRef<{x:number,y:number,rect:DOMRect}|null>(null)
  const [hint,mark]=useState<{x:number,y:number,label:string}|null>(null)
  const vertical=panel==='layers'
  const both=panel==='preview'
  const id=vertical?'layersTop':panel==='render'?'renderLeft':'effectsLeft'
  const first=vertical?t('上に配置','Dock at top'):t('左に配置','Dock on left')
  const last=vertical?t('下に配置','Dock at bottom'):t('右に配置','Dock on right')
  const locations=both?[t('左上','Top left'),t('右上','Top right'),t('左下','Bottom left'),t('右下','Bottom right')]:[first,last]
  const current=both?Number(sides.effectsLeft)+2*Number(sides.layersTop):Number(!sides[id])
  const set=(n:number)=>panelSides.set(both?{...sides,effectsLeft:!!(n%2),layersTop:n>1}:{...sides,[id]:n===0})
  const option=(e:PE)=>{
    const pos=start.current
    if(!pos||Math.hypot(e.clientX-pos.x,e.clientY-pos.y)<5)return null
    const {left,top,width,height}=pos.rect
    const right=e.clientX>=left+width/2,bottom=e.clientY>=top+height/2
    return both?Number(right)+2*Number(bottom):Number(vertical?bottom:right)
  }
  const clear=()=>{start.current=null;mark(null)}
  const menu=(el:HTMLElement)=>{const r=el.getBoundingClientRect();show({x:r.left,y:r.bottom+2})}
  const title=both?t('ドラッグでプレビューの位置を変更','Drag to position preview'):
    vertical?t('上下にドラッグで移動。クリックで配置を選択','Drag up or down, or click to choose a position'):
      t('左右にドラッグで移動。クリックで配置を選択','Drag left or right, or click to choose a position')
  return <><button className="grip" aria-label={title} title={title} aria-haspopup="menu" aria-expanded={!!popup}
    onPointerDown={e=>{
      if(e.button!==0)return
      const el=e.currentTarget
      const area=panel==='render'?document.documentElement:el.closest('.comp')
      if(!area)return
      start.current={x:e.clientX,y:e.clientY,rect:area.getBoundingClientRect()}
      el.setPointerCapture(e.pointerId)
    }}
    onPointerMove={e=>{if(start.current){
      const n=option(e)
      mark(n==null?null:{x:Math.min(innerWidth-136,e.clientX+12),y:Math.min(innerHeight-36,e.clientY+10),label:locations[n]})
    }}}
    onPointerUp={e=>{if(start.current&&e.button===0){
      const n=option(e)
      clear()
      if(n==null)menu(e.currentTarget)
      else set(n)
    }}}
    onLostPointerCapture={clear} onPointerCancel={clear} onKeyDown={e=>{if(e.key==='Escape')clear()}}
    onClick={e=>{if(!e.detail)menu(e.currentTarget)}}
    onContextMenu={e=>{e.preventDefault();menu(e.currentTarget)}}><GripDots/></button>
    {hint&&<span className="edge-drag-label" style={{left:hint.x,top:hint.y}}>{hint.label}</span>}
    {popup&&<Popup items={locations.map((label,i)=>({label,checked:i===current,run:()=>set(i)}))} x={popup.x} y={popup.y} close={()=>show(null)}/>}
  </>
}

// Panels own local input, not the document. A rendering error should allow
// the rest of the project (notably Save and Undo) to remain usable.
class PanelBoundary extends Component<{children:ReactNode,panel:Panel},{error:string|null}>{
  state:{error:string|null}={error:null}
  static getDerivedStateFromError(e:unknown){
    return {error:e instanceof Error?e.message:String(e)}
  }
  render(){
    if(this.state.error==null)return this.props.children
    return <section className="panel">
      <div className="heading">{name(this.props.panel,doc.get()!)}</div>
      <div className="ins-content" style={{padding:12,overflowWrap:'anywhere'}} role="alert">
        <strong>{t('パネルを表示できませんでした','Could not display this panel')}</strong>
        <p>{t('パネルを開き直しても、作品に反映済みの変更は残ります。','Changes applied to the project are kept when you reopen the panel.')}</p>
        <button onClick={()=>this.setState({error:null})}>{t('開き直す','Reopen panel')}</button>
        <p className="faint">{this.state.error}</p>
      </div>
    </section>
  }
}

type Content=Record<Panel,ReactNode>
const dock=(p:Panel,content:Content,style:CSSProperties={})=>
  <div key={p} className="dock-cell" data-dock={p} style={style}><PanelBoundary panel={p}>{content[p]}</PanelBoundary></div>
// Keep one keyed React child per panel even when it changes parent in the
// logical split tree. Moving a panel must not reset its scroll or input state.
export function Panels({s,content}:{s:Workspace,content:Content}){
  const [host,{w,h}]=useBounds<HTMLDivElement>()
  const [temp,preview]=useState<Tree|null>(null)
  const dragging=useRef<{pos:number,cut:Cut,tree:Tree,next:Tree|null}|null>(null)
  const l=s.prefs.layout
  const large=enlarged.use()
  const z=large&&!l.detached.includes(large)?large:null
  useEffect(()=>{if(large&&!z)enlarged.set(null)},[large,z])
  useEffect(()=>{
    if((s.shelf||s.library)&&enlarged.get()!=='properties')enlarged.set(null)
  },[!!s.shelf,!!s.library])
  const rendering=pane.use()?.startsWith('output-')&&!z&&!l.detached.includes('properties')&&!l.detached.includes('view')
  const layout=temp==null?l:{...l,tree:temp}
  // Temporarily use the inspector's space for output. Keep its local state
  // mounted and never persist the temporary split to the workspace layout.
  const plan=geometry(rendering?{...layout,detached:[...l.detached,'properties']}:layout,w,h,!!s.library)
  if(rendering)plan.cells.set('properties',{left:0,top:0,width:0,height:0})
  const save=(tree:Tree)=>void dispatch('arrange',{order:l.order,tree}).finally(()=>preview(null))
  const handles=plan.cuts.map(cut=>{
    // Keep the separators opaque over the native surface. Resizing this
    // temporary layout would save workspace sizes without the inspector.
    if(rendering)return <div key={'bar'+cut.path} aria-hidden="true"
      style={{position:'absolute',...cut.box,background:'var(--desk)',pointerEvents:'none'}}/>
    const vertical=cut.axis==='x'
    const coord=(e:PE)=>vertical?e.clientX:e.clientY
    return <div key={'bar'+cut.path} className={'splitter '+(vertical?'':'horizontal')} style={{position:'absolute',...cut.box}}
      role="separator" aria-label={t('パネルの大きさ','Panel size')} tabIndex={0} aria-orientation={vertical?'vertical':'horizontal'}
      aria-valuenow={cut.first} aria-valuemin={cut.limit[0]} aria-valuemax={cut.limit[1]}
      onPointerDown={e=>{
        if(e.button!==0)return
        e.currentTarget.setPointerCapture(e.pointerId)
        dragging.current={pos:coord(e),cut,tree:treeOf(l,w,h),next:null}
      }}
      onPointerMove={e=>{
        const m=dragging.current
        if(!m||!e.currentTarget.hasPointerCapture(e.pointerId))return
        m.next=resize(m.tree,m.cut,m.cut.first+coord(e)-m.pos)
        preview(m.next)
      }}
      onPointerUp={()=>{
        const tree=dragging.current?.next
        dragging.current=null
        if(tree!=null)save(tree)
      }}
      onPointerCancel={()=>{dragging.current=null;preview(null)}}
      onDoubleClick={()=>{
        const base=geometry({...l,tree:null,sizes:[252,276,326]},w,h,!!s.library)
        const original=base.cuts.find(c=>c.path===cut.path&&c.axis===cut.axis)
        save(resize(treeOf(l,w,h),cut,original?.first??cut.total/2))
      }}
      onKeyDown={e=>{
        if(composing(e)||!(vertical?['ArrowLeft','ArrowRight']:['ArrowUp','ArrowDown']).includes(e.key))return
        e.preventDefault()
        save(resize(treeOf(l,w,h),cut,cut.first+(['ArrowRight','ArrowDown'].includes(e.key)?1:-1)*(e.shiftKey?32:8)))
      }}/>
  })
  return <div id="project-desk" role="tabpanel" aria-labelledby="active-project-tab" className="desk-grid" ref={host}>
    {Array.from(plan.cells,([p,box])=>dock(p,content,z===p?{position:'absolute',inset:0}:
      {position:'absolute',...box,visibility:z||rendering&&p==='properties'?'hidden':undefined}))}
    {!z&&handles}
    <div className="dock-hint" aria-hidden="true" hidden/>
  </div>
}
export function Detached({content,panel}:{content:Content,panel:Panel}){
  const s=doc.use()!
  const p=s.project,scene=p.active!==0
  const title=scene?p.scenes.find(a=>a.id===p.active)?.name??'':p.name
  const restore=t('メイン画面に戻す','Dock in main window')
  return <div className="solo-desk"><div className="strip panel-bar">
    <ScopeTitle scene={scene} name={title}/>
    <span className="text" title={title} aria-hidden>{title}</span>
    <Btn icon="dock" className="return-panel" tip={restore} onClick={()=>dispatch('return',{panel})}>
      <span>{restore}</span>
    </Btn>
  </div>{dock(panel,content)}</div>
}
