import {commandKey} from './platform'
import {useLayoutEffect,useEffect,useRef,useState} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {playhead,send,t,clamp,error,burst,shared,isLight} from './store'
import type {Workspace,Args} from './store'
import {Btn,Menu,NumberBox,Icon,useBounds} from './widgets'
import './audio.css'

export const showWave=shared('waveform',true)
export function sound(kind:string,params:Args={}){return send('audio',{command:{kind,...params}})}
const gain=burst((r:{gain:number,tab:string})=>send('audio',{command:{kind:'volume',gain:r.gain}},r.tab))
export function AudioTrack({s,start,end,margin,wheel}:{s:Workspace,start:number,end:number,margin:number,
  wheel:(dx:number,dy:number,ctrl:boolean,shift:boolean,mx:number)=>void}){
  const track=s.audio
  const light=isLight.use()
  const waveform=showWave.use()
  const [node,{w,h}]=useBounds<HTMLDivElement>()
  const canvas=useRef<HTMLCanvasElement>(null)
  const cursor=useRef<HTMLDivElement>(null)
  const [controls,toggle]=useState(false)
  const [peak,store]=useState<[number,number][]>([])
  const drag=useRef<{x:number,offset:number,start:number}|null>(null)
  const [offset,set]=useState<number|null>(null)
  const width=Math.max(1,w-2*margin),dx=width/Math.max(1,end-start)
  useEffect(()=>{
    let stop=false
    if(!track.ready||!waveform){store([]);return}
    const id=requestAnimationFrame(()=>{
      void invoke<[number,number][]>('perform',{tab:s.tab,action:{op:'wave',left:start,span:end-start,width}})
        .then(data=>{if(!stop)store(data)}).catch(e=>{if(!stop)error(e)})
    })
    return ()=>{stop=true;cancelAnimationFrame(id)}
  },[waveform,track.ready,track.revision,s.tab,start,end,width,track.offset])
  useLayoutEffect(()=>{
    const el=canvas.current
    if(!el||!track.name||!w||!h)return
    const pixelW=Math.floor(w*devicePixelRatio),pixelH=Math.floor(h*devicePixelRatio)
    if(el.width!==pixelW)el.width=pixelW
    if(el.height!==pixelH)el.height=pixelH
    const c=el.getContext('2d')!
    c.setTransform(devicePixelRatio,0,0,devicePixelRatio,0,0)
    c.clearRect(0,0,w,h)
    c.fillStyle=getComputedStyle(el).getPropertyValue(track.muted?'--faint':'--wave')
    const delta=(offset??track.offset)-track.offset
    const x0=margin+dx*(track.offset+delta-start)
    const span=track.duration*30*dx
    c.globalAlpha=.11;c.fillRect(x0,0,span,h)
    c.globalAlpha=.55;c.fillRect(x0,h/2,span,1);c.globalAlpha=1
    const step=width/Math.max(1,peak.length)
    if(waveform)peak.forEach(([lo,hi],i)=>{
      const x=margin+step*i+dx*delta
      c.fillRect(x,h/2-hi*h*.46,Math.max(1,step),Math.max(.5,(hi-lo)*h*.46))
    })
    const line=()=>{if(cursor.current)cursor.current.style.transform='translateX('+Math.round(margin+(playhead.get()-start)*dx)+'px)'}
    line()
    return playhead.listen(line)
  },[track.name,track.muted,track.offset,track.duration,light,waveform,peak,w,h,width,dx,margin,start,offset])
  const name=track.loading?t('読み込み中…','Loading…'):track.name||t('音声を読み込む…','Open audio…')
  return <div className={'sound-track '+(track.name&&waveform?'loaded':'')}>
    <div className="sound-row">
      <Btn tip={name} icon="volume" className="source" active={!!track.name&&controls}
        onClick={()=>track.name?toggle(!controls):sound('open')}><span className="text">{name}</span></Btn>
      {track.name&&<>
        <Btn tip={t('ミュート','Mute')} icon={track.muted?'mute':'audio'} active={track.muted} onClick={()=>sound('mute')}/>
        <Menu tip={t('音声の設定','Audio controls')} icon="more" arrow={false} items={[
          {label:t('音声を差し替え…','Replace audio…'),run:()=>sound('open')},
          {label:t('波形を表示','Show waveform'),checked:waveform,run:()=>showWave.set(!waveform)},
          {label:t('音声に再生範囲を合わせる','Fit range to audio'),disabled:!track.ready||!track.range,run:()=>sound('range')},
          {label:t('時刻の移動中に試聴','Audition while scrubbing'),checked:track.audition,run:()=>sound('audition')},
          '',{label:s.project.active===0&&s.project.scenes.some(a=>a.audio)?t('シーンの音声に戻す','Use scene audio'):t('音声を外す','Remove audio'),disabled:track.assembled,run:()=>sound('clear')}
        ]}/>
      </>}
    </div>
    <div ref={node} className="wave" data-active={!!track.name}>
      {track.name?<><canvas ref={canvas} title={t('ドラッグで音声の位置を調整','Drag to align audio')}
        onPointerDown={e=>{
          if(e.button!==0)return
          drag.current={x:e.clientX,offset:track.offset,start:e.clientX-e.currentTarget.getBoundingClientRect().x}
          e.currentTarget.setPointerCapture(e.pointerId)
        }}
        onPointerMove={e=>{
          const d=drag.current
          if(d)set(clamp(d.offset+Math.round((e.clientX-d.x)/dx),-1e6,1e6))
        }}
        onPointerUp={e=>{
          const d=drag.current
          if(!d)return
          if(offset!==null&&offset!==d.offset)void sound('offset',{frames:offset})
          else toggle(!controls)
          set(null);drag.current=null
        }} onPointerCancel={()=>{drag.current=null;set(null)}}
        onWheel={e=>wheel(e.deltaX,e.deltaY,commandKey(e)||e.altKey,e.shiftKey,e.clientX-e.currentTarget.getBoundingClientRect().x)}/>
        <div ref={cursor} className="wave-time"/>
        {offset!==null&&<span className="badge">{offset} F</span>}
      </>:<span className="faint">{t('WAV・MP3・FLAC など','WAV, MP3, FLAC and more')}</span>}
    </div>
    {track.name&&controls&&<div className="strip sound-controls">
      <span>{t('開始','Start')}</span>
      <NumberBox label={t('開始フレーム','Start frame')} v={track.offset} onSet={frames=>sound('offset',{frames})}/> F
      <span>{t('試聴音量','Preview volume')}</span>
      <input type="range" aria-label={t('試聴音量','Preview volume')} min={0} max={100} value={Math.round(track.gain*100)}
        onChange={e=>gain({gain:+e.target.value/100,tab:s.tab})}/>
      <span>{Math.round(track.gain*100)}%</span>
      <Btn active={track.audition} tip={t('目盛りのドラッグ中に音声を再生','Audition during scrubbing')} onClick={()=>sound('audition')}>{t('スクラブ試聴','Scrub audio')}</Btn>
      <Btn tip={t('音声に再生範囲を合わせる','Fit range to audio')+(track.rangeLabel?'   '+track.rangeLabel:'')} disabled={!track.ready||!track.range} onClick={()=>sound('range')}>{t('音声に合わせる','Fit to audio')}</Btn>
      <span className="spring"/><span className="faint">{track.format}　{track.hz/1000} kHz　{track.duration.toFixed(2)} s</span>
      <Btn icon="close" tip={t('設定を閉じる','Close controls')} onClick={()=>toggle(false)}/>
    </div>}
  </div>
}
