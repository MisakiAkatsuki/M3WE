import {useLayoutEffect,useRef} from 'react'
import type {KeyboardEvent,PointerEvent} from 'react'
import {clamp,playhead,t} from './store'
import {composing} from './typing'
import {Btn} from './widgets'
import './time-navigator.css'

// These controls only change the visible time window. The playback range and
// the playhead are both owned by the document.
type WindowProps={
  start:number,end:number,last:number,minSpan:number,
  windowTo:(start:number,end:number)=>void
}

export function TimeZoom({start,end,last,minSpan,windowTo,zoom,shortcuts=false}:WindowProps&{
  zoom:(factor:number)=>void,shortcuts?:boolean
}){
  const span=Math.max(1,end-start)
  const full=span>=last-1e-6
  const max=span<=minSpan+1e-6
  const ratio=Math.max(1,last/span)
  const label=Number(ratio.toFixed(ratio>=100?0:2))+'×'
  // For a long scene, equal thumb travel should produce equal zoom factors.
  const logMax=Math.log(Math.max(last/minSpan,1))
  const position=logMax?Math.round(Math.log(ratio)/logMax*1000):0
  const key=(e:KeyboardEvent<HTMLInputElement>)=>{
    if(composing(e)||e.ctrlKey||e.altKey||e.metaKey)return
    if(e.shiftKey&&e.key==='Home'){
      e.preventDefault();e.stopPropagation();windowTo(0,last);return
    }
    const dir=['ArrowUp','ArrowRight','PageUp'].includes(e.key)?1:
      ['ArrowDown','ArrowLeft','PageDown'].includes(e.key)?-1:0
    if(!dir)return
    e.preventDefault();e.stopPropagation()
    zoom((e.key.startsWith('Page')||e.shiftKey?2:1.2)**-dir)
  }
  const tip=t('時間軸の倍率（全体表示で1倍）','Timeline zoom (1× shows the entire timeline)')
  return <div className="time-zoom" role="group" aria-label={t('時間軸の表示','Timeline zoom')}>
    <Btn icon="minus" tip={t('時間軸を縮小','Zoom out')+(shortcuts?'  −':'')} disabled={full} onClick={()=>zoom(1.4)}/>
    <input type="range" min={0} max={1000} step={1} value={position} disabled={!logMax} aria-label={t('時間軸の倍率','Timeline magnification')}
      aria-valuetext={label} title={tip} onKeyDown={key} onPointerUp={e=>e.currentTarget.blur()}
      onChange={e=>{
        const p=e.currentTarget.valueAsNumber
        if(p===0)windowTo(0,last)
        else zoom((p===1000?minSpan:last/Math.exp(logMax*p/1000))/span)
      }}/>
    <Btn icon="plus" tip={t('時間軸を拡大','Zoom in')+(shortcuts?'  ＋':'')} disabled={max} onClick={()=>zoom(.7)}/>
    <span className="time-factor" title={tip}>{label}</span>
    <Btn icon="fit" tip={t('タイムライン全体を表示  Shift＋Home','Show full timeline  Shift+Home')} onClick={()=>windowTo(0,last)}/>
  </div>
}

type Part='start'|'move'|'end'
type Slide={part:Part,id:number,x:number,width:number,from:number,to:number,original:number}

