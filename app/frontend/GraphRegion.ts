import type {Ghost,Hit} from './GraphCanvas'
import {clamp,t} from './store'

export type Edge='left'|'right'|'top'|'bottom'
export type Boundary={edge:Edge,x:number,y:number,first:number,last:number,lo:number,hi:number}
export type Vertical={center:number,span:number}
export type Stretch={first:number,last:number,lo:number,hi:number,start:number,end:number,by:number,upper:boolean}

export function gripAt(grips:Boundary[]|undefined,mx:number,my:number){
  return grips?.find(g=>Math.abs(g.x-mx)<=6&&Math.abs(g.y-my)<=6)
}
export function horizontal(edge:Edge){return edge==='left'||edge==='right'}
export function gripTitle(edge:Edge){
  return horizontal(edge)?t('時間を伸縮　Ctrlでマーカーに吸着','Stretch time  Ctrl to snap to a marker'):
    t('選んだ軸の値を伸縮','Scale selected values on this axis')
}
export function scaleFrame(s:Stretch,n:number){
  return s.start+Math.round((n-s.first)*(s.end-s.start)/(s.last-s.first))
}
export function scaleValue(s:Stretch,n:number){
  if(!s.by||s.hi<=s.lo)return n
  const pivot=s.upper?s.lo:s.hi
  return n+s.by*(n-pivot)/(s.upper?s.hi-s.lo:s.lo-s.hi)
}
export function deform(g:Boundary,keys:number[],axis:number,delta:number,change:number,limit:number):Ghost{
  const {edge,first,last,lo,hi}=g
  const start=edge==='left'?clamp(first+delta,0,last-1):first
  const end=edge==='right'?clamp(last+delta,first+1,limit):last
  const by=horizontal(edge)?0:change
  return {axis,frames:new Set(keys),f:first,stretch:{first,last,lo,hi,start,end,by,upper:edge==='top'}}
}
export function boundsOverlay(c:CanvasRenderingContext2D,visible:Hit[],axis:number,selected:number[],
  speed:boolean,top:number,width:number,height:number,stroke:string,fill:string):Boundary[]{
  if(selected.length<2)return []
  const keys=new Set(selected)
  const points=visible.filter(p=>p.axis===axis&&keys.has(p.f))
  if(points.length!==selected.length)return []
  let left=Infinity,right=-Infinity,upper=Infinity,lower=-Infinity,lo=Infinity,hi=-Infinity
  for(const p of points){
    left=Math.min(left,p.x);right=Math.max(right,p.x)
    upper=Math.min(upper,p.y);lower=Math.max(lower,p.y)
    lo=Math.min(lo,p.value);hi=Math.max(hi,p.value)
  }
  const x=(left+right)/2,y=(upper+lower)/2
  left-=7;right+=7;upper-=8;lower+=8
  const first=selected[0],last=selected[selected.length-1]
  const grips:Boundary[]=[]
  c.save()
  c.setLineDash([4,3]);c.lineWidth=1;c.strokeStyle=stroke;c.globalAlpha=.82
  c.strokeRect(left,upper,right-left,lower-upper);c.setLineDash([]);c.globalAlpha=1
  function grip(edge:Edge,x:number,y:number){
    if(x<4||x>width-4||y<top+4||y>height-4)return
    c.fillStyle=fill;c.fillRect(x-4,y-4,8,8);c.strokeRect(x-4,y-4,8,8)
    grips.push({edge,x,y,first,last,lo,hi})
  }
  grip('left',left,y);grip('right',right,y)
  if(!speed&&hi-lo>1e-6){grip('top',x,upper);grip('bottom',x,lower)}
  c.restore()
  return grips
}
