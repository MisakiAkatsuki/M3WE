import {useEffect,useRef,useState} from 'react'
import type {PointerEvent as PE} from 'react'
import {alertMsg,clamp,clock,send,t,timecode} from './store'
import type {Workspace} from './store'
import {Menu,NumberBox} from './widgets'
import type {MenuItem} from './widgets'

const limit=1_000_000
const minimum=(s:Workspace)=>Math.max(1,s.lastKey)
const boundsHint=(s:Workspace)=>s.lastKey>0
  ?t('最終フレームは最後のキーより前には設定できません。','The scene cannot end before the last key.')+t('最短 ','Minimum ')+s.lastKey+' F'
  :t('最終フレームには1以上の値を指定してください。','Set the last frame to 1 or higher.')

function resize(s:Workspace,end:number){
  if(end<minimum(s)){alertMsg.set(boundsHint(s));return}
  if(end!==s.end)void send('length',{end},s.tab)
}
export function endAtCursor(s:Workspace){
  resize(s,Math.floor(clock.get().at))
}

// Editing the scene length and setting the playback out point are separate operations.
// Keep scrubs local until release so a drag produces a single undo step.
export function SceneEnd({s}:{s:Workspace}){
  const frame=Math.floor(clock.use().at)
  const [draft,show]=useState<number|null>(null)
  const drag=useRef<{id:number,x:number,base:number,moved:boolean}|null>(null)
  const min=minimum(s)
  const label=t('最終フレーム','Last frame')
  const help=t('クリックして数値を入力するか、左右にドラッグして変更します。Shiftを押しながらドラッグすると微調整できます。','Click to type a value or drag horizontally to change it. Hold Shift while dragging for finer control.')
  const cancel=()=>{drag.current=null;show(null)}
  useEffect(()=>{
    if(draft===null)return
    function escape(e:KeyboardEvent){
      if(e.key!=='Escape')return
      e.preventDefault()
      cancel()
    }
    window.addEventListener('keydown',escape,true)
    return ()=>window.removeEventListener('keydown',escape,true)
  },[draft!==null])

  function begin(e:PE<HTMLDivElement>){
    if(e.button!==0||!e.isPrimary||drag.current)return
    const input=e.currentTarget.querySelector('input')!
    if(e.target===input&&document.activeElement===input)return // keep normal selection while typing
    e.preventDefault()
    if(document.activeElement instanceof HTMLElement)document.activeElement.blur()
    e.currentTarget.setPointerCapture(e.pointerId)
    drag.current={id:e.pointerId,x:e.clientX,base:s.end,moved:false}
  }
  function slide(e:PE<HTMLDivElement>,finish=false){
    const p=drag.current
    if(!p||p.id!==e.pointerId)return
    const dx=e.clientX-p.x
    if(Math.abs(dx)>=3)p.moved=true
    const raw=p.base+Math.round(dx/(e.shiftKey?6:1))
    const end=clamp(raw,min,limit)
    if(!finish){if(p.moved)show(end);return}
    cancel()
    if(p.moved){
      if(p.base!==s.end)return
      if(raw<min&&end===s.end)alertMsg.set(boundsHint(s))
      else resize(s,end)
    }
    else{
      const input=e.currentTarget.querySelector('input')!
      input.focus({preventScroll:true})
      input.select()
    }
  }
  const fit=(name:string,n:number,run=()=>resize(s,n),shortcut?:string)=>({
    label:name+'　'+n+' F',shortcut,disabled:n<min||n===s.end,
    hint:n<min?boundsHint(s):timecode(n),run
  })
  const audio=s.audio.ready?s.audio.range?.[1]:undefined
  const items:MenuItem[]=[
    t('最終フレームを合わせる','Set last frame to'),
    fit(t('現在位置','Playhead'),frame,()=>endAtCursor(s),'Shift+N'),
    fit(t('再生範囲の末尾','Playback end'),s.range[1]),
    ...(s.lastKey>0?[fit(t('最後のキー','Last key'),s.lastKey)]:[]),
    ...(audio!=null?[fit(t('音声の末尾','Audio end'),audio)]:[]),
    '',
    ...[1,5].map(sec=>({label:sec+t('秒延長',' s longer')+'　+'+sec*30+' F',
      disabled:s.end+sec*30>limit,run:()=>resize(s,s.end+sec*30)}))
  ]
  return <div className="scene-end" role="group" aria-label={label}>
    <div className="end-value" data-dragging={draft!==null} title={label+'　'+help}
      onPointerDown={begin} onPointerMove={e=>slide(e)} onPointerUp={e=>slide(e,true)}
      onPointerCancel={cancel} onLostPointerCapture={cancel}>
      <span className="end-label">{label}</span>
      <NumberBox label={label} tip={help} min={1} max={limit} v={draft??s.end} onSet={end=>resize(s,end)}/>
      <span className="end-unit">F</span>
    </div>
    <Menu tip={t('最終フレームを合わせる・延長する','Set or extend the last frame')} items={items}/>
  </div>
}
