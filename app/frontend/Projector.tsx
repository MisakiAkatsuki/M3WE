import {composing} from './typing'
import type {Workspace} from './store'
import {t,clock,timecode,send} from './store'
import type {Entry} from './widgets'

// An output-only WebView shares the editor clock. Keep it transparent so only
// the device surface is visible, with no editing tools or navigation chrome.
export function initOutput(){
  document.documentElement.classList.add('output-window')
  const run=(item:string)=>send('screen',{item},null)
  addEventListener('dblclick',()=>run('fullscreen'))
  addEventListener('keydown',e=>{
    if(e.repeat||e.ctrlKey||e.altKey||e.metaKey||composing(e))return
    if(e.key==='Escape')void run('escape')
    else if(e.key==='F11')void run('fullscreen')
    else if(e.code==='Space')void send('play',{},null)
    else return
    e.preventDefault()
  })
}
export function monitorItems(s:Workspace):Entry[]{
  return [
    {label:t('出力カメラを別窓で表示','Camera output window'),icon:'pop',checked:!!s.projector&&!s.projector.full,run:()=>send('screen',{item:'window'})},
    {label:t('出力カメラを全画面表示','Full-screen camera output'),icon:'full',checked:!!s.projector?.full,run:()=>send('screen',{item:'fullscreen'})},
    {label:t('出力の別窓を常に手前に表示','Keep output on top'),icon:'pin',checked:!!s.projector?.pin,disabled:!s.projector,run:()=>send('screen',{item:'pin'})}
  ]
}
export function Overlay({s}:{s:Workspace}){
  const {at,playing,rate}=clock.use(),o=s.prefs.overlay
  return <>
    {(o.frame||o.time||o.fps&&playing)&&<div className="info-digits">
      {o.frame&&<b>{Math.floor(at)} F</b>}
      {o.time&&<span>{timecode(at)}</span>}
      {o.fps&&playing&&<span className="measured">{rate==null?t('計測中…','Measuring…'):(t('実測 ','Actual ')+rate.toFixed(1)+' fps')}</span>}
    </div>}
    {o.counts&&<div className="info-counts">{[t('頂点','Vertices'),t('三角形','Triangles'),t('ボーン','Bones')].map((label,i)=>
      <span key={label}>{label} {s.counts[i].toLocaleString()}</span>)}</div>}
  </>
}
export function DisplayOptions({s}:{s:Workspace}){
  const options:[keyof Pick<Workspace['prefs']['overlay'],'frame'|'time'|'fps'|'counts'>,string][]=[
    ['frame',t('フレーム番号','Frame number')],['time',t('タイムコード','Timecode')],
    ['fps',t('再生中の実測 fps','Actual playback fps')],['counts',t('頂点・三角形・ボーン数','Scene counts')]]
  return <section>
    <label><input type="checkbox" checked={s.displayStats} onChange={()=>send('screen',{item:'show'})}/>
      <b>{t('プレビューに情報を表示','Preview information')}</b></label>
    <div className="display-options">{options.map(([item,label])=>
      <label key={item}><input type="checkbox" checked={s.prefs.overlay[item]} onChange={()=>send('screen',{item})}/>{label}</label>)}
    </div>
    <label><input type="checkbox" checked={s.prefs.overlay.saver} onChange={()=>send('screen',{item:'saver'})}/>
      {t('他のアプリを使用中は表示を15 fpsに制限','Limit background playback to 15 fps')}</label>
    <p>{t('音声の再生速度は変わりません。物理演算中、別ウィンドウでのプレビュー中、書き出し中はフレームレートを制限しません。','Audio plays at the original speed. The limit does not apply during physics simulation, preview in a separate window, or export.')}</p>
  </section>
}
