import {commandKey} from './platform'
import {useState} from 'react'
import type {PointerEvent as PE} from 'react'
import {useMedia,shots} from './Media'
import {Btn,Icon,Menu,NumberBox,divider} from './widgets'
import {drag,sortDrag} from './compositeEditor'
import {at,bound,joinWidth,layerGroups,markers,maxLayers,moveGroup,roll,setValue,toggle,depthParams,effectParams,trim} from './compositeModel'
import type {Property} from './Media'
import type {Layer} from './compositeModel'
import {t,send,playhead} from './store'
import type {Workspace,Track} from './store'
import {neighbor} from './LayerFields'
import {cameraName} from './MediaProperties'
import {SequenceInsert,SequenceLane,SequenceTools,SequenceTrackName} from './Sequence'
import {ClipToolbar,canMakeClip,commandClip} from './ClipTracks'
import type {Mode} from './Timeline'

export type Lane={type:'camera'|'text'|'adjust'|'sequence',layers:Layer[],field?:Property,open?:boolean}
const caption=(l:Layer)=>l.text?.body.trim().replace(/\s+/g,' ')||l.name
const properties=(layers:Layer[])=>{
  const fields:Property[]=[{id:'opacity',label:layers[0].text?t('不透明度','Opacity'):t('適用量','Amount'),access:a=>a.opacity}]
  if(layers[0].text){
    for(const [key,label] of [['x',t('位置 X','Position X')],['y',t('位置 Y','Position Y')],['scale',t('スケール','Scale')],['rotation',t('回転','Rotation')]] as const){
      fields.push({id:key,label,access:a=>a.text?.[key]})
    }
  }else{
    const found=new Set<string>()
    for(const l of layers)l.effects.forEach((fx,i)=>{
      for(const [key,c] of Object.entries(fx.params)){
        const id=i+':'+fx.kind+':'+key
        if(found.has(id)||!c.keys.length)continue
        found.add(id)
        const spec=effectParams(fx)[key]??depthParams[key as keyof typeof depthParams]
        if(!spec)continue
        const label=t(...spec.label)
        fields.push({id,label,access:a=>a.effects[i]?.kind===fx.kind?a.effects[i].params[key]:undefined})
      }
    })
  }
  return fields
}
function row(media:Lane,name:string,frames:number[]):Track{
  // This row owns its keys. It never enters the skeletal key-selection path.
  return {media,name,frames,target:'Camera',kind:'camera',group:0,bands:[],selected:[]}
}
const owned=(l:Layer,n:number)=>n>=l.start&&n<=l.end
export function mediaRows(s:Workspace,layers:Layer[],clips:boolean,open:Set<number>,keysOnly:boolean){
  const rows:Track[]=[]
  const cuts=Object.keys(s.rig.cuts).map(Number)
  for(const group of layerGroups(layers)){
    const l=group[0],type=l.text?'text':'adjust'
    const fields=properties(group)
    const frames=group.flatMap(item=>markers(item).filter(n=>owned(item,n)))
    if(!clips&&keysOnly&&!frames.length)continue
    const expanded=open.has(l.id)
    rows.push(row({type,layers:group,open:expanded},caption(l),frames))
    if(expanded){
      for(const field of fields){
        const times=group.flatMap(a=>field.access(a)?.keys.map(k=>k[0]).filter(n=>owned(a,n))??[])
        if(!clips&&keysOnly&&!times.length)continue
        rows.push(row({type,layers:group,field},field.label,times))
      }
    }
  }
  // The output camera or the assembled scene is the base image.
  if(s.project.active===0)rows.push(row({type:'sequence',layers:[]},t('シーン','Scenes'),[]))
  else if(clips||cuts.length)rows.push(row({type:'camera',layers:[]},clips?t('出力カメラ','Output camera'):t('カメラ切替','Camera cuts'),cuts))
  return rows
}
function activeLayer(g:Layer[],id?:number){
  return g.find(a=>a.id===id)??g.find(a=>owned(a,Math.floor(playhead.get())))??g[0]
}
export function MediaName({lane:r,label,clips,expand}:{lane:Lane,label:string,clips:boolean,expand:(id:number)=>void}){
  const m=useMedia()
  const frame=Math.floor(playhead.use())
  if(r.type==='sequence')return <SequenceTrackName s={m.desk.s}/>
  const a=r.field?r.layers.find(l=>owned(l,frame))??activeLayer(r.layers,m.layer?.id):activeLayer(r.layers,m.layer?.id)
  const active=r.type==='camera'?!!m.shot:!!m.layer&&m.layer.id===a.id
  const field=r.field,c=field?.access(a)
  const choose=()=>{
    if(a)m.pick(a.id)
    else m.camera(shots(m.desk.s).find(q=>q.start<=frame&&q.end>=frame)?.start??0)
  }
  if(field)return <div className="track-row media-name child" data-type={r.type}>
    <button onClick={choose} title={label}><span className="text">{label}</span><span className="spring"/>
      <span className="media-value">{c?Number(at(c,frame).toFixed(2)):'–'}</span></button>
    <Btn icon="diamond" solid={c?.keys.some(k=>k[0]===frame)} disabled={!c||!owned(a,frame)} tip={t('現在位置のキーを登録・削除','Toggle key at playhead')}
      onClick={()=>{choose();m.desk.edit(a.id,l=>toggle(field.access(l)!,frame))}}/>
  </div>
  const move=(e:PE)=>{
    if(!a||e.button!==0)return
    const selector='.gutter .media-name[data-layer]'
    const rows=Array.from(document.querySelectorAll<HTMLElement>(selector))
    const start=rows.indexOf(e.currentTarget.parentElement!)
    if(start<0)return
    choose()
    const ids=rows.map(el=>Number(el.dataset.layer))
    sortDrag(e,selector,start,n=>m.desk.order(a.id,m.desk.layers.findIndex(l=>l.id===ids[n])))
  }
  return <div className="track-row media-name" data-type={r.type} aria-current={active} data-layer={clips?r.layers[0]?.id:undefined}>
    {a&&clips&&<span className="track-grip" title={t('ドラッグして重なり順を変えられます。上のトラックほど手前に表示されます。','Drag to reorder tracks. Higher tracks appear in front.')} onPointerDown={move}><Icon name="reorder" size={14}/></span>}
    {a?<Btn icon={r.open?'down':'right'} size={12} tip={r.open?t('キーを折りたたむ','Collapse keys'):t('プロパティとキーを表示','Reveal properties and keys')} onClick={()=>expand(r.layers[0].id)}/>:<i/>}
    <button onClick={choose} title={a?caption(a):label}>
      <Icon name={a?a.text?'title':'layers':'camera'} size={15}/><span className="text">{a?caption(a):label}</span>
    </button>
    {a&&<Btn icon={a.enabled?'visible':'hidden'} size={14}
      tip={caption(a)+(a.enabled?t(' を非表示',' · Hide'):t(' を表示',' · Show'))}
      onClick={()=>{choose();m.desk.edit(a.id,l=>l.enabled=!l.enabled)}}/>}
  </div>
}

