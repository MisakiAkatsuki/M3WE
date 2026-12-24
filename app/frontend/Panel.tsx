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

type Tabs={prefix:string,value:string,options:[string,string][],change:(key:string)=>void}

export function PanelTabs({label,prefix,value,options,change,className=''}:Tabs&{label:string,className?:string}){
  return <div className={'panel-tabs '+className} role="tablist" aria-label={label} onKeyDown={e=>{
    if(composing(e)||e.altKey||e.ctrlKey||e.metaKey||e.shiftKey)return
    const index=options.findIndex(([id])=>id===value),n=options.length
    const next=e.key==='Home'?0:e.key==='End'?n-1:e.key==='ArrowLeft'?(index+n-1)%n:e.key==='ArrowRight'?(index+1)%n:-1
    if(next<0)return
    e.preventDefault();e.stopPropagation()
    if(next!==index)change(options[next][0])
    e.currentTarget.querySelectorAll<HTMLButtonElement>('[role=tab]')[next]?.focus({preventScroll:true})
  }}>
    {options.map(([key,text])=><button type="button" key={key} id={prefix+'-'+key} role="tab"
      aria-selected={value===key} aria-controls={prefix+'-options'} tabIndex={value===key?0:-1}
      onClick={()=>change(key)}>{text}</button>)}
  </div>
}

export function Panel({children,title,width=328,close=()=>pane.set(null),center=false,tabs}:{
  children:ReactNode,title:string,width?:number,close?:()=>void,center?:boolean,tabs?:Tabs
}){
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
    const selected=view.querySelector<HTMLElement>(':scope > .panel-tabs [aria-selected=true]')
    ;(selected??view).focus({preventScroll:true})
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
    {tabs&&<PanelTabs label={title} {...tabs}/>}
    <div className="tool-content" key={tabs?.value} role={tabs?'tabpanel':undefined}
      id={tabs?tabs.prefix+'-options':undefined} aria-labelledby={tabs?tabs.prefix+'-'+tabs.value:undefined}>{children}</div>
  </aside>
}
