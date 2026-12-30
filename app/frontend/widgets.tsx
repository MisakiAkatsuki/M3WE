import {commandKey,shortcutKeys,shortcutName} from './platform'
import {composing} from './typing'
import {useEffect,useLayoutEffect,useRef,useState} from 'react'
import type {ButtonHTMLAttributes, CSSProperties, RefObject, ReactNode} from 'react'
import {createPortal} from 'react-dom'
import {clamp,t} from './store'

const paths={
  scene:'M10 1.8 15.5 5v6.3L10 14.5l-5.5-3.2V5Z M4.5 5 10 8.2 15.5 5 M10 8.2v6.3 M3 12l-1.5 2L10 18.2 18.5 14 17 12',
  sequence:'M2 3h16 M5 3v2 M10 3v2 M15 3v2 M2 8h6v4H2Z M11 8h7v4h-7Z M2 16h12 M17 16h1',
  arrowForward:'M2.5 10h15 M11.5 4l6 6-6 6',
  arrowBack:'M17.5 10h-15 M8.5 4l-6 6 6 6',
  rename:'M3 14L13.5 3.5a1.5 1.5 0 0 1 2 0l1 1a1.5 1.5 0 0 1 0 2L6 17H3Z M12 5l3 3 M10 17h7',
  pick:'M3 17l2-5 7-7 3 3-7 7Z M10 4l6 6 M13 6l3-3q2 0 1 2l-3 3',
  mask:'M3 4h14v12H3Z M10 4v12 M12 6v8 M14 6v8',
  lock:'M5 9h10a1 1 0 0 1 1 1v6a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1v-6a1 1 0 0 1 1-1Z M6 9V6a4 4 0 1 1 8 0v3 M10 12v2',
  reorder:'M3 8h14 M3 12h14',
  alignLeft:'M3 4h14 M3 8h9 M3 12h14 M3 16h7',
  alignCenter:'M3 4h14 M5.5 8h9 M3 12h14 M6.5 16h7',
  alignRight:'M3 4h14 M8 8h9 M3 12h14 M10 16h7',
  title:'M3 7V4H17V7 M10 4V16 M7 16H13',
  layers:'M2 6 10 2 18 6 10 10Z M2 10 10 14 18 10 M2 14 10 18 18 14',
  dissolve:'M2 4H18V16H2Z M2 4 18 16 M2 16 18 4',
  split:'M10 2V18 M2 5H7V15H2Z M13 5H18V15H13Z',
  new:'M4 2h8l4 4v12H4Z M12 2v5h4 M10 9v6 M7 12h6',
  open:'M2 15V4h6l2 2h7v2 M2 16l3-7h13l-3 7Z',
  save:'M3 3h11l3 3v11H3Z M6 3v5h7V3 M6 17v-6h8v6',
  restore:'M3 4v5h5 M3.5 8.5a7 7 0 1 1 .7 5.1',
  undo:'M8 4 3 9l5 5 M3 9h9a5 5 0 0 1 5 5v2',
  redo:'M12 4l5 5-5 5 M17 9H8a5 5 0 0 0-5 5v2',
  search:'M14 8.5a5.5 5.5 0 1 1-11 0 5.5 5.5 0 1 1 11 0 M13 13l4.5 4.5',
  close:'M5.5 5.5l9 9 M14.5 5.5l-9 9',
  plus:'M10 3v14 M3 10h14',minus:'M3 10h14',
  up:'M5 12l5-5 5 5',down:'M5 8l5 5 5-5',right:'M8 5l5 5-5 5',left:'M12 5l-5 5 5 5',
  check:'M3 10l5 5L17 5',dot:'M10 8a2 2 0 1 0 0 4 2 2 0 1 0 0-4',
  diamond:'M10 3l7 7-7 7-7-7Z',
  key:'M9 3l6 6-6 6-6-6Z M15 12v6 M12 15h6',
  first:'M4 4v12 M16 4 7 10l9 6Z',last:'M16 4v12 M4 4l9 6-9 6Z',
  prev:'M5 4v12 M15 4l-7 6 7 6', next:'M15 4v12 M5 4l7 6-7 6',
  play:'M5 3.5 16 10 5 16.5Z',stop:'M4 4h12v12H4Z',
  loop:'M3 9V7a2 2 0 0 1 2-2h11 M13 2l3 3-3 3 M17 11v2a2 2 0 0 1-2 2H4 M7 12l-3 3 3 3',
  copy:'M7 7h10v10H7Z M4 13H3V3h10v1',
  paste:'M7 4H4v13h12V4h-3 M7 2h6v4H7Z M7 10h6 M7 13h4',
  delete:'M3 5h14 M8 5V3h4v2 M5 5l1 12h8l1-12 M8 8v6 M12 8v6',
  camera:'M2 5h10v10H2Z M12 9l6-4v10l-6-4',
  monitor:'M2 3.5h16v11H2Z M10 14.5v3 M6 17.5h8',
  light:'M14 10a4 4 0 1 1-8 0 4 4 0 1 1 8 0 M10 1v2 M10 17v2 M1 10h2 M17 10h2 M4 4l1 1 M15 15l1 1 M4 16l1-1 M15 5l1-1',
  wind:'M2 6h8a2 2 0 1 0-2-2 M2 10h14a2 2 0 1 0-2-2 M4 14h7a2 2 0 1 1-2 2',
  model:'M10 2l7 4v8l-7 4-7-4V6Z M3 6l7 4 7-4 M10 10v8',
  accessory:'M10 2l8 8-8 8-8-8Z M2 10h16 M10 2v16',
  bone:'M6 15a2 2 0 1 1-3-2 2 2 0 1 1 3-3l4-4a2 2 0 1 1 3-3 2 2 0 1 1 2 3 2 2 0 1 1-3 3l-4 4a2 2 0 1 1-2 2Z',
  morph:'M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0 M7.5 8v1 M12.5 8v1 M7 12q3 3 6 0',
  visible:'M1.5 10Q10-3 18.5 10 10 23 1.5 10Z M13 10a3 3 0 1 1-6 0 3 3 0 1 1 6 0',
  hidden:'M3 3l14 14 M3 7q-1 1-1.5 3Q6 17 12 15 M7 5q6-2 11.5 5L16 13',
  graph:'M3 3v14h14 M5 14C12 14 8 5 16 5 M14 5h2v2',
  list:'M8 5h9 M8 10h9 M8 15h9 M3 5h1 M3 10h1 M3 15h1',
  movie:'M2 3h16v14H2Z M2 7h16M5 3l2 4m3-4 2 4m3-4 2 4 M9 10l4 2-4 2Z',
  clip:'M3 3h14v5H3Z M7 12h10v5H7Z M3 12v5',
  fit:'M3 8V3h5 M12 3h5v5 M17 12v5h-5 M8 17H3v-5 M7 7h6v6H7Z',
  full:'M3 8V3h5 M12 3h5v5 M17 12v5h-5 M8 17H3v-5',
  focus:'M10 2v4 M10 14v4 M2 10h4 M14 10h4 M16 10a6 6 0 1 1-12 0 6 6 0 1 1 12 0',
  grid:'M3 3h14v14H3Z M3 8h14 M3 12h14 M8 3v14 M12 3v14',
  layout:'M2 3h16v14H2Z M2 12h16 M6 3v9 M14 3v9',
  orbit:'M4 8C4 3 16 3 16 8S4 13 4 8 M2 5l2 4 4-2 M6 12c0 6 8 6 8 0',
  pan:'M10 2v16 M2 10h16 M7 5l3-3 3 3 M7 15l3 3 3-3 M5 7l-3 3 3 3 M15 7l3 3-3 3',
  pointer:'M4 3l12 8-6 1-3 5Z',
  zoom:'M14 8.5a5.5 5.5 0 1 1-11 0 5.5 5.5 0 1 1 11 0 M13 13l4.5 4.5 M6 8.5h5 M8.5 6v5',
  audio:'M3 8h3l5-4v12l-5-4H3Z M14 7q3 3 0 6 M16 4q5 6 0 12',
  mute:'M3 8h3l5-4v12l-5-4H3Z M14 8l4 4 M18 8l-4 4',
  image:'M2 4h16v12H2Z M2 14l4-4 4 3 4-5 4 5 M8 7a1 1 0 1 1-2 0 1 1 0 1 1 2 0',
  export:'M3 9v8h14V9 M6 6l4-4 4 4 M10 2v10',
  pop:'M10 4H3v13h13v-7 M12 3h5v5 M17 3l-9 9',
  dock:'M10 4H3v13h13v-7 M17 3l-9 9 M8 7v5h5',
  pin:'M7 3h8 M8 3v5l-3 4h12l-3-4V3 M11 12v6',
  filter:'M2 4h16l-6 7v5l-4 1v-6Z',
  menu:'M3 5h14 M3 10h14 M3 15h14',more:'M4 10h.1 M10 10h.1 M16 10h.1',
  half:'M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0 M10 3v14 M12 5v10 M14 7v6',
  boundaries:'M4 3v14 M10 3v14 M16 3v14 M2 8h4v4H2Z M8 8h4v4H8Z M14 8h4v4h-4Z',
  marker:'M5 3v14 M5 4h10l-2 3 2 3H5',
  volume:'M3 8v4 M6 6v8 M10 2v16 M14 5v10 M17 7v6',
  settings:'M3 6h4 M11 6h6 M3 14h6 M13 14h4 M11 6a2 2 0 1 1-4 0 2 2 0 1 1 4 0 M13 14a2 2 0 1 1-4 0 2 2 0 1 1 4 0'
}
export function ScopeTitle({scene,name}:{scene:boolean,name:string}){
  return <strong className="scope-title" role="status" aria-atomic="true">
    <Icon name={scene?'scene':'sequence'}/>{scene?t('シーン編集中','Editing scene'):t('シーケンス編集中','Editing sequence')}
    <span className="sr-label">{' '+name}</span>
  </strong>
}
export function SearchBox({label,placeholder=label,value,change,field,onEmptyEscape,onEnter,suggestions}:{
  label:string,placeholder?:string,value:string,change:(value:string)=>void,field?:RefObject<HTMLInputElement|null>,
  onEmptyEscape?:()=>void,onEnter?:()=>void,
  suggestions?:{id:string,active?:string,move:(step:1|-1)=>void}
}){
  const local=useRef<HTMLInputElement>(null)
  const ref=field??local
  const clear=()=>{change('');ref.current?.focus()}
  return <div className="find filter-box" role="search" aria-label={label}>
    <Icon name="search" size={16}/>
    <input type="search" ref={ref} aria-label={label} placeholder={placeholder} title={label} spellCheck={false}
      role={suggestions?'combobox':undefined} aria-autocomplete={suggestions?'list':undefined}
      aria-expanded={suggestions?!!suggestions.active:undefined} aria-controls={suggestions?.active?suggestions.id:undefined}
      aria-activedescendant={suggestions?.active}
      value={value} onChange={e=>change(e.target.value)} onKeyDown={e=>{
        if(composing(e))return
        if(suggestions?.active&&(e.key==='ArrowDown'||e.key==='ArrowUp')&&!commandKey(e)&&!e.altKey&&!e.shiftKey){
          e.preventDefault();e.stopPropagation();suggestions.move(e.key==='ArrowDown'?1:-1);return
        }
        if(e.key==='Escape'){
          e.preventDefault();e.stopPropagation()
          if(value)clear()
          else if(onEmptyEscape)onEmptyEscape()
          else e.currentTarget.blur()
        }else if(e.key==='Enter'&&onEnter){
          e.preventDefault();onEnter();e.currentTarget.blur()
        }
      }}/>
    {value&&<Btn icon="close" size={14} tip={t('検索をクリア  Esc','Clear search  Esc')}
      onMouseDown={e=>e.preventDefault()} onClick={clear}/>}
  </div>
}
export type SymbolName=keyof typeof paths
export function Icon({name,size=16,solid=false}:{name:SymbolName,size?:number,solid?:boolean}){
  return <svg aria-hidden width={size} height={size} viewBox="0 0 20 20" fill={solid?'currentColor':'none'}
    stroke="currentColor" strokeWidth={name==='more'?3:1.55} strokeLinejoin="round" strokeLinecap="round"><path d={paths[name]}/></svg>
}
export function Btn({icon,tip,active,children,solid,size,className='',...props}:ButtonHTMLAttributes<HTMLButtonElement>&{
  icon?:SymbolName, tip:string, active?:boolean,solid?:boolean,size?:number
}){
  return <button type="button" className={(children==null?'icon ':'')+className} title={tip} aria-label={tip}
    aria-pressed={active} {...props}>{icon&&<Icon name={icon} solid={solid} size={size}/>}{children}</button>
}
// The drag handle stays put even when a panel is too narrow for its commands.
// Measure the full available width, including the space occupied by the scroll
// arrows. This lets both arrows disappear again as soon as the commands fit.
export function CommandStrip({className,grip,trailing,children}:{className:string,grip?:ReactNode,trailing?:ReactNode,children:ReactNode}){
  const area=useRef<HTMLDivElement>(null),view=useRef<HTMLDivElement>(null),row=useRef<HTMLDivElement>(null)
  const [sides,setSides]=useState(0)
  useLayoutEffect(()=>{
    const bar=area.current!,el=view.current!,content=row.current!
    const measure=()=>{
      const extra=el.scrollWidth-el.clientWidth
      setSides(content.offsetWidth<=bar.clientWidth?0:
        (el.scrollLeft>0.5?1:0)|(el.scrollLeft<extra-0.5?2:0))
    }
    const observer=new ResizeObserver(measure)
    for(const node of [bar,el,content])observer.observe(node)
    el.addEventListener('scroll',measure)
    measure()
    return ()=>{observer.disconnect();el.removeEventListener('scroll',measure)}
  },[])
  function scroll(direction:number){
    const el=view.current!
    const end=el.scrollWidth-el.clientWidth
    const remaining=direction>0?end-el.scrollLeft:el.scrollLeft
    // Leave some context between pages, but don't require an extra click
    // for a clipped label when the rest already fits in one page.
    if(remaining<=el.clientWidth+1)el.scrollLeft=direction>0?end:0
    else el.scrollLeft+=direction*(el.clientWidth-Math.min(64,el.clientWidth/3))
  }
  return <div className="command-strip">{grip}
    <div className="command-area" ref={area}>
      {!!sides&&<Btn icon="left" tip={t('左の操作を表示','Show previous controls')} disabled={!(sides&1)} onClick={()=>scroll(-1)}/>}
      <div className="command-window" ref={view} onWheel={e=>{
        if(!sides||commandKey(e)||e.shiftKey||e.deltaX||!e.deltaY)return
        e.currentTarget.scrollLeft+=e.deltaY*(e.deltaMode===1?24:1)
        e.stopPropagation()
      }}>
        <div ref={row} className={'strip '+className}>{children}</div>
      </div>
      {!!sides&&<Btn icon="right" tip={t('右の操作を表示','Show more controls')} disabled={!(sides&2)} onClick={()=>scroll(1)}/>}
    </div>
    {trailing}
  </div>
}
// Convert numeric punctuation and digits only when the field is evaluated.
// Keep the draft intact during IME composition.
function readNumber(text:string){
  return Number(text.replace(/[０-９＋－．]/g,c=>c.normalize('NFKC')).replace(/−/g,'-'))
}

