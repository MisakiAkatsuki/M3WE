export type XY=[number,number]
// The internal name identifies a motion track. Translated labels need not be unique.
export type Joint=[head:XY,name:string,label:string,kind:number,selected:boolean,tip:XY|null,helper:boolean]
export const squared=([x,y]:XY,b:XY)=>(x-b[0])**2+(y-b[1])**2

function distanceToLink([x,y]:XY,[u,v]:XY,p:XY){
  const dx=u-x,dy=v-y,len=dx*dx+dy*dy
  if(len<1)return Infinity
  const f=((p[0]-x)*dx+(p[1]-y)*dy)/len
  if(f<=0||f>=1)return Infinity
  return (p[0]-x-dx*f)**2+(p[1]-y-dy*f)**2
}

// Never let a long link intercept a finger joint. Keep all nearby hits so that
// coincident joints and links can also be chosen by name, regardless of depth.
export function boneHits(joints:Joint[],p:XY){
  const hits:{joint:Joint,rank:number}[]=[]
  for(const joint of joints){
    const [head,,,,,tip]=joint
    const dist=squared(head,p)
    if(dist<=81)hits.push({joint,rank:dist})
    else if(tip){
      const gap=distanceToLink(head,tip,p)
      if(gap<=16)hits.push({joint,rank:100+gap})
    }
  }
  hits.sort((a,b)=>a.rank-b.rank||Number(a.joint[6])-Number(b.joint[6]))
  return hits.map(h=>h.joint)
}

// Combine paths by role to avoid creating several SVG elements per bone.
export function skeletonPaths(joints:Joint[]){
  const groups=Array.from({length:5},()=>({links:'',heads:''}))
  for(const [[x,y],,,kind,selected,tip,helper] of joints){
    const group=groups[selected?4:helper?0:kind===2?2:kind===3?3:1]
    const square=kind===1||kind===2
    const length=tip?Math.hypot(tip[0]-x,tip[1]-y):0
    // Compact finger chains without reducing the hit area.
    const r=selected?4.75:helper?2:square?3.7:Math.max(2,Math.min(3.6,length*.21))
    group.heads+=square?`M${x-r} ${y-r}h${2*r}v${2*r}h${-2*r}Z`
      :`M${x-r} ${y}a${r} ${r} 0 1 0 ${2*r} 0a${r} ${r} 0 1 0 ${-2*r} 0Z`
    if(!tip||length<=r)continue
    const dx=tip[0]-x,dy=tip[1]-y
    const scale=Math.min(r*.78/length,.075)
    const a=dy*scale,b=-dx*scale
    group.links+=`M${x+a} ${y+b}L${tip[0]} ${tip[1]}L${x-a} ${y-b}Z`
  }
  return groups
}
