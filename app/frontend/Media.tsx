import {commandKey,isMac} from './platform'
import {createContext,useContext,useEffect,useState} from 'react'
import type {ReactNode} from 'react'
import {useComposite,drag} from './compositeEditor'
import {at,bound,maxLayers,setValue,toggle} from './compositeModel'
import type {Layer,Channel} from './compositeModel'
import {clock,playhead,send,t,pane} from './store'
import type {Workspace} from './store'
import {composing} from './typing'
import './media.css'

export function shots(s:Workspace){
  const cuts=[...new Set([0,...Object.keys(s.rig.cuts).map(Number).filter(f=>f<=s.end)])].sort((a,b)=>a-b)
  return cuts.map((start,i)=>{
    const source=s.rig.cuts[start]??s.rig.base
    const end=(cuts[i+1]??s.end+1)-1
    const max=!i||source===(s.rig.cuts[cuts[i-1]]??s.rig.base)?0:Math.min(start-cuts[i-1],end+1-start)
    return {start,end,source,max,frames:Math.min(max,s.rig.dissolves[start]??0)}
  })
}
export type Shot=ReturnType<typeof shots>[number]
export type Property={id:string,label:string,access:(l:Layer)=>Channel|undefined}
type KeyPick={field:Property,time:number,id:number}
type Pick='layer'|number|null
function useStateForMedia(s:Workspace,mode:string){
  const desk=useComposite(s)
  const [selection,select]=useState<Pick>(null)
  const [picked,setPicked]=useState<KeyPick|null>(null)
  const active=(mode==='clips'||mode==='list')&&!s.compositeOpen&&!s.dialogue&&!s.library&&!s.shelf
  const focus=active?selection:null
  const shot=typeof focus==='number'?shots(s).find(v=>v.start===focus):undefined
  const layer=focus==='layer'?desk.current:undefined
  const point=picked&&layer?.id===picked.id&&picked.field.access(layer)?.keys.some(k=>k[0]===picked.time)?picked:null
  const output=()=>{
    if(!s.camera||s.rig.finder!=null)void send('camera',{output:true},s.tab)
  }
  const pick=(id:number,key:KeyPick|null=null)=>{
    desk.select(id);setPicked(key);select('layer');output()
  }
  const insert=(caption:boolean)=>{
    const f=bound(Math.floor(playhead.get()),0,s.end)
    const id=desk.insert(caption,f,caption?Math.min(s.end,f+89):s.end)
    if(id!=null){select('layer');setPicked(null);output()}
  }
  const camera=(at:number)=>{select(at);output()}
  const place=(at:number,source:number,frames=0)=>{
    void send('placeCut',{at,source,frames},s.tab).then(ok=>{if(ok)select(at)})
  }
  const cut=(from:number,to?:number,frames?:number,source?:number)=>{
    void send('editCut',{from,to,frames,source},s.tab).then(ok=>{if(ok)select(to??null)})
  }
  const close=()=>{select(null);setPicked(null)}
  const removeKey=()=>{
    if(!point)return
    desk.edit(point.id,l=>toggle(point.field.access(l)!,point.time))
    setPicked(null)
  }
  useEffect(()=>{
    if(!active||selection==='layer'&&!desk.current||typeof selection==='number'&&!shot)close()
  },[active,selection,!!desk.current,!!shot])
  useEffect(()=>{
    const sceneCut=selection===null&&s.project.active===0?s.project.selected:null
    if(!active||selection==null&&sceneCut==null)return
    const outside=(e:PointerEvent)=>{
      if((e.target as Element).closest('.tree, .view-tools, .interaction, .clip-motion'))close()
    }
    const key=(e:KeyboardEvent)=>{
      if(e.defaultPrevented||composing(e)||pane.get()||e.altKey||(!isMac&&e.metaKey)||e.shiftKey||
        (e.target as Element).closest?.('input,textarea,select,[contenteditable=true],.project-panel,.project-nav')||document.querySelector('.popup,[role=dialog]'))return
      if(sceneCut!=null){
        const kind=commandKey(e)&&e.key.toLowerCase()==='d'?'duplicate':
          !commandKey(e)&&(e.key==='Delete'||e.key==='Backspace')?'delete':null
        if(!kind)return
        if(!e.repeat)void send('sequence',{command:{kind,id:sceneCut}},s.tab)
      }else if(e.key==='Escape')close()
      else if(!commandKey(e)&&(e.key==='Delete'||e.key==='Backspace')){
        if(point)removeKey()
        else if(layer&&mode==='clips')desk.remove(layer)
        else if(shot&&s.rig.cuts[shot.start]!=null)cut(shot.start)
      }else if(commandKey(e)&&e.key.toLowerCase()==='d'&&layer&&mode==='clips'){
        if(desk.layers.length<maxLayers)desk.copy(layer)
      }else if(commandKey(e)&&['a','v','x','c','d'].includes(e.key.toLowerCase())||e.key==='s'&&!commandKey(e)){
        // Do not send a layer edit to the previously selected bone.
      }else return
      e.preventDefault();e.stopImmediatePropagation()
    }
    window.addEventListener('pointerdown',outside,true)
    window.addEventListener('keydown',key,true)
    return ()=>{window.removeEventListener('pointerdown',outside,true);window.removeEventListener('keydown',key,true)}
  })
  return {desk,active,layer,shot,pick,camera,insert,place,cut,close,point,removeKey,setPicked}
}
const Media=createContext<ReturnType<typeof useStateForMedia>|null>(null)
export function MediaProvider({s,mode,children}:{s:Workspace,mode:string,children:ReactNode}){
  const value=useStateForMedia(s,mode)
  return <Media.Provider value={value}>{children}</Media.Provider>
}
export function useMedia(){return useContext(Media)!}

