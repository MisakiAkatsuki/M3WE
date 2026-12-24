import {invoke} from '@tauri-apps/api/core'
import {useLayoutEffect,useRef,useState} from 'react'
import {error,clock} from './store'
import {boundsOverlay,scaleFrame,scaleValue} from './GraphRegion'
import type {Boundary,Stretch,Vertical} from './GraphRegion'

type Series=number[][][]
type Trace={id:string,series:Series}
export function useTrace(s:Workspace,visible:boolean,left:number,right:number,width:number,axes:number[],speed:boolean,prepare=false){
  const [result,finish]=useState<Trace|null>(null)
  const shown=useRef(false)
  const key=(visible||prepare)&&width>=2?JSON.stringify([s.tab,s.target,s.revision,s.version,s.refCurve,s.axis,speed,axes,left,right,width,s.end]):''
  useLayoutEffect(()=>{
    const opening=!shown.current
    shown.current=visible&&!!key
    // Keep just one trace per timeline. Reopening the same plot requires no
    // IPC, even after a round trip through the list or inline graph.
    if(!key||result?.id===key)return
    let active=true
    const request=()=>{
      const action={op:'samples',target:s.target,left,right,width:Math.ceil(width*.72),axes,speed}
      void invoke<Series|null>('perform',{tab:s.tab,action}).then(series=>{
        if(active&&series)finish({id:key,series})
      }).catch(e=>{if(active)error(e)})
    }
    // Start immediately when the graph opens. Coalesce a stream of pan and
    // zoom updates, and never install a reply after its bounds have changed.
    if(!visible){
      if(!window.requestIdleCallback)return
      const idle=requestIdleCallback(()=>{
        if(!clock.get().playing&&document.visibilityState==='visible')request()
      })
      return ()=>{active=false;cancelIdleCallback(idle)}
    }
    if(opening)request()
    const id=opening?null:requestAnimationFrame(request)
    return ()=>{active=false;if(id!==null)cancelAnimationFrame(id)}
  },[key,visible])
  return key===result?.id?result.series:null
}
import type {Workspace,AxisKey} from './store'
import {clamp} from './store'

