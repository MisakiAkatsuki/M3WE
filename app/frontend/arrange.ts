// Geometry is shared by the real workspace, drop previews and saved thumbnails.
// A leaf is a slot in Layout.order, so swaps never invalidate the split tree.
import type {Layout,Panel} from './Dock'

export type Axis='x'|'y'
export type Tree=number|[Axis,number,Tree,Tree]
export type Box={left:number,top:number,width:number,height:number}
export type Edge='left'|'right'|'top'|'bottom'
export type Cut={path:string,axis:Axis,box:Box,first:number,total:number,limit:[number,number]}
export type Geometry={cells:Map<Panel,Box>,cuts:Cut[]}
const gap=4
const clamp=(v:number,min:number,max:number)=>Math.max(min,Math.min(max,v))
const fraction=(p:number,length:number)=>clamp(Math.round(p*10000/Math.max(1,length)),1,9999)

export function treeOf(l:Layout,width:number,height:number):Tree{
  if(l.tree!=null)return l.tree
  const [a,b,base]=l.sizes
  const right:Tree=['x',10000-fraction(b,width-a-2*gap),1,2]
  const down=fraction(base,height-gap)
  if(l.tallSides)return ['x',fraction(a,width-gap),0,['x',right[1],['y',10000-down,1,3],2]]
  return ['y',10000-down,['x',fraction(a,width-gap),0,right],3]
}

type Dim={width:number,height:number}
function minimum(l:Layout,node:Tree,library:boolean):Dim|null{
  if(typeof node==='number'){
    const p=l.order[node]
    if(l.detached.includes(p))return null
    return {width:p==='view'?400:p==='timeline'?458:p==='scene'?188:library?348:232,
      height:p==='view'?225:p==='timeline'?168:p==='scene'?130:145}
  }
  const a=minimum(l,node[2],library),b=minimum(l,node[3],library)
  if(!a||!b)return a??b
  return node[0]==='x'?{width:a.width+gap+b.width,height:Math.max(a.height,b.height)}:
    {width:Math.max(a.width,b.width),height:a.height+gap+b.height}
}
export function geometry(l:Layout,width:number,height:number,library=false):Geometry{
  const cells=new Map<Panel,Box>(),cuts:Cut[]=[]
  const root=treeOf(l,width,height)
  function place(node:Tree,box:Box,path:string){
    if(typeof node==='number'){
      if(!l.detached.includes(l.order[node]))cells.set(l.order[node],box)
      return
    }
    const [axis,share,a,b]=node
    const minA=minimum(l,a,library),minB=minimum(l,b,library)
    if(!minA){if(minB)place(b,box,path+'1');return}
    if(!minB){place(a,box,path+'0');return}
    const isX=axis==='x',dim=isX?'width':'height',origin=isX?'left':'top'
    const total=Math.max(0,box[dim]-gap),need=minA[dim]+minB[dim]
    const lo=need>total?Math.round(total*minA[dim]/need):minA[dim]
    const hi=need>total?lo:total-minB[dim]
    const first=clamp(Math.round(total*share/10000),lo,hi)
    place(a,{...box,[dim]:first},path+'0')
    cuts.push({path,axis,box:{...box,[dim]:gap,[origin]:box[origin]+first},first,total,limit:[lo,hi]})
    place(b,{...box,[dim]:total-first,[origin]:box[origin]+first+gap},path+'1')
  }
  if(width>0&&height>0)place(root,{left:0,top:0,width,height},'')
  return {cells,cuts}
}
export function resize(tree:Tree,cut:Cut,px:number):Tree{
  const step=(n:Tree,i:number):Tree=>{
    if(typeof n==='number')return n
    const [axis,value,a,b]=n
    if(i===cut.path.length)return [axis,fraction(clamp(px,...cut.limit),cut.total),a,b]
    return cut.path[i]==='0'?[axis,value,step(a,i+1),b]:[axis,value,a,step(b,i+1)]
  }
  return step(tree,0)
}
function exclude(tree:Tree,slot:number):Tree|null{
  if(typeof tree==='number')return tree===slot?null:tree
  const [axis,share,a,b]=tree
  const first=exclude(a,slot),last=exclude(b,slot)
  if(first==null)return last
  return last==null?first:[axis,share,first,last]
}
export function arrange(l:Layout,w:number,h:number,panel:Panel,target:Panel|null,edge:Edge):Tree{
  const source=l.order.indexOf(panel)
  const keep=exclude(treeOf(l,w,h),source)!
  const axis=edge==='left'||edge==='right'?'x':'y'
  const before=edge==='left'||edge==='top'
  const size=panel==='view'?6400:panel==='timeline'&&axis==='x'?4500:3200
  const join=(other:Tree):Tree=>before?[axis,size,source,other]:[axis,10000-size,other,source]
  const add=(n:Tree):Tree=>{
    if(typeof n==='number')return l.order[n]===target?join(n):n
    return [n[0],n[1],add(n[2]),add(n[3])]
  }
  return target==null?join(keep):add(keep)
}

export function edgeAt(rect:DOMRect,x:number,y:number,outer=false):Edge|null{
  if(x<rect.left||x>rect.right||y<rect.top||y>rect.bottom)return null
  const mx=outer?16:clamp(rect.width*.23,32,128),my=outer?16:clamp(rect.height*.23,28,92)
  const d=[(x-rect.left)/mx,(rect.right-x)/mx,(y-rect.top)/my,(rect.bottom-y)/my]
  const near=Math.min(...d)
  return near<1?(['left','right','top','bottom'] as const)[d.indexOf(near)]:null
}
