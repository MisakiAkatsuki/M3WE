import {useLayoutEffect,useRef,useState} from 'react'
import {Dialog} from './Panel'
import {navigation,trackpadDefaults} from './gestures'
import type {ScrollMode,Trackpad,TrackpadAction} from './gestures'
import {isMac} from './platform'
import {pane,send,t} from './store'
import type {Workspace} from './store'
import './trackpad.css'

const actions=['pan','orbit','zoom'] as const
const title=()=>t('トラックパッドの設定','Trackpad settings')
const modifier=()=>isMac?'Option':'Alt'
function label(action:TrackpadAction){
  return action==='pan'?t('平行移動','Pan'):action==='orbit'?t('視点を回転','Orbit'):t('ズーム','Zoom')
}
export function trackpadItem(){
  return {label:title()+'…',run:()=>pane.set('trackpad')}
}
export function gestureHint({scrollMode,trackpad:p}:Workspace['prefs']){
  const plain=label(scrollMode==='auto'?p.twoFinger:scrollMode)
  const alt=label(p.modified)
  const pinch=p.pinch?t('ピンチでズーム。','Pinch to zoom. '):''
  return pinch+t('2本指で'+plain+'。'+modifier()+'＋2本指で'+alt+'。Shift＋ホイールで平行移動。',
    'Drag with two fingers to '+plain.toLowerCase()+'. Hold '+modifier()+' and drag to '+alt.toLowerCase()+'. Shift+wheel pans.')
}

// The test area consumes exactly the same gesture stream as the work view.
// It deliberately has no editor command target.
function Sample({mode,options}:{mode:ScrollMode,options:Trackpad}){
  const pad=useRef<HTMLDivElement>(null)
  const [output,show]=useState('')
  useLayoutEffect(()=>{
    show('')
    return navigation(pad.current!,mode,async(op,args)=>{
      const vector=(x:number)=>x>0?'+'+x.toFixed(1):x.toFixed(1)
      if(op==='orbit')show(label(args.middle?'pan':'orbit')+'　X '+vector(Number(args.dx))+'　Y '+vector(Number(args.dy)))
      else show(label('zoom')+'　'+(op==='magnify'?'× '+Number(args.ratio).toFixed(3):vector(Number(args.change))))
      return true
    },options)
  },[mode,options])
  return <div className="pad-sample" ref={pad}>
    <b>{output||t('ここで操作を試せます','Try a gesture here')}</b>
    <small>{t('作品の視点は変わりません。','The project view stays in place.')}</small>
  </div>
}

export function TrackpadPanel({s}:{s:Workspace}){
  const [mode,setMode]=useState(s.prefs.scrollMode)
  const [options,update]=useState(s.prefs.trackpad)
  const [saving,setSaving]=useState(false)
  const close=()=>{if(!saving)pane.set(null)}
  async function save(){
    if(saving)return
    setSaving(true)
    try{
      if(await send('scrollMode',{mode,trackpad:options},null)&&pane.get()==='trackpad')pane.set(null)
    }finally{setSaving(false)}
  }
  function assignment(key:'twoFinger'|'modified',caption:string){
    const forced=key==='twoFinger'&&mode!=='auto'
    return <label className="pad-assign">{caption}
      <select disabled={forced} value={forced?mode:options[key]} onChange={e=>update({...options,[key]:e.currentTarget.value})}>
        {actions.map(action=><option key={action} value={action}>{label(action)}</option>)}
      </select>
    </label>
  }
  function tuning(action:TrackpadAction){
    const name=action==='orbit'?t('視点の回転','Orbit'):label(action)
    const speed=action==='pan'?'panSpeed':action==='orbit'?'orbitSpeed':'zoomSpeed'
    const reverse=action==='pan'?'reversePan':action==='orbit'?'reverseOrbit':'reverseZoom'
    return <div key={action} className="pad-tune">
      <span>{name}</span>
      <input type="range" min={25} max={250} step={5} value={options[speed]}
        aria-label={name+t('の速さ',' speed')} aria-valuetext={options[speed]+'%'}
        onChange={e=>update({...options,[speed]:e.currentTarget.valueAsNumber})}/>
      <output>{options[speed]}%</output>
      <label><input type="checkbox" checked={options[reverse]} aria-label={t(name+'の向きを反転','Reverse '+name.toLowerCase())}
        onChange={e=>update({...options,[reverse]:e.currentTarget.checked})}/>{t('反転','Reverse')}</label>
    </div>
  }
  return <Dialog title={title()} className="trackpad" width={496} close={close}
    footer={<>
      <button disabled={saving} onClick={()=>{setMode('auto');update(trackpadDefaults)}}>{t('初期設定に戻す','Restore defaults')}</button>
      <span className="spring"/>
      <button disabled={saving} onClick={close}>{t('キャンセル','Cancel')}</button>
      <button disabled={saving} className="prominent" onClick={save}>OK</button>
    </>}>
    <label className="pad-assign">{t('スクロール操作','Scroll controls')}
      <select value={mode} onChange={e=>setMode(e.currentTarget.value as ScrollMode)}>
        <option value="auto">{t('自動判定','Automatic')}</option>
        <option value="pan">{t('常に平行移動','Always pan')}</option>
        <option value="zoom">{t('常にズーム','Always zoom')}</option>
      </select>
    </label>
    <p>{mode==='auto'?t('マウスホイールはズーム、Shift＋ホイールは平行移動です。','The mouse wheel zooms. Shift+wheel pans.'):
      t('2本指とホイールを別々に使うには「自動判定」を選びます。','Choose Automatic to assign two fingers separately from the wheel.')}</p>
    <section>
      {assignment('twoFinger',t('2本指のドラッグ','Two-finger drag'))}
      {assignment('modified',modifier()+t('＋2本指のドラッグ',' + two-finger drag'))}
      <label><input type="checkbox" checked={options.pinch}
        onChange={e=>update({...options,pinch:e.currentTarget.checked})}/>{t('ピンチでズーム','Pinch to zoom')}</label>
    </section>
    <section><strong>{t('速さと向き','Speed and direction')}</strong>{actions.map(tuning)}</section>
    <Sample mode={mode} options={options}/>
  </Dialog>
}