export type Handle={x:number,y:number,h:0|2,of:number,curve:number[],originX:number,originY:number,scaleX:number,scaleY:number}
export type Hit={f:number,axis:number,x:number,y:number,value:number,base?:boolean}
export type Results={points:Hit[],controls:Handle[],grips?:Boundary[],view?:Vertical,value:(py:number,axis?:number)=>number}
export type Ghost={f:number,stretch?:Stretch,base?:boolean,delta?:number,value?:number,frames?:Set<number>,axis?:number,offset?:number,curve?:number[]}
const lane=(axis:number)=>axis<3?axis:axis<6?3:axis-2
export function curveAtPoint(p:Handle,mx:number,my:number){
  const next=[...p.curve]
  next[p.h]=clamp(Math.round((mx-p.originX)*127/p.scaleX),0,127)
  if(Math.abs(p.scaleY)>.01)next[p.h+1]=clamp(Math.round((my-p.originY)*127/p.scaleY),0,127)
  return next
}
export function drawGraph(ctx:CanvasRenderingContext2D,s:Workspace,axes:number[],speed:boolean,
  color:(name:string)=>string, x:(f:number)=>number, top:number,w:number,h:number, samples:Series|null,ghost:Ghost|undefined,
  region:boolean,normalize:boolean,view:Vertical|null,selection:number[],ruler:HTMLCanvasElement|null):Results{
  const c=ctx
  // Keep frame 0 and the curve handles clear. Both graph views use the
  // same gutter without shifting the timeline or its audio waveform.
  const scaleCtx=ruler?.getContext('2d')
  const gutter=ruler?.clientWidth??0
  if(ruler&&scaleCtx){
    const ratio=devicePixelRatio
    const width=Math.round(gutter*ratio),height=Math.max(0,Math.round((h-top)*ratio))
    if(ruler.width!==width)ruler.width=width
    if(ruler.height!==height)ruler.height=height
    scaleCtx.setTransform(ratio,0,0,ratio,0,0)
    scaleCtx.clearRect(0,0,gutter,h-top)
    scaleCtx.font=c.font
    scaleCtx.textAlign='right'
    scaleCtx.textBaseline='middle'
    scaleCtx.fillStyle=color('soft')
  }
  c.save()
  c.beginPath();c.rect(0,top,w,h-top);c.clip()
  const points:Hit[]=[],controls:Handle[]=[]
  const bands=s.overlay?.spans??[],base=s.overlay?.base??s.graph
  const sets=[base,...bands.map(b=>b.keys)]
  const velocities=new Map<AxisKey,number[]>()
  const limits=axes.map(()=>[Infinity,-Infinity])
  const include=(n:number,i:number)=>{
    if(Number.isFinite(n)){limits[i][0]=Math.min(limits[i][0],n);limits[i][1]=Math.max(limits[i][1],n)}
  }
  if(speed)axes.forEach((_,i)=>include(0,i))
  const series=new Map<AxisKey[],number[][]>()
  sets.forEach((keys,n)=>{
    const trace=samples?.[n]
    if(trace){
      series.set(keys,trace)
      let j=0
      for(const point of trace){
        axes.forEach((_,i)=>include(point[i+1],i))
        if(!speed)continue
        while(j<keys.length&&keys[j].f<point[0])j++
        if(keys[j]?.f===point[0]){
          const v=Array(8).fill(0)
          axes.forEach((a,i)=>{v[a]=point[i+1]})
          velocities.set(keys[j],v)
        }
      }
    }
    if(!speed&&!trace)for(const k of keys)if(x(k.f)>-1&&x(k.f)<w+1)axes.forEach((a,i)=>include(k.v[a],i))
  })
  if(speed&&!samples){c.restore();return {points,controls,value:()=>0}}
  const active=axes.indexOf(s.axis),reference=samples?.[sets.length]
  if(reference)for(const p of reference)include(p[1],active)
  limits.forEach(([lo],i)=>{if(!Number.isFinite(lo))include(s.tick.values[axes[i]]??0,i)})
  const bounds=normalize?[-1,1]:[Math.min(...limits.map(g=>g[0])),Math.max(...limits.map(g=>g[1]))]
  const mid=view?.center??(bounds[0]+bounds[1])/2
  const span=view?.span??Math.max(.2,bounds[1]-bounds[0])*1.3,scale=Math.max(1,h-top-16)/span
  const axisMap=limits.map(([lo,hi])=>normalize?[(hi+lo)/2,Math.max(1e-6,(hi-lo)/2)]:[0,1])
  const y=(v:number)=>(h+top)*.5-(v-mid)*scale
  const level=(v:number,i:number)=>y((v-axisMap[i][0])/axisMap[i][1])
  const value=(py:number,axis=s.axis)=>{
    const [center,unit]=axisMap[axes.indexOf(axis)]??axisMap[active]
    return center+unit*(mid+((h+top)*.5-py)/scale)
  }
  const blue=color('accent'),hot=color('hot')
  const bandStart=(lo:number,hi:number)=>x(lo)-(lo===hi?3:0)
  const bandWidth=(lo:number,hi:number)=>Math.max(6,x(hi)-x(lo))
  for(const b of bands){
    c.fillStyle=blue;c.globalAlpha=.12;c.fillRect(bandStart(b.lo,b.hi),top,bandWidth(b.lo,b.hi),h-top);c.globalAlpha=1
  }
  const density=span/clamp(Math.floor((h-top)/34),2,9)
  const unit=10**Math.floor(Math.log10(density))
  const step=([1,2,2.5,5,10].find(k=>k*unit>=density)??10)*unit
  const first=Math.floor((mid+span/2)/step)
  // Integer tick indices keep zero exact. The count stays bounded even
  // when zoomed in very far on channels with a large absolute offset.
  for(let n=0;n<=10;n++){
    const v=(first-n)*step,py=Math.round(y(v))
    if(py<top+8||py>h-8)continue
    c.fillStyle=color('grid');c.fillRect(0,py,w,1)
    const label=Number(v.toPrecision(9)).toString()
    scaleCtx?.fillText(label,gutter-5,py-top,Math.max(1,gutter-8))
  }
  if(reference?.length){
    c.save();c.lineWidth=1.7;c.strokeStyle=color('text');c.globalAlpha=.7;c.setLineDash([7,4]);c.beginPath()
    for(const p of reference)c.lineTo(x(p[0]),level(p[1],active))
    c.stroke();c.restore()
  }
  const current=axes.filter(i=>i!==s.axis).concat(s.axis)
  for(const axis of current){
    const slot=axes.indexOf(axis)
    const project=(v:number)=>level(v,slot)
    const rgb=color(['x','y','z'][axis%3])
    const paint=(keys:AxisKey[],type:'normal'|'under'|'front',lo:number,hi:number,editingBase:boolean)=>{
      const front=type==='front',under=type==='under'
      const chosen=!under&&(!front||!editingBase)||under&&editingBase
      const col=front?blue:rgb
      const a=type==='normal'?lo:bandStart(lo,hi),b=type==='normal'?hi:a+bandWidth(lo,hi)
      if(a>w||b<0||b<=a)return
      c.save();c.beginPath();c.rect(a,top,b-a,h-top);c.clip()
      c.globalAlpha=under?.48:axis===s.axis?1:.78
      c.lineWidth=(axis===s.axis?1.9:1.1)
      if(under)c.setLineDash([4,4])
      c.strokeStyle=col;c.beginPath()
      const coord=(key:AxisKey)=>{
        const moved=chosen&&ghost?.frames?.has(key.f)
        const v=speed?velocities.get(key)?.[axis]??0:key.v[axis]+(moved&&axis===ghost?.axis?ghost.offset??0:0)
        if(moved&&ghost?.stretch){
          const u=ghost.stretch
          return [x(scaleFrame(u,key.f)),project(axis===ghost.axis?scaleValue(u,v):v)]
        }
        return [x(key.f+(moved?ghost?.delta??0:0)),project(v)]
      }
      const initial=speed?0:s.tick.values[axis]
      const trace=series.get(keys)
      const sampled=!!trace?.length&&!ghost
      if(sampled){
        const channel=axes.indexOf(axis)+1
        trace.forEach((p,i)=>{if(i===0)c.moveTo(x(p[0]),project(p[channel]));else c.lineTo(x(p[0]),project(p[channel]))})
      }else c.moveTo(0,keys.length?coord(keys[0])[1]:project(initial))
      let prevXY:number[]|undefined
      const drawHandles:Handle[]=[]
      for(const key of keys){
        const curve=chosen&&ghost?.curve&&ghost.f===key.f?ghost.curve:key.curves?.[lane(axis)]
        const xy=coord(key)
        if(prevXY&&curve?.length&&!speed){
          const scaleX=xy[0]-prevXY[0],scaleY=xy[1]-prevXY[1],originX=prevXY[0],originY=prevXY[1]
          const handle=(h:0|2):Handle=>({h,of:key.f,curve,originX,originY,scaleX,scaleY,
            x:originX+scaleX*curve[h]/127,y:originY+scaleY*curve[h+1]/127})
          const p=handle(0),q=handle(2)
          if(!sampled)c.bezierCurveTo(p.x,p.y,q.x,q.y,xy[0],xy[1])
          if((!region||selection.length===1)&&chosen&&axis===s.axis&&selection.includes(key.f)&&scaleX>20){
            drawHandles.push(...[p,q].filter(v=>v.x>=a&&v.x<=b))
          }
        }else if(!sampled)c.lineTo(xy[0],xy[1])
        prevXY=xy
      }
      if(!sampled)c.lineTo(w,prevXY?.[1]??project(initial))
      c.stroke()
      c.setLineDash([])
      for(const p of drawHandles){
        c.globalAlpha=1;c.strokeStyle=hot;c.lineWidth=1
        c.beginPath();c.moveTo(p.originX+(p.h?p.scaleX:0),p.originY+(p.h?p.scaleY:0));c.lineTo(p.x,p.y);c.stroke()
        c.beginPath();c.arc(p.x,p.y,3.4,0,2*Math.PI)
        c.fillStyle=color('track');c.fill();c.lineWidth=1.5;c.stroke()
        controls.push(p)
      }
      c.restore()
      for(const k of keys){
        const [px,py]=coord(k)
        if(px<a-.5||px>b+.5||px<-6||px>w+6)continue
        if(!front&&type==='normal'&&bands.some(b=>k.f>=b.lo&&k.f<=b.hi))continue
        const selected=chosen&&selection.includes(k.f)
        if(speed&&!velocities.has(k))continue
        const r=selected?5:4
        c.beginPath();c.moveTo(px,py-r);c.lineTo(px+r,py);c.lineTo(px,py+r);c.lineTo(px-r,py);c.closePath()
        c.globalAlpha=under&&!selected?.6:1
        if(under&&!selected){c.lineWidth=1.2;c.strokeStyle=col;c.stroke()}
        else{c.fillStyle=selected?hot:col;c.fill()}
        c.globalAlpha=1
        if(chosen)points.push({f:k.f,axis,x:px,y:py,value:k.v[axis],base:under?true:front?false:undefined})
      }
    }
    let left=0
    for(const b of bands){
      paint(base,'normal',left,bandStart(b.lo,b.hi),false)
      paint(base,'under',b.lo,b.hi,b.base)
      paint(b.keys,'front',b.lo,b.hi,b.base)
      left=bandStart(b.lo,b.hi)+bandWidth(b.lo,b.hi)
    }
    paint(base,'normal',left,w,false)
  }
  const grips=region?boundsOverlay(c,points,s.axis,selection,speed,top,w,h,hot,color('track')):[]
  c.restore()
  return {points,controls,grips,view:{center:mid,span},value}
}
