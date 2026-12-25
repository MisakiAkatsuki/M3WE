import {commandKey} from './platform'
import {useEffect,useRef,useState} from 'react'
import {EdgeGrip} from './Dock'
import {Btn,CommandStrip,Icon,Popup,divider,useBounds} from './widgets'
import type {MenuItem} from './widgets'
import {clock,navigation,playhead,t} from './store'
import {ALL,MISSING,bound,colors,markers,modes,moveKey,moveGroup,trim} from './compositeModel'
import type {Layer} from './compositeModel'
import {maxLayers} from './compositeModel'
import {drag,sortDrag} from './compositeEditor'
import type {Desk} from './compositeEditor'
import {ReturnToPlayhead} from './TimeWindow'
import {TimeOverview,TimeZoom} from './TimeNavigator'

type Row={desk:Desk,l:Layer}
export function BlendMenu({desk:d,l}:Row){
  const [anchor,set]=useState<HTMLButtonElement|null>(null)
  const rect=anchor?.getBoundingClientRect()
  const close=()=>{set(null);d.blendPreview(l)}
  const items:MenuItem[]=[]
  for(const [key,name] of Object.entries(modes)){
    if(['multiply','screen','overlay','diff'].includes(key))items.push('')
    items.push({label:t(...name),checked:l.mode===key,preview:()=>d.blendPreview(l,key),run:()=>{
      if(key!==l.mode)d.edit(l.id,x=>x.mode=key)
    }})
  }
  return <>
    <Btn className="comp-blend" tip={t('描画モード　ポインターを重ねて確認','Blend mode · Hover to preview')}
      aria-haspopup="menu" aria-expanded={!!anchor}
      onKeyDown={e=>{
        if(!anchor&&(e.key==='ArrowDown'||e.key==='ArrowUp')&&!commandKey(e)&&!e.altKey&&!e.shiftKey){
          e.preventDefault();d.select(l.id);set(e.currentTarget)
        }
      }} onClick={e=>{
        if(anchor)close()
        else{d.select(l.id);set(e.currentTarget)}
      }}>
      <span className="text">{t(...modes[l.mode])}</span><Icon name="down" size={11}/>
    </Btn>
    {anchor&&rect&&<Popup items={items} close={close} resetPreview={()=>d.blendPreview(l)} anchor={anchor} x={rect.left} y={rect.bottom+2}/>}
  </>
}
export function Eye({on,change}:{on:boolean,change:()=>void}){
  return <Btn icon={on?'visible':'hidden'} size={16} tip={on?t('無効にする','Disable'):t('有効にする','Enable')} onClick={change}/>
}
export function Handle({label,down}:{label:string,down:(e:React.PointerEvent)=>void}){
  return <span className="comp-grip" title={label} onPointerDown={down}>
    <Icon name="reorder" size={14}/>
  </span>
}
function Rename({desk:d,l}:Row){
  const done=useRef(false)
  const finish=(x:string)=>{
    if(done.current)return
    done.current=true
    const name=x.trim()
    if(name&&name!==l.name)d.edit(l.id,r=>r.name=name)
    d.rename(0)
  }
  return <input className="comp-title" aria-label={t('レイヤー名','Layer name')} defaultValue={l.name} autoFocus maxLength={96}
    onFocus={e=>e.currentTarget.select()} onPointerDown={e=>e.stopPropagation()} onBlur={e=>finish(e.target.value)}
    onKeyDown={e=>{
      if(e.nativeEvent.isComposing)return
      if(e.key==='Enter'||e.key==='Escape'){e.preventDefault();finish(e.key==='Escape'?'':e.currentTarget.value)}
    }}/>
}
export function LayerName({desk:d,l,rename=false}:Row&{rename?:boolean}){
  const editing=d.renaming===(rename?-l.id:l.id)
  return editing?<Rename desk={d} l={l}/>:<span className="text comp-name" title={l.name+t('　ダブルクリックで名前を変更',' · Double-click to rename')}
    onDoubleClick={()=>d.rename(rename?-l.id:l.id)}>{l.name}</span>
}
// Leave the rows and the inspector in place while the playhead crosses a cut.
function LayerCue({desk:d}:{desk:Desk}){
  const l=d.current
  const frame=playhead.use()
  if(!l)return null
  let label:string,action:React.ReactNode
  if(l.target===MISSING){
    label=t('適用先を選び直してください','Choose a new target')
  }else if(!l.enabled){
    label=t('レイヤーは非表示です','Layer hidden')
    action=<Btn tip={t('選択レイヤーを表示','Show selected layer')} onClick={()=>d.edit(l.id,x=>x.enabled=true)}>{t('表示','Show')}</Btn>
  }else if(l.start>d.s.end){
    label=t('このレイヤーはシーンの最終フレームより後に始まります。','This layer starts after the last frame of the scene.')
  }else if(frame<l.start||frame>=l.end+1){
    const nearest=frame<l.start?l.start:l.end
    label=t('適用区間外','Outside layer range')
    action=<Btn icon={nearest>frame?'right':'left'} tip={t('区間内の最も近いフレームへ移動','Go to the nearest active frame')}
      onClick={()=>void d.seek({frame:nearest,preview:false})}>{nearest}{t(' F へ移動',' F')}</Btn>
  }else return null
  return <>{divider}<span className="comp-caption">{label}</span>{action}</>
}
function Cursor({start,span}:{start:number,span:number}){
  const n=playhead.use()
  if(n<start||n>=start+span)return null
  return <div className="comp-pointer" style={{left:((n-start+.5)/span*100)+'%'}}/>
}
const minimumFrames=8
const windowAt=(center:number,span:number,end:number)=>{
  span=bound(Math.round(span),Math.min(minimumFrames,end+1),end+1)
  return {start:bound(Math.round(center-(span-1)/2),0,end+1-span),span}
}
export function Layers({desk:d}:{desk:Desk}){
  const {layers,current:l,s}=d
  const index=l?layers.indexOf(l):-1
  const [win,setWin]=useState(()=>windowAt(s.tick.at,90,s.end))
  const {start,span}=windowAt(win.start+(win.span-1)/2,win.span,s.end)
  const [ruler,{w}]=useBounds<HTMLDivElement>()
  const rows=useRef<HTMLDivElement>(null)
  const [scrollbar,setScrollbar]=useState(0)
  const [rowRef,size]=useBounds<HTMLDivElement>()
  useEffect(()=>{
    const el=rows.current!
    setScrollbar(el.offsetWidth-el.clientWidth)
  },[size,layers.length])
  useEffect(()=>{
    rows.current?.querySelector('[aria-selected=true]')?.scrollIntoView({block:'nearest'})
  },[l?.id,index])
  useEffect(()=>{
    const follow=()=>{
      const n=playhead.get()
      if(n<start||n>=start+span)setWin(windowAt(n,span,s.end))
    }
    if(clock.get().playing)follow()
    return playhead.listen(follow)
  },[s.end,s.tick.at,start,span])
  const last=start+span-1
  const timeView={start,end:last,last:s.end,minSpan:minimumFrames-1,
    windowTo:(from:number,to:number)=>setWin(windowAt((from+to)/2,to-from+1,s.end))}
  // The detached timeline keeps its own view. Only fit the active layer sheet.
  useEffect(()=>navigation.listen(()=>{
    if(navigation.get()?.action==='compositeAll')timeView.windowTo(0,s.end)
  }),[s.end])
  const pct=(frame:number)=>(100*(frame-start)/span)+'%'
  const zoom=(factor:number,ratio=.5)=>{
    const width=bound(Math.round((span-1)*factor)+1,Math.min(minimumFrames,s.end+1),s.end+1)
    setWin(windowAt(start+ratio*span+(.5-ratio)*width-.5,width,s.end))
  }
  const markStep=[1,2,5,10,20,30,50,100,200,300,500,1000,2000,5000,10000,20000,50000,100000,200000,500000].find(n=>n*w/span>=64)??500000
  const ticks:number[]=[]
  for(let i=Math.ceil(start/markStep)*markStep;i<=last;i+=markStep)ticks.push(i)
  const toFrame=(x:number,r:DOMRect)=>bound(start+Math.floor((x-r.x)/r.width*span),start,last)
  const scrub=(e:React.PointerEvent)=>{
    if(e.button!==0)return
    const r=e.currentTarget.getBoundingClientRect()
    const at=(x:number,preview:boolean)=>void d.seek({frame:toFrame(x,r),preview})
    at(e.clientX,true)
    drag(e,(ev,end)=>at(ev.clientX,!end),()=>void d.seek({frame:s.tick.at,preview:false}))
  }
  function gesture(e:React.PointerEvent,row:Layer,action:'start'|'end'|'move'|number){
    if(e.button!==0){e.stopPropagation();return}
    const r=ruler.current!.getBoundingClientRect()
    const x=e.clientX
    d.select(row.id)
    let moved=false
    drag(e,(v,final)=>{
      const delta=Math.round((v.clientX-x)*span/r.width)
      if(!moved&&delta===0){
        if(final&&typeof action==='number')void d.seek({frame:action,preview:false})
        return
      }
      moved=true
      if(action==='move'){
        d.change(ls=>moveGroup(ls,row.id,delta,s.end,e.altKey),!final,d.stack)
        return
      }
      let keyTime:number|undefined
      d.edit(row.id,c=>{
        if(typeof action==='number')keyTime=moveKey(c,action,bound(action+delta,c.start,Math.min(c.end,s.end)))
        else trim(c,action,c[action]+delta,s.end)
      },!final,d.stack)
      if(final&&keyTime!=null)void d.seek({frame:keyTime,preview:false})
    },d.cancel)
  }
  const rowStyle={'--major':(markStep/span*100)+'%','--offset':pct((ticks[0]??start)+.5)} as React.CSSProperties
  const wheel=(e:React.WheelEvent)=>{
    if(!ruler.current)return
    const r=ruler.current.getBoundingClientRect()
    if(e.clientX<r.left)return
    if(commandKey(e)||e.altKey)zoom(e.deltaY>0?1.25:.8,bound((e.clientX-r.left)/r.width,0,1))
    else if(e.shiftKey||Math.abs(e.deltaX)>0||layers.length<5){
      const dx=e.deltaX||e.deltaY
      setWin(windowAt(start+(span-1)/2+Math.sign(dx)*Math.max(1,span*.1),span,s.end))
    }
  }
  return <section className="comp-layers" style={rowStyle} onWheel={wheel}>
    <CommandStrip className="comp-layers-bar" grip={<EdgeGrip panel="layers"/>}
      trailing={<TimeZoom {...timeView} zoom={factor=>{
        const at=playhead.get()
        zoom(factor,at<start||at>last ? .5 : (at-start+.5)/span)
      }}/>}>
      <strong>{t('レイヤー','Layers')}</strong>{divider}
      <Btn icon="title" tip={t('テキストを追加','Add text')} onClick={d.addTitle} disabled={layers.length>=maxLayers}><span>{t('テキスト','Text')}</span></Btn>
      <Btn icon="layers" tip={t('調整レイヤーを追加','Add adjustment layer')} onClick={d.add} disabled={layers.length>=maxLayers}><span>{t('調整レイヤー','Adjustment layer')}</span></Btn>
      <Btn icon="up" tip={t('前面へ（上に移動）','Bring forward')} disabled={d.above<0} onClick={()=>d.order(l.id,d.above)}/>
      <Btn icon="down" tip={t('背面へ（下に移動）','Send backward')} disabled={d.below>=layers.length} onClick={()=>d.order(l.id,d.below)}/>
      <Btn icon="copy" tip={t('レイヤーを複製','Duplicate layer')} disabled={!l||layers.length>=maxLayers} onClick={()=>d.copy(l)}/>
      <Btn icon="delete" tip={t('レイヤーを削除','Delete layer')} disabled={!l} onClick={()=>d.remove(l)}/>
      <LayerCue desk={d}/>
    </CommandStrip>
    <TimeOverview {...timeView}/>
    <div ref={rowRef} className="comp-sheet">
      <div className="comp-row comp-ruler" style={{paddingRight:scrollbar}}>
        <div className="comp-column"><span>{t('名前','Name')}</span><span>{t('適用先','Target')}</span><span>{t('描画モード','Blend mode')}</span></div>
        <div ref={ruler} className="comp-scale" onPointerDown={scrub} title={t('ドラッグで時間移動　Alt＋ホイールで拡大・縮小','Drag to scrub · Alt+wheel to zoom')}>
          {ticks.map(x=><span key={x} style={{left:pct(x+.5)}}>{x}</span>)}
          <ReturnToPlayhead start={start} end={last+.99} center={at=>setWin(windowAt(at,span,s.end))}/>
        </div>
      </div>
      <div ref={rows} className="comp-scroll" role="listbox" aria-label={t('レイヤー','Layers')}>
        {layers.map((row,i)=>{
          const active=l===row
          const off=row.end<start||row.start>last
          const target=row.text?t('テキスト','Text'):row.target===ALL?t('全体','All'):d.targets.find(([id])=>id===row.target)?.[1]??t('未指定','Missing')
          return <div key={row.id} className="comp-row comp-layer" role="option" tabIndex={0} aria-selected={active} data-enabled={row.enabled}
            onFocus={()=>{if(!active)d.select(row.id)}} onPointerDown={()=>{if(!active)d.select(row.id)}} onKeyDown={e=>{
              if(e.target!==e.currentTarget)return
              if(e.key==='F2'){d.rename(row.id);e.preventDefault()}
              if(e.key==='Delete'){d.remove(row);e.preventDefault()}
            }} style={{'--ink':colors[row.color]} as React.CSSProperties}>
            <div className="comp-row-info">
              <Handle label={t('ドラッグして順序を変更','Drag to reorder')} down={e=>{d.select(row.id);sortDrag(e,'.comp-layer',i,n=>d.order(row.id,n))}}/>
              <Eye on={row.enabled} change={()=>d.edit(row.id,x=>x.enabled=!x.enabled)}/>
              <i className="comp-color"/><LayerName desk={d} l={row}/>
              <span className="comp-target text" title={t('適用先　','Target · ')+target} data-missing={row.target===MISSING}>{target}</span>
              <BlendMenu desk={d} l={row}/>
            </div>
            <div className="comp-lane" onPointerDown={scrub}>
              {off?<Btn className={'comp-offscreen '+(row.end<start?'left':'right')} icon={row.end<start?'left':'right'} tip={t('レイヤーの区間を表示','Show layer span')}
                onPointerDown={e=>e.stopPropagation()} onClick={()=>setWin(windowAt((row.start+row.end)/2,Math.max(span,row.end-row.start+1),s.end))}/>:
              <div className="comp-band" style={{left:pct(Math.max(row.start,start)),right:(100*(last-Math.min(last,row.end))/span)+'%'}}
                data-first={row.start>=start} data-last={row.end<=last}
                title={row.start+' – '+row.end+' F　'+t('ドラッグで連結した区間とキーを移動、Alt＋ドラッグで個別に移動','Drag to move linked clips and keys · Alt+drag to move separately')}
                onPointerDown={e=>gesture(e,row,'move')}>
                {row.start>=start&&<span className="trim left" title={t('開始を変更','Trim start')} onPointerDown={e=>gesture(e,row,'start')}/>}
                {row.end<=last&&<span className="trim right" title={t('終了を変更','Trim end')} onPointerDown={e=>gesture(e,row,'end')}/>}
              </div>}
              {markers(row).filter(n=>n>=start&&n<=last&&n>=row.start&&n<=row.end).map(n=>
                <button className="comp-dot" key={n} style={{left:pct(n+.5)}} title={n+' F　'+t('クリックで時間移動、ドラッグで同じ時刻のキーを移動','Click to seek, drag to move coincident keys')}
                  onPointerDown={e=>gesture(e,row,n)} onClick={e=>{if(!e.detail)void d.seek({frame:n,preview:false})}}/>)}
            </div>
          </div>
        })}
        <div className="comp-row comp-original">
          <div><Icon name="lock" size={14}/>{t('元の映像','Original image')}</div>
          <div className="comp-lane" onPointerDown={scrub}><i/></div>
        </div>
      </div>
      <div className="comp-cursor-layer" style={{right:scrollbar}}><Cursor start={start} span={span}/></div>
    </div>
  </section>
}
