import {useEffect,useRef,useState} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {t} from './store'
import {Btn} from './widgets'
import './preview-dialog.css'
import './motion-preview.css'

type Props={tab:string,revision:string,source:string,actor:number,name:string,end:number}
const width=432,height=360
let nextSession=0

function problem(code:string){
  switch(code){
    case 'unbound':return t('このモデルに合うボーンやモーフがありません。','No bones or morphs match this model.')
    case 'names':return t('VMDのキーの割り当てを確認してください。','Check the VMD channel assignments.')
    case 'stale':return t('対象が変わりました。モデルを選び直してください。','The target changed. Select the model again.')
    default:return t('プレビューを描画できませんでした。','Could not render the motion preview.')
  }
}

// The import dialog keys this component by tab, model, revision and queue entry.
// Its clock is entirely local, even while the editor is reviewing overlaps.
export function MotionPreview({tab,revision,source,actor,name,end}:Props){
  const canvas=useRef<HTMLCanvasElement>(null)
  const [at,show]=useState(0),[playing,play]=useState(false)
  const [ready,loaded]=useState(false),[error,fail]=useState('')
  const transport=useRef<{seek:(frame:number)=>void,toggle:()=>void}|null>(null)

  useEffect(()=>{
    const key={tab,revision,source,actor,session:String(++nextSession)}
    const context=canvas.current!.getContext('2d')
    let closed=false,busy=false,request=0,shown=-1,wanted=0,origin=0
    function stop(){
      window.clearTimeout(request)
      request=0
      play(false)
    }
    async function draw(){
      if(busy||closed||shown===wanted)return
      busy=true
      const frame=wanted
      try{
        const bytes=await invoke<ArrayBuffer>('motion_preview',{key,frame})
        if(closed)return
        if(!context)throw Error()
        // A seek supersedes an outstanding frame. During playback present each
        // completed image, even when drawing is slower than the VMD clock.
        if(request||frame===wanted){
          context.putImageData(new ImageData(new Uint8ClampedArray(bytes),width,height),0,0)
          shown=frame
          context.canvas.dataset.frame=String(frame)
          show(frame)
          loaded(true)
        }
      }catch(e){
        if(closed)return
        stop()
        fail(String(e))
        return
      }
      busy=false
      if(shown!==wanted)void draw()
    }
    // WKWebView can suspend animation frames behind another window. Schedule
    // the next VMD boundary on the same monotonic clock as the playhead.
    function tick(){
      const now=performance.now()
      wanted=Math.min(end,Math.max(0,Math.floor((now-origin)*30/1000)))
      if(wanted===end)stop()
      else request=window.setTimeout(tick,Math.max(1,Math.ceil(origin+(wanted+1)*1000/30-now)))
      void draw()
    }
    function seek(frame:number){
      stop()
      wanted=frame
      show(frame)
      void draw()
    }
    function toggle(){
      if(request){seek(shown);return}
      if(wanted>=end)wanted=0
      origin=performance.now()-wanted*1000/30
      play(true)
      tick()
    }
    transport.current={seek,toggle}
    void draw()
    return ()=>{
      closed=true
      window.clearTimeout(request)
      transport.current=null
      void invoke('motion_preview',{key,frame:null}).catch(()=>{})
    }
  },[tab,revision,source,actor,end])

  const disabled=!ready||!!error||!end
  const label=playing?t('一時停止','Pause'):t('再生','Play')
  return <div className="motion-preview" role="group" aria-label={t('モーションのプレビュー','Motion preview')}>
    <div className="motion-heading">
      <strong>{t('プレビュー','Preview')}</strong>
      <span className="text" title={name}>{actor+1}　{name}</span>
    </div>
    <div className="motion-image" aria-busy={!ready&&!error}>
      <canvas ref={canvas} width={width} height={height} hidden={!ready||!!error} aria-label={name}/>
      {(!ready||error)&&<span role="status">{error?problem(error):t('プレビューを準備中…','Preparing preview…')}</span>}
    </div>
    <div className="motion-controls">
      <Btn icon="first" tip={t('先頭に戻る','Go to start')} disabled={disabled} onClick={()=>transport.current?.seek(0)}/>
      <Btn icon={playing?'stop':'play'} solid tip={label} active={playing} disabled={disabled}
        onClick={()=>transport.current?.toggle()}>{label}</Btn>
      <input type="range" min={0} max={end} value={at} disabled={disabled} aria-label={t('プレビューのフレーム','Preview frame')}
        onChange={e=>transport.current?.seek(e.currentTarget.valueAsNumber)}/>
      <span>{at} / {end} F</span>
    </div>
    <p>{t('VMDのみを再生します。既存のキーや物理演算は反映しません。','Plays the VMD alone, without existing keys or physics.')}</p>
  </div>
}
