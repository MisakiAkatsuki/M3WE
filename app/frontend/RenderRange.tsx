import {useRef} from 'react'
import type {PointerEvent as PE,KeyboardEvent as KE} from 'react'
import {clamp,playhead,t,countLabel} from './store'
import {Btn,NumberBox,Switch} from './widgets'

export type Scope='scene'|'playback'|'custom'
type Edge='start'|'end'|'band'
type Bounds={start:number,end:number}
type Props=Bounds&{
  last:number,still:boolean,scope:Scope,count:number,fps:number,sequence?:boolean,
  setScope:(next:Scope)=>void,change:(next:Bounds)=>void
}
const percent=(n:number,last:number)=>100*n/Math.max(1,last)+'%'

function Band({start,end,last,change,now}:Bounds&Pick<Props,'last'|'change'>&{now:number}){
  const drag=useRef<{pointer:number,x:number,width:number,origin:Bounds,edge:Edge}|null>(null)
  const left=percent(start,last),right=percent(last-end,last)
  const move=(p:Bounds,edge:Edge,d:number)=>{
    if(edge==='start')return change({...p,start:clamp(p.start+d,0,p.end)})
    if(edge==='end')return change({...p,end:clamp(p.end+d,p.start,last)})
    const shift=clamp(d,-p.start,last-p.end)
    change({start:p.start+shift,end:p.end+shift})
  }
  function down(e:PE<HTMLDivElement>){
    if(e.button!==0||drag.current)return
    const {left,width}=e.currentTarget.getBoundingClientRect()
    if(width<=0)return
    const at=clamp(Math.round(last*(e.clientX-left)/width),0,last)
    const hit=(e.target as HTMLElement).closest<HTMLElement>('[data-edge]')?.dataset.edge as Edge|undefined
    const edge=hit??(Math.abs(at-start)<Math.abs(at-end)?'start':'end')
    const origin={start,end}
    if(!hit){
      if(edge==='start')origin.start=Math.min(end,at)
      else origin.end=Math.max(start,at)
      change(origin)
    }
    drag.current={pointer:e.pointerId,x:e.clientX,width,origin,edge}
    e.currentTarget.setPointerCapture(e.pointerId)
  }
  function key(e:KE,edge:Edge){
    if(!['ArrowLeft','ArrowRight','Home','End'].includes(e.key))return
    e.preventDefault();e.stopPropagation()
    const step=e.shiftKey?10:1
    move({start,end},edge,e.key==='Home'?-last:e.key==='End'?last:e.key==='ArrowLeft'?-step:step)
  }
  function handle(edge:'start'|'end'){
    const first=edge==='start',label=first?t('開始フレーム','Start frame'):t('終了フレーム','End frame')
    return <div className="render-handle" role="slider" tabIndex={0} data-edge={edge}
      aria-label={label} title={label} aria-valuemin={first?0:start} aria-valuemax={first?end:last} aria-valuenow={first?start:end}
      style={first?{left}:{right}} onKeyDown={e=>key(e,edge)}/>
  }
  return <div className="render-scale">
    <div className="render-rail" onPointerDown={down} onPointerMove={e=>{
      const p=drag.current
      if(p&&p.pointer===e.pointerId)move(p.origin,p.edge,Math.round((e.clientX-p.x)*last/p.width))
    }} onLostPointerCapture={()=>{drag.current=null}} onPointerCancel={()=>{if(drag.current)change(drag.current.origin)}}>
      {handle('start')}
      <div data-edge="band" className="render-band" tabIndex={0} role="slider"
        aria-label={t('範囲を移動','Move range')} aria-valuemin={0} aria-valuemax={last-end+start} aria-valuenow={start}
        title={t('ドラッグして長さを保ったまま移動','Drag to move without changing duration')}
        style={{left,right}} onKeyDown={e=>key(e,'band')}/>
      {handle('end')}
      <i className="render-now" style={{left:percent(now,last)}}/>
    </div>
    <div className="render-ticks"><span>0 F</span><span>{last} F</span></div>
  </div>
}

export function RenderRange({start,end,last,scope,setScope,still,change,count,fps,sequence}:Props){
  const now=clamp(Math.floor(playhead.use()),0,last)
  const from=(v:number)=>change({start:v,end:Math.max(v,end)})
  const to=(v:number)=>change({start:Math.min(start,v),end:v})
  return <section className="render-group render-range">
    <h3>{still?t('出力フレーム','Output frame'):t('レンダリング範囲','Render range')}
      {!still&&<span>{countLabel(count,'フレーム','frame')}　{(count/fps).toFixed(2)} {t('秒','s')}</span>}
    </h3>
    {!still&&<div className="render-row"><span>{t('範囲','Range')}</span>
      <Switch value={scope} change={v=>setScope(v as Scope)} options={[
        ['scene',sequence?t('シーケンス全体','Full sequence'):t('シーン全体','Entire scene')],['playback',t('再生範囲','Playback range')],['custom',t('カスタム','Custom')]]}/>
    </div>}
    <div className="render-row"><span>{t('フレーム','Frames')}</span>
      <div className="render-twins">
        <label>{!still&&t('開始','Start')}<NumberBox label={still?t('出力フレーム','Output frame'):t('開始フレーム','Start frame')} min={0} max={last} v={start} onSet={from}/> F</label>
        {!still&&<label>{t('終了','End')}<NumberBox label={t('終了フレーム','End frame')} min={0} max={last} v={end} onSet={to}/> F</label>}
      </div>
    </div>
    {!still&&<Band start={start} end={end} last={last} change={change} now={now}/>}
    <div className="render-here"><span>{t('現在位置','Playhead')}　<b>{now} F</b></span><span className="spring"/>
      <Btn tip={t('現在位置を開始フレームに設定','Set start to the playhead')} onClick={()=>from(now)}>
        {still?t('現在位置に合わせる','Use current frame'):t('ここから開始','Start here')}</Btn>
      {!still&&<Btn tip={t('現在位置を終了フレームに設定','Set end to the playhead')} onClick={()=>to(now)}>{t('ここまで出力','End here')}</Btn>}
    </div>
  </section>
}