export function NumberBox({v,onSet,label,tip=label,min=-1e6,max=1e6,precision=0,step=1,disabled=false,className=''}:{
  v:number,onSet:(v:number)=>unknown,label:string,tip?:string,min?:number,max?:number,precision?:number,step?:number,disabled?:boolean,className?:string
}){
  const [draft,set]=useState<string|null>(null)
  const cancel=useRef(false)
  const val=(n:number)=>Number(clamp(n,min,max).toFixed(precision))
  return <input type="text" inputMode="decimal" disabled={disabled} spellCheck={false}
    aria-label={label} title={tip} value={draft??Number(v||0).toFixed(precision)}
    className={'number '+className} onFocus={e=>{cancel.current=false;e.currentTarget.select()}}
    onChange={e=>set(e.target.value)}
    onBlur={e=>{const raw=e.currentTarget.value.trim(); const x=readNumber(raw)
      if(!cancel.current&&draft!==null&&raw&&Number.isFinite(x)&&val(x)!==val(v))onSet(val(x))
      set(null)
    }}
    onKeyDown={e=>{
      if(composing(e))return
      if(e.key==='Escape'){cancel.current=true;e.currentTarget.blur()}
      if(e.key==='Enter')e.currentTarget.blur()
      if(['ArrowUp','ArrowDown'].includes(e.key)){
        e.preventDefault()
        const base=draft===null?v:readNumber(draft)
        if(!Number.isFinite(base))return
        const x=val(base+step*(e.key==='ArrowUp'?1:-1)*(e.shiftKey?10:1))
        set(String(x))
      }
    }}/>
}
export function ScrubField({label,v,min,max,onSet,unit='',className='',slider=false}:{
  label:string,v:number,min:number,max:number,onSet:(v:number)=>void,unit?:string,className?:string,slider?:boolean
}){
  const [draft,show]=useState<number|null>(null)
  const start=useRef<{x:number,base:number}|null>(null)
  function slide(e:React.PointerEvent){
    const p=start.current
    return p?Math.max(min,Math.min(max,p.base+Math.round((e.clientX-p.x)/(e.shiftKey?6:2)))):v
  }
  function finish(){
    if(draft!==null&&draft!==v)onSet(draft)
    show(null)
  }
  return <div className={'scrub-field '+className}>
    <span title={t('左右にドラッグして値を変えます。Shiftを押しながらドラッグすると微調整できます。','Drag horizontally to change the value. Hold Shift for finer control.')}
      onPointerDown={e=>{if(e.button!==0)return;e.preventDefault();e.currentTarget.setPointerCapture(e.pointerId);start.current={x:e.clientX,base:v}}}
      onPointerMove={e=>{if(start.current)show(slide(e))}}
      onPointerUp={e=>{if(!start.current)return;const value=slide(e);show(null);start.current=null;if(value!==v)onSet(value)}}
      onLostPointerCapture={()=>{show(null);start.current=null}}>{label}</span>
    {slider&&<input type="range" min={min} max={max} value={draft??v} aria-valuetext={(draft??v)+unit}
      aria-label={t(label+'の調整','Adjust '+label)} onChange={e=>show(e.currentTarget.valueAsNumber)}
      onPointerDown={e=>e.currentTarget.setPointerCapture(e.pointerId)} onPointerUp={finish}
      onPointerCancel={()=>show(null)} onBlur={finish}
      onKeyDown={e=>{if(e.key==='Escape'){e.preventDefault();show(null)}}} onKeyUp={finish}/>}
    <NumberBox label={label} min={min} max={max} v={draft??v} onSet={onSet}/>{unit}
  </div>
}