export function MediaTools({change,scroll}:{change:(v:Mode)=>void,scroll:(base?:boolean)=>void}){
  const m=useMedia(),d=m.desk,s=d.s,l=m.layer,q=m.shot
  const f=bound(Math.floor(playhead.use()),0,s.end)
  const selected=!!l||!!q,full=d.layers.length>=maxLayers
  const menu=Array.from({length:s.rig.cameras},(_,source)=>({
    label:cameraName(source),checked:s.rig.out===source,disabled:s.rig.out===source,run:()=>{scroll(true);m.place(f,source)}
  }))
  const active=shots(s)
  const next=q&&active.find(item=>item.start>q.start)
  const cam=q?.max?q:next?.max?next:undefined
  const {before,after}=l?neighbor(d.layers,l):{before:undefined,after:undefined}
  const link=before&&(!after||f-l!.start<=l!.end-f)?before:after?l:undefined
  const duration=cam?.frames??link?.join?.frames??0
  const toggleJoin=()=>{
    const value=duration?0:12
    if(cam)m.cut(cam.start,cam.start,Math.min(value,cam.max))
    if(link)d.dissolve(link,value)
  }
  if(s.clips.conflict!=null)return <ClipToolbar s={s} change={change}/>
  return <>
    <div className="tl-group">
      {s.project.active===0?<SequenceInsert s={s} scroll={()=>scroll(true)}/>:<Menu icon="camera" tip={t('現在位置で別のカメラに切り替え','Switch to another camera at playhead')}
        items={[...menu,'',{icon:'plus',label:t('カメラを追加','Add camera'),run:()=>{m.close();return send('rig',{action:'AddCamera'})}}]}>
        {t('カメラ切替','Switch camera')}
      </Menu>}
      <Btn icon="title" tip={t('現在位置にテキストを追加','Add text at playhead')} disabled={full}
        onClick={()=>{scroll();m.insert(true)}}>{t('テキスト','Text')}</Btn>
      <Btn icon="layers" tip={t('現在位置から調整レイヤーを追加','Add adjustment layer at playhead')} disabled={full}
        onClick={()=>{scroll();m.insert(false)}}>{t('調整レイヤー','Adjustment')}</Btn>
      {s.project.active!==0&&<Menu icon="clip" tip={t('モーションクリップを追加','Add motion clip')} items={[
        {label:t('選択キーから作成','Create from selected keys'),disabled:!canMakeClip(s),run:()=>{m.close();return commandClip('create')}},
        {label:t('キー一覧で選択','Select keys in Key List'),run:()=>{m.close();change('list')}},
        {label:t('プリセットから追加','From preset'),run:()=>{m.close();return send('library',{command:{kind:'open'}})}}
      ]}>{t('モーション','Motion')}</Menu>}
    </div>
    {s.project.active===0&&!selected?<SequenceTools s={s}/>:selected||s.clips.index==null||!s.clips.entries.length?<div className="tl-group">
      <Btn icon="split" tip={t('現在位置でテキストまたは調整レイヤーを分割','Split text or adjustment at playhead')}
        disabled={full||!l||f<=l.start||f>l.end} onClick={()=>l&&d.split(l,f)}>{t('分割','Split')}</Btn>
      <Btn icon="dissolve" active={!!duration}
        tip={cam||link?duration?t('ディゾルブを解除してカットに戻す','Restore hard cut'):t('境目にディゾルブを追加','Dissolve at the cut'):
          t('カメラの切り替え位置か、レイヤーを分割した境目を選んでください。','Select a camera cut or a split between layers.')}
        disabled={!cam&&!link} onClick={toggleJoin}>{t('ディゾルブ','Dissolve')}{duration>0?' '+duration+' F':''}</Btn>
      {selected&&<>{divider}
        {l&&<Btn icon="up" tip={t('前面へ（上に移動）','Bring forward')} disabled={d.above<0} onClick={()=>d.order(l.id,d.above)}/>}
        {l&&<Btn icon="down" tip={t('背面へ（下に移動）','Send backward')} disabled={d.below>=d.layers.length} onClick={()=>d.order(l.id,d.below)}/>}
        {l&&<Btn icon="copy" tip={t('複製　Ctrl＋D','Duplicate  Ctrl+D')} disabled={full} onClick={()=>d.copy(l)}/>}
        <Btn icon="delete" tip={q?t('切り替えを削除','Remove cut'):t('レイヤーを削除','Remove layer')}
          disabled={q&&s.rig.cuts[q.start]==null} onClick={()=>l?d.remove(l):q&&m.cut(q.start)}/>
      </>}
    </div>:<>{divider}<ClipToolbar s={s} change={change}/></>}
  </>
}

