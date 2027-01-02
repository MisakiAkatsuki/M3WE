import {createContext,useContext,useEffect,useLayoutEffect,useMemo,useRef,useState} from 'react'
import type {ComponentProps,ReactNode} from 'react'
import {createPortal} from 'react-dom'
import {burst,clamp,clock,isLight,pane,panelLabel,send,t} from './store'
import type {Args,Workspace} from './store'
import {Dialog} from './Panel'
import {Btn} from './widgets'
import {composing,editingText} from './typing'
import './preview-dialog.css'

type Tool='work'|'background'|'quality'|'ground'|'paths'|'bone'|'camera'
type Props=Omit<ComponentProps<typeof Dialog>,'preview'|'footer'|'width'>&{
  s:Workspace,tool:Tool,video?:boolean,compare?:boolean,overlay?:ReactNode,disabled?:boolean,
  submit?:()=>Promise<boolean>,confirm?:string,initial?:'pick'|'solid',input?:Args,status?:string
}
type Transport={frame:number,seek:(frame:number)=>void,commit:(next:()=>void)=>void}
const context=createContext<Transport|null>(null)
export const useDialogPreview=()=>useContext(context)!
let next=0

// The transparent WebView covers the native swap chain. Expose just the
// preview rectangle, even when the timeline or inspector lies underneath.
// No frames are copied through JS, and the original viewport keeps reporting
// its geometry so that a resize while editing is restored on close.
function useSurface(tool:Tool,tab:string,initial:Props['initial']){
  const surface=useRef<HTMLDivElement>(null)
  const [id]=useState(()=>panelLabel+'-'+Date.now()+'-'+(++next))
  const [ready,start]=useState(false)
  const active=useRef(false)
  const request=useMemo(()=>(request:Args)=>send('inspector',{id,request},tab),[id,tab])
  useLayoutEffect(()=>{
    const root=document.getElementById('root')!
    const view=surface.current!
    const dialog=view.closest('dialog')!
    const clip=root.style.clipPath
    let mounted=true,signature=''
    const report=burst(async (geometry:Args)=>{
      if(!mounted)return
      if(active.current){await request({kind:'resize',...geometry});return}
      active.current=true
      const ok=await request({kind:'open',tool,window:panelLabel,...geometry})
      if(!mounted)return
      if(!ok){active.current=false;dialog.dispatchEvent(new Event('cancel',{cancelable:true}));return}
      start(true)
      if(initial)void send('background',{command:initial==='pick'?{kind:'openReference'}:{kind:'workMode',mode:'solid'}},tab)
    })
    const measure=()=>{
      const bounds=view.getBoundingClientRect(),scale=devicePixelRatio
      const px=(v:number)=>Math.round(v*scale)
      const x=Math.max(0,px(bounds.left)),y=Math.max(0,px(bounds.top))
      const clientW=px(innerWidth),clientH=px(innerHeight)
      const w=Math.min(clientW,px(bounds.right))-x,h=Math.min(clientH,px(bounds.bottom))-y
      if(w<2||h<2)return
      const rect={x,y,w,h,clientW,clientH,light:isLight.get()}
      const key=JSON.stringify([rect,scale])
      if(key===signature)return
      signature=key
      const box=root.getBoundingClientRect()
      const l=x/scale-box.x,r=(x+w)/scale-box.x,t=y/scale-box.y,b=(y+h)/scale-box.y
      root.style.clipPath='polygon(evenodd,0 0,100% 0,100% 100%,0 100%,0 0,'+
        [[l,t],[r,t],[r,b],[l,b],[l,t]].map(([x,y])=>x+'px '+y+'px').join(',')+')'
      void report({rect,scale})
    }
    const observer=new ResizeObserver(measure)
    observer.observe(view)
    observer.observe(dialog)
    addEventListener('resize',measure)
    root.classList.add('preview-open')
    measure()
    return ()=>{
      mounted=false
      removeEventListener('resize',measure)
      observer.disconnect()
      root.style.clipPath=clip
      root.classList.remove('preview-open')
      if(active.current)void request({kind:'close',apply:false})
      active.current=false
    }
  },[request,tab,tool,initial])
  return {active,surface,ready,request}
}