export function TimeOverview({start,end,last,minSpan,windowTo}:WindowProps){
  const drag=useRef<Slide|null>(null)
  const line=useRef<HTMLSpanElement>(null)
  const limit=Math.max(1,last)
  const span=end-start
  const enabled=last>minSpan
  const movable=enabled&&span<last-1e-6
  const label=t('表示範囲','Visible range')
  const bounds=Math.round(start)+' – '+Math.round(Math.min(last,end))+' F'
  const panTip=movable?t('帯を左右にドラッグして表示範囲を移動できます。ダブルクリックすると全体表示に戻ります。','Drag the bar to scroll through the timeline. Double-click to show the full timeline.'):
    enabled?t('現在はタイムライン全体を表示しています。帯の端を内側にドラッグすると拡大できます。','The entire timeline is visible. Drag either end of the bar inward to zoom in.'):t('全体を表示中','Showing the entire timeline')
  const leftTip=t('表示範囲の開始を調整','Adjust the start of the view')
  const rightTip=t('表示範囲の終了を調整','Adjust the end of the view')
  useLayoutEffect(()=>{
    const update=()=>{if(line.current)line.current.style.left=clamp(playhead.get()/limit,0,1)*100+'%'}
    update()
    return playhead.listen(update)
  },[limit])
  function change(part:Part,from:number,to:number,delta:number){
    if(part==='start')windowTo(clamp(from+delta,0,to-minSpan),to)
    else if(part==='end')windowTo(from,clamp(to+delta,from+minSpan,limit))
    else{
      const left=clamp(from+delta,0,limit-(to-from))
      windowTo(left,left+(to-from))
    }
  }
  function down(e:PointerEvent<HTMLDivElement>){
    if(!enabled||e.button!==0||drag.current)return
    const root=e.currentTarget,rect=root.getBoundingClientRect()
    if(!rect.width)return
    const target=(e.target as HTMLElement).closest<HTMLElement>('[data-part]')
    const part=(target?.dataset.part??'move') as Part
    if(part==='move'&&!movable)return
    e.preventDefault()
    const x=e.clientX
    const from=target?start:clamp((x-rect.left)/rect.width*limit-span/2,0,limit-span)
    drag.current={part,id:e.pointerId,x,width:rect.width,from,to:from+span,original:start}
    root.dataset.drag=part
    root.setPointerCapture(e.pointerId)
    const active=target??root.querySelector<HTMLElement>('[data-part="move"]')
    active?.focus({preventScroll:true})
    if(!target)windowTo(from,from+span)
  }
  function move(e:PointerEvent<HTMLDivElement>){
    const m=drag.current
    if(m?.id===e.pointerId)change(m.part,m.from,m.to,(e.clientX-m.x)*limit/m.width)
  }
  function finish(root:HTMLDivElement,cancel:boolean){
    const m=drag.current
    if(!m)return
    drag.current=null
    delete root.dataset.drag
    if(root.hasPointerCapture(m.id))root.releasePointerCapture(m.id)
    // Keep keyboard focus for Tab navigation, but don't capture timeline
    // shortcuts after the pointer gesture has ended.
    const focused=document.activeElement
    if(focused instanceof HTMLElement&&root.contains(focused))focused.blur()
    if(cancel)windowTo(m.original,m.original+(m.to-m.from))
  }
  function key(e:KeyboardEvent<HTMLDivElement>){
    if(composing(e)||e.altKey||e.ctrlKey||e.metaKey)return
    if(e.key==='Escape'&&drag.current){
      e.preventDefault();e.stopPropagation();finish(e.currentTarget,true);return
    }
    const part=(e.target as HTMLElement).dataset.part as Part
    if(!enabled||!part)return
    if(e.shiftKey&&e.key==='Home'){
      e.preventDefault();e.stopPropagation()
      if(drag.current)finish(e.currentTarget,false)
      windowTo(0,last);return
    }
    const step=e.shiftKey?10:1
    const delta:Record<string,number>={ArrowLeft:-step,ArrowDown:-step,ArrowRight:step,ArrowUp:step,
      Home:-limit,End:limit,PageDown:-Math.max(1,span*.8),PageUp:Math.max(1,span*.8)}
    if(!Object.hasOwn(delta,e.key))return
    e.preventDefault();e.stopPropagation()
    change(part,start,end,delta[e.key])
  }
  function handle(part:Part,tip:string,min:number,max:number,value:number){
    const active=part==='move'?movable:enabled
    return <span role="slider" data-part={part} tabIndex={active?0:-1} title={tip} aria-label={tip}
      aria-disabled={!active} aria-valuenow={Math.round(value)} aria-valuemin={Math.round(min)}
      aria-valuemax={Math.round(Math.max(min,max))} aria-valuetext={part==='move'?bounds:Math.round(value)+' F'}/>
  }
  return <div className="time-overview" role="group" aria-label={label}>
    <div className="time-extent" title={label+'  '+bounds}><span>{label}</span><span>{bounds}</span></div>
    <div className="time-rail" title={movable?t('クリックした位置を中央に表示','Click to center the view here'):panTip} data-movable={movable}
      onPointerDown={down} onPointerMove={move} onKeyDown={key}
      onPointerUp={e=>{if(drag.current?.id===e.pointerId){move(e);finish(e.currentTarget,false)}}}
      onPointerCancel={e=>{if(drag.current?.id===e.pointerId)finish(e.currentTarget,true)}}
      onLostPointerCapture={e=>{if(drag.current?.id===e.pointerId)finish(e.currentTarget,true)}}
      onDoubleClick={e=>{if(e.button===0)windowTo(0,last)}}>
      <div className="time-view" style={{left:start/limit*100+'%',right:(1-end/limit)*100+'%'}}>
        {handle('start',leftTip,0,end-minSpan,start)}
        {handle('move',panTip,0,last-span,start)}
        {handle('end',rightTip,Math.min(start+minSpan,last),last,Math.min(last,end))}
      </div>
      <span className="time-locator" ref={line} aria-hidden/>
    </div>
  </div>
}