let measure:CanvasRenderingContext2D|null
export function TitleOverlay({w,h}:{w:number,h:number}){
  const {desk:d,layer}=useMedia()
  const {s}=d
  const playing=clock.use().playing,frame=Math.floor(playhead.use())
  const l=s.compositeOpen?d.current:layer,body=l?.text
  if(!l||!l.enabled||!body||playing||frame<l.start||frame>l.end||!w||!h||
    (s.compositeOpen?d.mask||d.mode==='before':!s.camera||s.rig.finder!=null))return null
  const unit=w/s.size[0],size=body.size,scale=at(body.scale,frame)*unit/100
  const x=at(body.x,frame),y=at(body.y,frame)
  measure??=document.createElement('canvas').getContext('2d')
  if(!measure)return null
  measure.font=(body.bold?'700 ':'400 ')+size+'px "'+body.font+'",sans-serif'
  const lines=body.body.split('\n')
  const width=Math.max(24,...lines.map(line=>(measure!.measureText(line).width+body.spacing*Math.max(0,Array.from(line).length-1))*scale))
  const height=Math.max(16,(size*1.2+(lines.length-1)*Math.max(1,size*1.2+body.leading))*scale)
  const anchor=body.align==='left'?0:body.align==='right'?1:.5
  const move=(e:React.PointerEvent)=>{
    let moved=false
    drag(e,(p,done)=>{
      if(!moved&&Math.hypot(p.clientX-e.clientX,p.clientY-e.clientY)<2)return
      moved=true
      d.edit(l.id,a=>{
        if(!a.text)return
        setValue(a.text.x,frame,bound(Math.round(x+(p.clientX-e.clientX)/unit),-100000,100000))
        setValue(a.text.y,frame,bound(Math.round(y+(p.clientY-e.clientY)/unit),-100000,100000))
      },!done,d.stack)
    },d.cancel)
  }
  return <div className="title-bounds" style={{width,height,marginLeft:x*unit-w/2-width*anchor,marginTop:y*unit-h/2-height/2,
    transformOrigin:(anchor*100)+'% 50%',transform:'rotate('+at(body.rotation,frame)+'deg)'}}
    title={t('ドラッグで位置を調整し、ダブルクリックで文字を編集できます。','Drag to reposition the text. Double-click to edit it.')}
    onPointerDown={move} onDoubleClick={e=>{e.stopPropagation();document.querySelector<HTMLTextAreaElement>('.title-body')?.select()}}/>
}