export function PreviewDialog({s,tool,video=false,compare=true,overlay,disabled,submit,confirm,initial,input,
  children,close=()=>pane.set(null),status,...dialog}:Props){
  const {surface,ready,request,active}=useSurface(tool,s.tab,initial)
  const [frame,show]=useState(()=>Math.floor(clock.get().at)),[playing,play]=useState(false)
  const [original,before]=useState(false),[busy,wait]=useState(false)
  const closing=useRef(false)
  const paint=useMemo(()=>burst((args:Args)=>active.current&&!closing.current?request(args):Promise.resolve()),[active,request])
  // A compare switch can disappear when the user changes settings tabs.
  // Never leave the original picture displayed without the way back.
  useEffect(()=>{
    if(!compare&&original){
      before(false)
      void request({kind:'original',visible:false})
    }
  },[original,compare,request])
  const values=JSON.stringify(input)
  useEffect(()=>{
    if(ready&&(values||tool==='bone'))void paint(values?JSON.parse(values):{kind:'bone',values:Array(6).fill(null)})
  },[ready,values,paint,tool])
  function seek(at:number){
    play(false)
    const f=clamp(Math.floor(at),0,s.end)
    show(f)
    void paint({kind:'frame',frame:f,playing:false})
  }
  const toggle=()=>{
    if(playing){seek(frame);return}
    if(frame>=s.end)show(0)
    play(true)
  }
  useEffect(()=>{
    if(!playing)return
    if(!video){seek(frame);return}
    // A project frame always spans 1/30 s, independently of the export rate.
    const anchor=performance.now(),first=frame
    let last=-1,raf=0
    const step=(time:number)=>{
      const f=Math.min(s.end,first+Math.floor(Math.max(0,time-anchor)*.03))
      if(f!==last){
        show(f)
        void paint({kind:'frame',frame:f,playing:f<s.end})
        last=f
      }
      if(f>=s.end){play(false);return}
      raf=requestAnimationFrame(step)
    }
    raf=requestAnimationFrame(step)
    return ()=>cancelAnimationFrame(raf)
  },[playing,s.end,video,paint])
  useEffect(()=>{
    if(!video||!ready)return
    const key=(e:KeyboardEvent)=>{
      if(e.defaultPrevented||composing(e)||e.altKey||e.ctrlKey||e.metaKey||e.shiftKey||editingText(e.target)||
        e.target instanceof HTMLInputElement||document.querySelector('.popup'))return
      if(e.key===' '){
        if(e.target instanceof HTMLButtonElement&&e.target.matches(':focus-visible'))return
        e.preventDefault()
        if(!e.repeat)toggle()
        return
      }
      if((e.target as Element)?.closest?.('.switch,[role=tablist]'))return
      const f=({Home:0,End:s.end,ArrowLeft:frame-1,ArrowRight:frame+1} as Record<string,number>)[e.key]
      if(f!==undefined){e.preventDefault();seek(f)}
    }
    addEventListener('keydown',key)
    return ()=>removeEventListener('keydown',key)
  })
  async function finish(apply:boolean,next=close){
    if(closing.current||apply&&(!ready||disabled))return
    closing.current=true
    wait(true)
    play(false)
    if(apply&&submit&&!await submit()||active.current&&!await request({kind:'close',apply})){
      closing.current=false
      wait(false)
      return
    }
    active.current=false
    next()
  }
  const cancel=()=>void finish(false)
  const preview=<div className="tool-preview" data-tool={tool}>
    <div className="preview-heading">
      <span>{t('プレビュー','Preview')}</span>
      <span className="spring"/>
      {compare&&<button disabled={!ready||busy} aria-pressed={original} title={original?t('変更後を表示','Show changes'):t('変更前を表示','Show original')} onClick={()=>{
        void request({kind:'original',visible:!original}).then(ok=>{if(ok)before(!original)})
      }}>{t('変更前','Original')}</button>}
    </div>
    <div className="preview-frame">
      <div className="preview-surface" ref={surface} style={{aspectRatio:s.size.join('/'),width:'min(100cqw, '+100*s.size[0]/Math.max(1,s.size[1])+'cqh)'}}>
        {ready&&!original&&overlay}
      </div>
    </div>
    {video&&<div className="preview-transport">
      <Btn icon="left" disabled={!ready||!frame} tip={t('1フレーム戻る','Previous frame')} onClick={()=>seek(frame-1)}/>
      <Btn icon={playing?'stop':'play'} solid tip={playing?t('停止','Stop'):t('再生','Play')} disabled={!ready||!s.end} onClick={toggle}/>
      <Btn icon="right" disabled={!ready||frame>=s.end} tip={t('1フレーム進む','Next frame')} onClick={()=>seek(frame+1)}/>
      <input type="range" min={0} max={s.end} value={frame} disabled={!ready} onChange={e=>seek(+e.target.value)}
        aria-label={t('プレビューのフレーム','Preview frame')} aria-valuetext={frame+' F'}/>
      <span>{frame} F</span>
    </div>}
  </div>
  return createPortal(<context.Provider value={{frame,seek,commit:next=>void finish(true,next)}}>
    <Dialog {...dialog} close={cancel} width={tool==='quality'||tool==='paths'?944:904} preview={preview} footer={<>
      {status!=null&&<span className="spring" role="status">{status}</span>}
      <button disabled={busy} onClick={cancel}>{t('キャンセル','Cancel')}</button>
      <button className="prominent" disabled={!ready||busy||disabled} onClick={()=>void finish(true)}>{confirm??'OK'}</button>
    </>}>
      {children}
    </Dialog>
  </context.Provider>,document.body)
}
