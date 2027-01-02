import {useLayoutEffect,useRef} from 'react'
import {clock,send,t,type ViewDirection,type Workspace} from './store'
import {Btn} from './widgets'
import './view-axes.css'

export const viewDirections=(tab:string)=>
  [t('正面','Front'),t('背面','Back'),t('左面','Left'),t('右面','Right'),t('上面','Top'),t('下面','Bottom')]
    .map((label,side)=>({label,run:()=>send('view',{side},tab)}))

export function WorkLabel({s}:{s:Workspace}){
  const tick=clock.use()
  return <>{tick.tab===s.tab?tick.workLabel??s.lens:s.lens}</>
}

// The side names follow MMD. A camera on +X sees the model's left side.
const sides=[[2,3],[4,5],[1,0]]
const radius=30, diameter=24, size=88
type Tip={axis:number,sign:number,x:number,y:number,depth:number,side:number,flip:boolean}

function tips(basis:ViewDirection[]){
  const points:Tip[]=[]
  basis.forEach(([x,y,z],axis)=>{
    const length=Math.hypot(x,y)
    // Looking directly down an axis puts its ends at the same pixel.
    // The visible end names the current side. Press it to see the reverse.
    if(length<1e-6){
      points.push({axis,sign:z>0?1:-1,x:0,y:0,depth:1,side:sides[axis][z>0?1:0],flip:true})
      return
    }
    const r=Math.max(radius,diameter/2/length)
    for(const sign of [1,-1]){
      points.push({axis,sign,x:x*r*sign,y:y*r*sign,depth:z*sign,side:sides[axis][sign>0?0:1],flip:false})
    }
  })
  // At a diagonal two different axes can also project onto one another.
  // Separate just the labels, leaving the camera's projected lines intact.
  for(const a of points)for(const b of points){
    if(a.axis>=b.axis)continue
    const dx=a.x-b.x,dy=a.y-b.y,d=Math.hypot(dx,dy)
    if(d>=diameter)continue
    const delta=(diameter-d)/2
    const u=d<1e-5?a.x/Math.hypot(a.x,a.y):dx/d
    const v=d<1e-5?a.y/Math.hypot(a.x,a.y):dy/d
    a.x+=delta*u;a.y+=delta*v
    b.x-=delta*u;b.y-=delta*v
  }
  return points
}

type Box=[number,number,number,number]
function position(el:HTMLDivElement,width:number,height:number,monitor:Box|null){
  const stage=el.parentElement!
  const origin=stage.getBoundingClientRect()
  const blocks:Box[]=monitor?[monitor]:[]
  for(const bar of stage.querySelectorAll('.edit-bar, .view-tools, .stage-info')){
    const r=bar.getBoundingClientRect()
    blocks.push([r.left-origin.left,r.top-origin.top,r.width,r.height])
  }
  // Stay near the lower right, moving above or beside the floating monitor
  // and status label when they occupy that corner.
  const gap=6
  const xs=[Math.max(0,width-size-gap),...blocks.map(([x])=>x-size-gap)]
  const ys=[Math.max(0,height-size-gap),...blocks.map(([,y])=>y-size-gap),...blocks.map(([,y,,h])=>y+h+gap)]
  let best=Infinity,left=xs[0],top=ys[0]
  for(const x of xs)for(const y of ys){
    if(x<0||y<0||y+size>height)continue
    const overlap=blocks.reduce((sum,[l,t,w,h])=>sum+
      Math.max(0,Math.min(x+size,l+w)-Math.max(x,l))*Math.max(0,Math.min(y+size,t+h)-Math.max(y,t)),0)
    const cost=overlap*(width+height)+Math.hypot(xs[0]-x,ys[0]-y)
    if(cost<best){best=cost;left=x;top=y}
  }
  el.style.left=Math.max(0,left)+'px'
  el.style.top=top+'px'
}

export function ViewAxes({s,width,height,monitor}:{s:Workspace,width:number,height:number,monitor:Box|null}){
  const ref=useRef<HTMLDivElement>(null)
  const tick=clock.use()
  const basis=tick.tab===s.tab?tick.workAxes:s.tick.workAxes
  useLayoutEffect(()=>{
    if(ref.current)position(ref.current,width,height,monitor)
  },[s,width,height,monitor,!!basis,tick.playing])
  if(!basis)return null
  const choices=viewDirections(s.tab)
  const ends=tips(basis)
  return <div className="view-axes" ref={ref} style={{width:size,height:size}} role="group" aria-label={t('操作ビューの視点','Work view orientation')}>
    <svg viewBox={`${-size/2} ${-size/2} ${size} ${size}`} aria-hidden="true">
      {ends.map(({axis,sign})=>{
        const [x,y]=basis[axis]
        const end={x2:radius*x*sign,y2:radius*y*sign}
        return <g key={axis+':'+sign} className={'axis-'+axis} data-negative={sign<0}>
          <line {...end} className="axis-underlay"/>
          <line {...end}/>
        </g>
      })}
      <circle r="2" fill="var(--text)" stroke="var(--panel)"/>
    </svg>
    {ends.map(({axis,sign,x,y,depth,side,flip})=>{
      const name=(sign<0?'−':'')+'XYZ'[axis]
      const label=choices[side].label
      const tip=flip?t(label+'に反転','Flip to '+label):t(label+'から見る','View from '+label)
      return <Btn key={axis+':'+sign} className={'axis-'+axis} data-side={side} data-negative={sign<0}
        data-flip={flip} data-front={depth>0} tip={name+' · '+tip} onClick={choices[side].run}
        style={{left:(50+x*100/size)+'%',top:(50+y*100/size)+'%'}}><span>{name}</span></Btn>
    })}
  </div>
}
