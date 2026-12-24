import {composing,editingText} from './typing'
import {useEffect,useLayoutEffect,useRef} from 'react'
import type {ReactNode} from 'react'
import {Btn,GripDots} from './widgets'
import {pane,t,clamp} from './store'
import './panels.css'

// Keep the top edge fixed when options expand. Only opening, dragging or
// resizing the window should reposition a panel under the pointer.
function positionPanel(view:HTMLElement,x:number,y:number){
  const top=clamp(y,4,innerHeight-view.offsetHeight-4)
  view.style.left=clamp(x,4,innerWidth-view.offsetWidth-4)+'px'
  view.style.top=top+'px'
  view.style.maxHeight=`calc(100dvh - ${top+4}px)`
}

export function Panel({children,title,width=328,close=()=>pane.set(null),center=false}:{children:ReactNode,title:string,width?:number,close?:()=>void,center?:boolean}){
  const el=useRef<HTMLElement>(null)
  const start=useRef({x:0,y:0})
  useLayoutEffect(()=>{
    const view=el.current!
    const previous=document.activeElement
    const resize=()=>{
      const {left,top}=view.getBoundingClientRect()
      view.style.maxHeight=''
      positionPanel(view,left,top)
    }
    positionPanel(view,center?(innerWidth-view.offsetWidth)/2:innerWidth-view.offsetWidth-15,
      center?(innerHeight-view.offsetHeight)/2:view.offsetTop)
    view.focus({preventScroll:true})
    addEventListener('resize',resize)
    return ()=>{
      removeEventListener('resize',resize)
      if(view.contains(document.activeElement)&&previous instanceof HTMLElement&&previous.isConnected)previous.focus({preventScroll:true})
    }
  },[center])
  useEffect(()=>{
    const escape=(e:KeyboardEvent)=>{
      if(e.key==='Escape'&&!e.defaultPrevented&&!composing(e)&&!document.querySelector('.popup,dialog[open]')&&
      !editingText(e.target))close()
    }
    addEventListener('keydown',escape)
    return ()=>removeEventListener('keydown',escape)
  },[close])
  return <aside className="tool-panel" role="dialog" aria-label={title} style={{width}} ref={el} tabIndex={-1}>
    <header onPointerDown={e=>{
      if((e.target as HTMLElement).closest('button')||e.button!==0)return
      const rect=el.current!.getBoundingClientRect();start.current={x:e.clientX-rect.left,y:e.clientY-rect.top}
      e.currentTarget.setPointerCapture(e.pointerId)
    }} onPointerMove={e=>{
      if(!e.currentTarget.hasPointerCapture(e.pointerId))return
      positionPanel(el.current!,e.clientX-start.current.x,e.clientY-start.current.y)
    }}>
      <span className="drag-mark" title={t('ドラッグで移動','Drag to move')}><GripDots/></span>
      <strong className="text">{title}</strong><span className="spring"/>
      <Btn tip={t('閉じる  Esc','Close  Esc')} icon="close" onClick={close}/>
    </header>
    <div className="tool-content">{children}</div>
  </aside>
}
