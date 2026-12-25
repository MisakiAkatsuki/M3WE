import {composing,editingText} from './typing'
import {useEffect,useLayoutEffect,useRef} from 'react'
import type {KeyboardEvent as ReactKeyEvent,ReactNode} from 'react'
import {Btn} from './widgets'
import {atom,pane,t} from './store'
import './panels.css'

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

type ToolProps={
  children:ReactNode,title:string,width?:number,close?:()=>void,tabs?:Tabs
}
const dismiss=()=>pane.set(null)

function ToolContent({children,title,close=dismiss,tabs}:ToolProps){
  return <>
    <header>
      <strong className="text">{title}</strong><span className="spring"/>
      <Btn tip={t('閉じる  Esc','Close  Esc')} icon="close" onClick={close}/>
    </header>
    {tabs&&<PanelTabs label={title} {...tabs}/>}
    <div className="tool-content" key={tabs?.value} role={tabs?'tabpanel':undefined}
      id={tabs?tabs.prefix+'-options':undefined} aria-labelledby={tabs?tabs.prefix+'-'+tabs.value:undefined}>{children}</div>
  </>
}

function focusTool(view:HTMLElement){
  const selected=view.querySelector<HTMLElement>(':scope > .panel-tabs [aria-selected=true], [data-dialog-default]')
  ;(selected??view).focus({preventScroll:true})
}

// Native menus and alerts live outside the WebView's modal top layer.
export const toolDialog=atom<HTMLDialogElement|null>(null)

function dialogKeys(e:ReactKeyEvent<HTMLDialogElement>){
  if(e.defaultPrevented)return
  if(composing(e)){
    if(e.key==='Escape')e.preventDefault()
    return
  }
  if(e.key!=='Tab'||e.ctrlKey||e.altKey||e.metaKey)return
  // WebView2 can transfer Tab to the host window at either end of a modal.
  const view=e.currentTarget
  const stops=Array.from(view.querySelectorAll<HTMLElement>('button,input,select,textarea,a[href],[tabindex]'))
    .filter(el=>el.tabIndex>=0&&!el.matches(':disabled')&&el.getClientRects().length>0)
  const first=stops[0],last=stops[stops.length-1]
  if(e.target===view||e.target===(e.shiftKey?first:last)){
    e.preventDefault()
    ;(e.shiftKey?last:first)?.focus()
  }
}

export function Dialog(props:ToolProps){
  const el=useRef<HTMLDialogElement>(null)
  useLayoutEffect(()=>{
    const view=el.current!
    view.showModal()
    toolDialog.set(view)
    focusTool(view)
    return ()=>{
      view.close()
      if(toolDialog.get()===view)toolDialog.set(null)
    }
  },[])
  return <dialog className="tool-panel" ref={el} role="dialog" aria-modal="true" aria-label={props.title}
    style={{width:props.width??328}} onCancel={e=>{e.preventDefault();(props.close??dismiss)()}}
    onKeyDown={dialogKeys}>
    <ToolContent {...props}/>
  </dialog>
}

// Live tools leave the scene available for picking and previewing changes.
export function Panel(props:ToolProps){
  const el=useRef<HTMLElement>(null)
  const close=props.close??dismiss
  useLayoutEffect(()=>{
    const view=el.current!
    const previous=document.activeElement
    focusTool(view)
    return ()=>{
      if(view.contains(document.activeElement)&&previous instanceof HTMLElement&&previous.isConnected)previous.focus({preventScroll:true})
    }
  },[])
  useEffect(()=>{
    const escape=(e:KeyboardEvent)=>{
      if(e.key==='Escape'&&!e.defaultPrevented&&!composing(e)&&!document.querySelector('.popup,dialog[open]')&&
      !editingText(e.target))close()
    }
    addEventListener('keydown',escape)
    return ()=>removeEventListener('keydown',escape)
  },[close])
  return <aside className="tool-panel" role="dialog" aria-label={props.title} style={{width:props.width??328}} ref={el} tabIndex={-1}>
    <ToolContent {...props}/>
  </aside>
}