type Geometry={x:(f:number)=>number,dx:number,w:number}
type Action='move'|'start'|'end'|'fadeIn'|'fadeOut'
type HandleProps=Geometry&{at:number,frames:number,dragTo:(amount:number,width:boolean,last:boolean)=>void,
  cancel:()=>void,select:()=>void,canMix:boolean,hideMix?:boolean}
function Join({at,frames,x,dx,w,dragTo,cancel,select,canMix,hideMix}:HandleProps){
  const center=x(at),width=frames*dx,half=width/2
  if(center+half< -10||center-half>w+10)return null
  function press(e:PE,side:number){
    if(e.button)return
    select()
    let moved=false
    drag(e,(v,last)=>{
      if(!moved&&Math.abs(v.clientX-e.clientX)<2)return
      moved=true
      const delta=(v.clientX-e.clientX)/Math.max(.001,dx)
      dragTo(side?Math.round(Math.max(0,frames+delta*2*side)):Math.round(at+delta),!!side,last)
    },cancel)
  }
  const tip=t('境目を移動','Move cut')+' · '+at+' F'+(canMix?t('　ダブルクリックでディゾルブを切り替え',' · Double-click to toggle dissolve'):'')
  return <div className="join-overlay" style={{left:center}} data-mix={!!frames}>
    {frames>0&&<span className="mix-zone" style={{width,left:-half}}
      title={t('ドラッグでディゾルブの長さを調整','Drag to resize dissolve')+' · '+frames+' F'}
      onPointerDown={e=>press(e,e.clientX<e.currentTarget.getBoundingClientRect().left+half?-1:1)}>
      <svg width="100%" height="100%" viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden>
        <path d="M0 0L100 100M0 100L100 0" vectorEffect="non-scaling-stroke"/>
      </svg>
      {width>=48&&<span>{frames} F</span>}
    </span>}
    <button className="join-cut" title={tip} onPointerDown={e=>press(e,0)}
      onDoubleClick={()=>{if(canMix)dragTo(frames?0:12,true,true)}}
      onKeyDown={e=>{if(e.key==='Enter'&&canMix)dragTo(frames?0:12,true,true)}}/>
    {!hideMix&&canMix&&[-1,1].map(sign=><button key={sign} className="join-trim"
      style={{left:sign*Math.max(6,half)}} title={t('左右にドラッグしてディゾルブの長さを調整','Drag to resize dissolve')+' · '+frames+' F'}
      onPointerDown={e=>press(e,sign)}/>)}
  </div>
}
// Only the portion between both transition handles and inside the viewport
// can carry a label. A short clip still exposes its full name on hover.
function ClipCaption({g,start,end,lead,tail,name}:{g:Geometry,start:number,end:number,lead:number,tail:number,name:string}){
  const left=g.x(start),right=g.x(end+1)
  const offset=Math.max(-left,lead)
  const space=Math.min(right-tail,g.w)-left-offset-4
  if(space<34)return null
  return <span className="media-caption text" style={{marginLeft:offset,maxWidth:space}}>
    {name}{space>175&&<small>{start} – {end} F</small>}
  </span>
}
function Cameras(g:Geometry){
  const m=useMedia(),{s}=m.desk
  const [draft,set]=useState<{cut:number,at:number,width:number}|null>(null)
  const cuts=shots(s)
  return <>{cuts.map((q,i)=>{
    const before=cuts[i-1]
    const start=draft?.cut===q.start?draft.at:q.start
    const end=draft&&draft.cut===q.end+1?draft.at-1:q.end
    const frames=draft?.cut===q.start?draft.width:q.frames
    const left=g.x(start),right=g.x(end+1),name=cameraName(q.source)
    const select=()=>m.camera(q.start)
    const move=(n:number,width:boolean,last:boolean)=>{
      const at=width?q.start:bound(n,before.start+1,q.end)
      const max=q.max?Math.min(at-before.start,q.end-at+1):0
      const length=width?bound(n,0,max):Math.min(q.frames,max)
      if(!last)set({cut:q.start,at,width:length})
      else{
        set(null)
        if(at!==q.start||length!==q.frames)m.cut(q.start,at,width?length:undefined)
      }
    }
    if(left-frames*g.dx/2>g.w+10||right< -10)return null
    return <div className="media-piece" key={q.start}>
      <button className="media-block" style={{left,width:Math.max(2,right-left)}}
        title={name+'　'+start+' – '+end+' F'} aria-pressed={m.shot?.start===q.start}
        onPointerDown={e=>{if(e.button===0){e.stopPropagation();select()}}} onClick={select}
        onDoubleClick={()=>m.desk.seek({frame:start,preview:false})}>
        <ClipCaption g={g} start={start} end={end} name={name} lead={frames*g.dx/2}
          tail={(draft?.cut===end+1?draft.width:cuts[i+1]?.frames??0)*g.dx/2}/>
      </button>
      {i>0&&<Join {...g} at={start} frames={frames} dragTo={move} canMix={!!q.max}
        select={select} cancel={()=>set(null)}/>}
    </div>
  })}</>
}
function LayerBlock({l,group,...g}:Geometry&{l:Layer,group:Layer[]}){
  const m=useMedia(),d=m.desk
  const i=group.indexOf(l),a=group[i-1],b=group[i+1]
  const left=g.x(l.start),right=g.x(l.end+1),width=right-left
  const limit=l.end-l.start,frames=a?joinWidth(a,l):0
  const select=()=>m.pick(l.id)
  const press=(e:PE,k:Action)=>{
    if(e.button!==0)return
    select()
    let moved=false
    drag(e,(p,done)=>{
      if(!moved&&Math.abs(e.clientX-p.clientX)<2)return
      moved=true
      const n=Math.round((p.clientX-e.clientX)/Math.max(.001,g.dx))
      if(k==='move'){
        d.change(ls=>moveGroup(ls,l.id,n,d.s.end,e.altKey),!done,d.stack)
        return
      }
      d.edit(l.id,c=>{
        if(k==='start'||k==='end')trim(c,k,l[k]+n,d.s.end)
        else c[k]=bound(l[k]+(k==='fadeIn'?n:-n),0,limit)
      },!done,d.stack)
    },d.cancel)
  }
  const join=(n:number,widthOnly:boolean,done:boolean)=>{
    if(widthOnly)d.dissolve(a,n,!done,d.stack)
    else d.change(ls=>{
      const j=ls.findIndex(item=>item.id===l.id)
      if(j>0)roll(ls[j-1],ls[j],n)
    },!done,d.stack)
  }
  if(left-frames*g.dx/2>g.w+10||right< -10)return null
  const fi=l.fadeIn*g.dx,fo=l.fadeOut*g.dx
  const title=caption(l)+'　'+l.start+' – '+l.end+' F'+(group.length>1?t('　Alt＋ドラッグで個別に移動',' · Alt+drag to move separately'):'')
  const edit=()=>{
    if(l.text)document.querySelector<HTMLTextAreaElement>('.title-body')?.select()
    else d.seek({frame:l.start,preview:false})
  }
  return <div className="media-piece">
    <div className="media-block" style={{left,width:Math.max(width,3)}} aria-pressed={l.id===m.layer?.id}
      title={title} data-disabled={!l.enabled} role="button" tabIndex={0} onPointerDown={e=>press(e,'move')} onDoubleClick={edit}
      onKeyDown={e=>{if(e.key==='Enter'){select();edit()}}}>
      <ClipCaption g={g} start={l.start} end={l.end} name={caption(l)} lead={Math.max(fi,frames*g.dx/2)}
        tail={Math.max(fo,b?joinWidth(l,b)*g.dx/2:0)}/>
      {(!!fi||!!fo)&&<svg className="media-fades" aria-hidden width="100%" height="100%" viewBox={'0 0 '+width+' 20'} preserveAspectRatio="none">
        {!!fi&&<path d={'M0 20 L'+fi+' 0 H0 Z'} vectorEffect="non-scaling-stroke"/>}
        {!!fo&&<path d={'M'+width+' 20 L'+(width-fo)+' 0 H'+width+' Z'} vectorEffect="non-scaling-stroke"/>}
      </svg>}
      {!a&&<button className="media-edge first" onPointerDown={e=>press(e,'start')} title={t('開始位置を変更','Trim start')}/>}
      {!b&&<button className="media-edge last" onPointerDown={e=>press(e,'end')} title={t('終了位置を変更','Trim end')}/>}
      {!frames&&width>=17&&<button className="fade-grip first" style={{left:bound(fi,4,width-8)}} onPointerDown={e=>press(e,'fadeIn')} title={t('フェードイン','Fade in')+'　'+l.fadeIn+' F'}/>}
      {(!b||!joinWidth(l,b))&&width>=17&&<button className="fade-grip last" style={{right:bound(fo,4,width-8)}} onPointerDown={e=>press(e,'fadeOut')} title={t('フェードアウト','Fade out')+'　'+l.fadeOut+' F'}/>}
    </div>
    {a&&<Join {...g} at={l.start} frames={frames} canMix select={select} cancel={d.cancel} dragTo={join}/>}
  </div>
}
function CameraKeys(g:Geometry){
  const m=useMedia(),d=m.desk,s=d.s,all=shots(s)
  const [draft,set]=useState<{origin:number,at:number}|null>(null)
  return <>{all.map((q,i)=>{
    if(s.rig.cuts[q.start]==null)return null
    const f=draft?.origin===q.start?draft.at:q.start
    const select=()=>{m.camera(q.start);d.seek({frame:q.start,preview:false})}
    const press=(e:PE)=>{
      if(e.button)return
      let moved=false
      m.camera(q.start)
      drag(e,(ev,done)=>{
        if(!moved&&Math.abs(ev.clientX-e.clientX)<2){
          if(done)d.seek({frame:q.start,preview:false})
          return
        }
        moved=true
        const to=bound(q.start+Math.round((ev.clientX-e.clientX)/Math.max(.001,g.dx)),i?all[i-1].start+1:0,q.end)
        if(!done)set({origin:q.start,at:to})
        else{
          set(null)
          if(to!==q.start)m.cut(q.start,to)
          d.seek({frame:to,preview:false})
        }
      },()=>set(null))
    }
    const n=q.frames*g.dx
    return <div key={q.start} className="media-piece">
      {!!n&&<i className="media-key-span cut" style={{left:g.x(f)-n/2,width:n}}/>}
      <button className="media-key" style={{left:g.x(f)}} aria-pressed={m.shot?.start===q.start}
        title={cameraName(q.source)+' · '+f+' F'+(q.frames?' · '+t('ディゾルブ ','Dissolve ')+q.frames+' F':'')}
        onPointerDown={press} onClick={e=>{if(!e.detail)select()}}/>
    </div>
  })}</>
}
export function MediaKeyTools(){
  const m=useMedia(),{desk:d,point,shot,layer}=m
  const c=point&&layer?point.field.access(layer):undefined
  const move=(n:number)=>{
    if(shot){
      if(d.s.rig.cuts[shot.start]!=null)m.cut(shot.start,n)
    }else if(point&&layer&&c){
      d.edit(layer.id,l=>{
        const channel=point.field.access(l)!
        const value=at(channel,point.time)
        channel.keys=channel.keys.filter(([t])=>t!==point.time)
        setValue(channel,n,value,true)
      })
      m.setPicked({...point,time:n})
    }
    d.seek({frame:n,preview:false})
  }
  const previous=shot&&shots(d.s).find(item=>item.end===shot.start-1)
  const removable=!!point||!!shot&&d.s.rig.cuts[shot.start]!=null
  return <div className="tl-group media-key-tools">
    <Icon name={shot?'camera':layer?.text?'title':'layers'} size={16}/>
    <strong className="text">{shot?cameraName(shot.source):layer?caption(layer):''}</strong>
    {point&&<span>{point.field.label}</span>}
    {removable&&<>
      {divider}<span>{t('位置','Frame')}</span>
      <NumberBox v={shot?.start??point!.time} min={layer?.start??(previous?previous.start+1:0)}
        max={layer?.end??shot!.end} label={t('キーの位置','Key frame')} onSet={move}/> F
      {point&&c&&<><span>{t('値','Value')}</span>
        <strong>{Number(at(c,point.time).toFixed(2))}</strong></>}
      {shot&&<><span>{t('ディゾルブ','Dissolve')}</span>
        <NumberBox v={shot.frames} label={t('ディゾルブの長さ','Dissolve duration')} disabled={!shot.max} min={0} max={shot.max}
          onSet={v=>m.cut(shot.start,shot.start,v)}/> F</>}
      <Btn icon="delete" tip={t('選択キーを削除　Delete','Delete key  Delete')} onClick={()=>shot?m.cut(shot.start):m.removeKey()}/>
    </>}
    <Btn icon="close" tip={t('選択を解除　Esc','Deselect  Esc')} onClick={m.close}/>
  </div>
}
function PropertyKeys({lane:r,...g}:Geometry&{lane:Lane}){
  const {desk:d,pick,point,setPicked}=useMedia()
  const field=r.field
  return <>{r.layers.map(l=>{
    const c=field?.access(l),all=field?c?.keys.map(k=>k[0])??[]:markers(l)
    const left=g.x(l.start),right=g.x(l.end+1)
    const press=(e:PE,n:number)=>{
      if(e.button)return
      const prop=field??properties([l]).find(p=>p.access(l)?.keys.some(([time])=>time===n))
      if(!prop)return
      pick(l.id,{field:prop,time:n,id:l.id})
      let moved=false
      drag(e,(p,last)=>{
        if(!moved&&Math.abs(e.clientX-p.clientX)<2){
          if(last)d.seek({frame:n,preview:false})
          return
        }
        moved=true
        const to=bound(n+Math.round((p.clientX-e.clientX)/Math.max(g.dx,.001)),l.start,l.end)
        d.edit(l.id,a=>{
          const v=prop.access(a)!
          const value=at(v,n)
          v.keys=v.keys.filter(([f])=>n!==f)
          setValue(v,to,value,true)
        },!last,d.stack)
        if(last){setPicked({field:prop,time:to,id:l.id});d.seek({frame:to,preview:false})}
      },d.cancel)
    }
    return <div className="media-piece" key={l.id}>
      <i className="media-key-span" style={{left,width:right-left}}/>
      {all.filter(f=>owned(l,f)&&g.x(f)>=-6&&g.x(f)<=g.w+6).map(n=>
        <button className="media-key" key={n} style={{left:g.x(n)}} aria-pressed={point?.id===l.id&&n===point.time&&(!field||field.id===point.field.id)}
          title={(field?.label??caption(l))+'　'+n+' F'+(c?'　'+Number(at(c,n).toFixed(2)):'')}
          onPointerDown={e=>press(e,n)} onClick={e=>{
            if(!e.detail){pick(l.id,field?{id:l.id,field,time:n}:null);d.seek({frame:n,preview:false})}
          }}/>)}
    </div>
  })}</>
}
export function MediaLane({lane:r,top,height,clips,wheel,...g}:Geometry&{lane:Lane,top:number,height:number,clips:boolean,
  wheel:(x:number,y:number,ctrl:boolean,shift:boolean,mx:number)=>void}){
  return <div className="media-lane" style={{top,height}} data-type={r.type}
    onWheel={e=>wheel(e.deltaX,e.deltaY,commandKey(e)||e.altKey,e.shiftKey,e.clientX-e.currentTarget.getBoundingClientRect().left)}>
    {r.type==='sequence'?<SequenceLane {...g}/>:r.type==='camera'?clips?<Cameras {...g}/>:<CameraKeys {...g}/>:r.field||!clips?<PropertyKeys {...g} lane={r}/>:
      r.layers.map(l=><LayerBlock key={l.id} {...g} l={l} group={r.layers}/>)}
  </div>
}