export type Entry={label:string,run:()=>unknown,application?:boolean,icon?:SymbolName,shortcut?:string,checked?:boolean,
  disabled?:boolean,hint?:string,group?:string,keywords?:string,alternateLabel?:string,danger?:boolean,preview?:()=>void}
export type MenuItem=Entry|string
export function Popup({items,x,y,close,alignRight,anchor,fromEnd=false,resetPreview}:{items:MenuItem[],x:number,y:number,close:()=>void,alignRight?:boolean,anchor?:HTMLButtonElement,fromEnd?:boolean,resetPreview?:()=>void}){
  const popup=useRef<HTMLDivElement>(null)
  const previewActive=useRef(false)
  function preview(entry?:MenuItem){
    if(entry&&typeof entry!=='string'&&!entry.disabled&&entry.preview){
      previewActive.current=true
      entry.preview()
    }else if(previewActive.current){
      previewActive.current=false
      resetPreview?.()
    }
  }
  const choices=()=>Array.from(popup.current?.querySelectorAll<HTMLButtonElement>('button:enabled')??[])
  useLayoutEffect(()=>{
    const el=popup.current!
    const {width,height}=el.getBoundingClientRect()
    let top=y
    if(anchor){
      const above=anchor.getBoundingClientRect().top-6,below=innerHeight-y-4
      const up=height>below&&above>below
      el.style.maxHeight=Math.max(0,up?above:below)+'px'
      if(up)top=above+4-el.offsetHeight
    }
    el.style.left=clamp(x-(alignRight?width:0),4,innerWidth-el.offsetWidth-4)+'px'
    el.style.top=clamp(top,4,innerHeight-el.offsetHeight-4)+'px'
    const enabled=choices()
    const first=fromEnd?enabled.at(-1):enabled.find(b=>b.getAttribute('aria-checked')==='true')??enabled[0]
    first?.focus({preventScroll:true})
    if(first)first.scrollIntoView({block:'nearest'})
  },[x,y,alignRight,anchor,fromEnd])
  useEffect(()=>{
    const dismiss=(e:PointerEvent)=>{
      if(!popup.current?.contains(e.target as Node)&&!anchor?.contains(e.target as Node))close()
    }
    const key=(e:KeyboardEvent)=>{
      if(composing(e))return
      if(e.key==='Escape'||e.key==='Tab'){
        if(e.key==='Escape'){e.preventDefault();e.stopPropagation()}
        anchor?.focus({preventScroll:true})
        close()
        return
      }
      if(!['ArrowDown','ArrowUp','Home','End'].includes(e.key))return
      const b=choices()
      if(!b.length)return
      const i=b.indexOf(document.activeElement as HTMLButtonElement)
      const index=e.key==='Home'?0:e.key==='End'?b.length-1:(i+(e.key==='ArrowDown'?1:-1)+b.length)%b.length
      const next=b[index]
      next.focus({preventScroll:true})
      next.scrollIntoView({block:'nearest'})
      preview(items[Number(next.dataset.item)])
      e.preventDefault()
    }
    // WebView pointer movement can cross the native viewport without
    // delivering a leave event to the menu portal.
    const outside=(e:PointerEvent)=>{
      if(previewActive.current&&!popup.current?.contains(e.target as Node))preview()
    }
    if(resetPreview)addEventListener('pointermove',outside,true)
    addEventListener('pointerdown',dismiss,true)
    addEventListener('keydown',key,true)
    addEventListener('resize',close)
    addEventListener('blur',close)
    return ()=>{
      removeEventListener('pointermove',outside,true)
      removeEventListener('pointerdown',dismiss,true)
      removeEventListener('keydown',key,true)
      removeEventListener('resize',close)
      removeEventListener('blur',close)
    }
  },[close,anchor,items,resetPreview])
  return createPortal(<div className="popup" ref={popup} role="menu" aria-label={anchor?.getAttribute('aria-label')??undefined}
    onPointerLeave={()=>preview()}>
    {items.map((i,n)=>typeof i==='string'?(i?<h5 key={n}>{i}</h5>:<hr key={n}/>):<button key={n}
      role={i.checked==null?'menuitem':'menuitemcheckbox'} aria-checked={i.checked} aria-keyshortcuts={i.shortcut?shortcutKeys(i.shortcut):undefined}
      data-item={n} tabIndex={-1} disabled={i.disabled}
      onPointerEnter={e=>{
        if(e.pointerType==='touch')return
        if(!i.disabled)e.currentTarget.focus({preventScroll:true})
        preview(i)
      }}
      onClick={()=>{anchor?.focus({preventScroll:true});close();i.run()}} title={i.hint} className={i.danger?'danger':''}>
      <span>{i.checked?<Icon name="check"/>:i.icon?<Icon name={i.icon}/>:null}</span>
      <span>{i.label}</span><kbd>{i.shortcut&&shortcutName(i.shortcut)}</kbd></button>)}
    </div>,anchor?.closest('dialog[open]')??document.querySelector('dialog[open]')??document.body)
}
export function Menu({items,children,icon,tip,className='',arrow=true,style,disabled,resetPreview}:{disabled?:boolean,items:MenuItem[],children?:ReactNode,
  icon?:SymbolName,tip:string,className?:string,arrow?:boolean,style?:CSSProperties,resetPreview?:()=>void}){
  const [at,set]=useState<{button:HTMLButtonElement,rect:DOMRect,fromEnd:boolean}|null>(null)
  const open=(button:HTMLButtonElement,fromEnd=false)=>set({button,rect:button.getBoundingClientRect(),fromEnd})
  const close=()=>{resetPreview?.();set(null)}
  return <><Btn tip={tip} icon={icon} disabled={disabled} className={'drop '+(children==null&&(!icon||!arrow)?'icon ':'')+className} style={style} aria-haspopup="menu" aria-expanded={!!at}
    onKeyDown={e=>{
      if(!at&&!composing(e)&&(e.key==='ArrowDown'||e.key==='ArrowUp')&&!commandKey(e)&&!e.shiftKey&&!e.altKey){
        e.preventDefault();open(e.currentTarget,e.key==='ArrowUp')
      }
    }}
    onClick={e=>at?close():open(e.currentTarget)}>{children}{arrow&&<Icon name="down" size={children==null&&!icon?14:12}/>}</Btn>
    {at&&<Popup items={items} x={at.rect.left} y={at.rect.bottom+2} anchor={at.button} fromEnd={at.fromEnd} resetPreview={resetPreview} close={close}/>}</>
}
export const divider=<i className="divide" aria-hidden/>
export function GripDots(){
  return <svg width="12" height="16" viewBox="0 0 12 16" aria-hidden="true">
    {[4,8,12].map(y=><g fill="currentColor" key={y}><circle cx="4" cy={y} r="1.25"/><circle cx="8" cy={y} r="1.25"/></g>)}
  </svg>
}
type SwitchStyle={tip?:string,icon?:SymbolName,className?:string,content?:ReactNode}
export function Switch<K extends string>({options,value,change,label:group,className}:{
  options:[K,string,SwitchStyle?][],value:string,change:(n:K)=>void,label?:string,className?:string
}){
  // Browse without committing a new tool or changing a project setting.
  const [cursor,focus]=useState<string|null>(null)
  const entry=cursor!=null&&options.some(([key])=>key===cursor)?cursor:
    options.some(([key])=>key===value)?value:options[0]?.[0]
  return <div className={className?'switch '+className:'switch'} role="group" aria-label={group} onKeyDown={e=>{
    if(composing(e)||e.metaKey||e.ctrlKey||e.shiftKey||e.altKey)return
    const buttons=Array.from(e.currentTarget.querySelectorAll<HTMLButtonElement>('button'))
    const i=buttons.indexOf(e.target as HTMLButtonElement)
    if(i===-1)return
    const selected=options.findIndex(([key])=>key===value)
    let next:number
    switch(e.key){
      case 'Home':next=0;break
      case 'End':next=buttons.length-1;break
      case 'ArrowRight':next=(i+1)%buttons.length;break
      case 'ArrowLeft':next=(i+buttons.length-1)%buttons.length;break
      case 'ArrowDown':case 'ArrowUp':{
        // The inspector can wrap into two rows at its minimum width.
        const width=buttons.findIndex(b=>b.offsetTop!==buttons[0].offsetTop)
        const step=width>0?width:1
        next=(i+buttons.length+(e.key==='ArrowDown'?step:-step))%buttons.length
        break
      }
      case 'Escape':
        if(selected<0||selected===i)return
        next=selected;break
      default:return
    }
    e.preventDefault();e.stopPropagation()
    buttons[next].focus()
  }}>
    {options.map(([k,label,style])=><Btn key={k} tip={style?.tip??label} aria-label={label}
      icon={style?.icon} className={style?.className} active={k===value} tabIndex={entry===k?0:-1}
      onFocus={()=>focus(k)} onBlur={()=>focus(null)} onClick={()=>change(k)}>{style?.content??label}</Btn>)}
  </div>
}
export function useBounds<T extends HTMLElement>(){
  const node=useRef<T>(null)
  const [size,set]=useState({w:0,h:0})
  useLayoutEffect(()=>{
    const el=node.current!
    const measure=()=>{
      const w=el.clientWidth,h=el.clientHeight
      set(old=>old.w===w&&old.h===h?old:{w,h})
    }
    measure()
    const ro=new ResizeObserver(measure)
    ro.observe(el)
    return ()=>ro.disconnect()
  },[])
  return [node,size] as const
}
