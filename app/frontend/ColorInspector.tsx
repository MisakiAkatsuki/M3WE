import {invoke} from '@tauri-apps/api/core'
import {memo,useEffect,useMemo,useRef,useState} from 'react'
import type {KeyboardEvent,PointerEvent} from 'react'
import {Dialog} from './Panel'
import {displayColors} from './Quality'
import {clamp,pane,t,type Workspace} from './store'
import {difference,histogram,pixel,referencePoint,unpack,warningMask,within,type Frame,type Point} from './colorAnalysis'
import './color-inspector.css'

const format=(value:number)=>value.toLocaleString('en-US')
const dimensions=(f:Frame)=>f.width+' × '+f.height
const hex=(rgba:Uint8Array)=>'#'+Array.from(rgba.subarray(0,3),c=>c.toString(16).padStart(2,'0')).join('').toUpperCase()

const Proof=memo(function Proof({frame}:{frame:Frame}){
  const ref=useRef<HTMLImageElement>(null)
  useEffect(()=>{
    const url=URL.createObjectURL(frame.proof)
    ref.current!.src=url
    return ()=>URL.revokeObjectURL(url)
  },[frame])
  return <img ref={ref} draggable={false} alt=""/>
})

const Mask=memo(function Mask({frame,limit,high,low}:{frame:Frame,limit:number,high:boolean,low:boolean}){
  const ref=useRef<HTMLCanvasElement>(null)
  useEffect(()=>{
    const view=ref.current!,ctx=view.getContext('2d')
    if(!ctx)return
    const {width,height,data}=warningMask(frame,limit,high,low)
    view.width=width;view.height=height
    ctx.putImageData(new ImageData(data,width,height),0,0)
  },[frame,limit,high,low])
  return <canvas ref={ref} aria-hidden="true"/>
})

const Histogram=memo(function Histogram({channels}:{channels:Uint32Array[]}){
  const peak=Math.log1p(Math.max(1,...channels.map(c=>Math.max(...c))))
  return <div className="ci-histogram">
    <div className="ci-line"><strong>{t('RGBヒストグラム','RGB histogram')}</strong>
      <span>{t('対数目盛','Log scale')}</span></div>
    <svg viewBox="0 0 256 84" preserveAspectRatio="none" aria-hidden="true">
      <path stroke="#ffffff25" fill="none" d="M64 0v84M128 0v84M192 0v84M0 42h256"/>
      {channels.map((counts,i)=>{
        const y=Array.from(counts,n=>82-80*Math.log1p(n)/peak)
        const d=y.map((v,x)=>(x?'L':'M')+(x+.5)+' '+v.toFixed(2)).join(' ')
        const color=['#ff6269','#63e286','#528dff'][i]
        return <path key={i} d={d+' V84 H.5 Z'} stroke={color} strokeWidth="1" fill={color} fillOpacity=".2"/>
      })}
    </svg>
    <div className="ci-line"><span>0</span><span>128</span><span>255</span></div>
  </div>
})

function Sample({name,rgba}:{name:string,rgba?:Uint8Array}){
  return <div className="ci-sample">
    <span>{name}</span>
    {rgba?<><i style={{backgroundColor:hex(rgba)}} aria-hidden="true"/><b>{hex(rgba)}</b>
      {Array.from(rgba,(v,i)=><span key={i}>{v}</span>)}</>:<span className="ci-empty">—</span>}
  </div>
}

function Warning({high,count,total,bound,on,change}:{
  high:boolean,count:number,total:number,bound:number,on:boolean,change:(v:boolean)=>void
}){
  const pct=total?100*count/total:0
  const percent=pct>0&&pct<.01?'<0.01%':pct.toFixed(2)+'%'
  return <label className="ci-warning">
    <input type="checkbox" checked={on} onChange={e=>change(e.target.checked)}/>
    <i className={high?'ci-high':'ci-low'}/>
    {high?t('白飛び','Highlights'):t('黒つぶれ','Shadows')}
    <span>{(high?'≥ ':'≤ ')+bound}</span><b>{format(count)}　{percent}</b>
  </label>
}

function Inspector({frame:f,png,split,setSplit}:{frame:Frame,png?:Frame,split:number,setSplit:(at:number)=>void}){
  const picker=useRef<HTMLDivElement>(null)
  const [high,setHigh]=useState(false),[low,setLow]=useState(false),[limit,setLimit]=useState(5)
  const [hold,lock]=useState(false),[point,setPoint]=useState<Point>()
  const at=point?within(f,point.x,point.y):within(f,f.width/2,f.height/2)
  const match=png&&referencePoint(f,png,at)
  const counts=useMemo(()=>histogram(f),[f])
  const delta=useMemo(()=>png&&difference(f,png),[f,png])
  const left=split*100+'%'
  function showPeak(){
    if(!delta?.at)return
    lock(true);setPoint(delta.at)
    const x=(delta.at.x+.5)/f.width
    if(Math.abs(x-split)<.08)setSplit(x>.5 ? .25 : .75)
    picker.current?.focus({preventScroll:true})
  }
  function pick(e:PointerEvent<HTMLDivElement>){
    const r=e.currentTarget.getBoundingClientRect()
    return within(f,(e.clientX-r.left)*f.width/r.width,(e.clientY-r.top)*f.height/r.height)
  }
  function move(e:KeyboardEvent){
    if(e.altKey||e.ctrlKey||e.metaKey)return
    const step=e.shiftKey?10:1
    const dx=e.key==='ArrowLeft'?-step:e.key==='ArrowRight'?step:0
    const dy=e.key==='ArrowUp'?-step:e.key==='ArrowDown'?step:0
    if(dx||dy){setPoint(within(f,at.x+dx,at.y+dy));lock(true)}
    else if(e.key===' '||e.key==='Enter')lock(!hold)
    else return
    e.preventDefault();e.stopPropagation()
  }
  return <div className="ci-grid">
    <div className="ci-preview">
      <div className="ci-matte">
        <div className="ci-frame" style={{width:'min(100cqw, '+(100*f.width/f.height)+'cqh)',aspectRatio:f.width+' / '+f.height}}>
          <div className="ci-picker" ref={picker} tabIndex={0} role="button" aria-pressed={hold}
            aria-label={t('スポイト。矢印キーで移動、スペースキーで固定または解除','Eyedropper. Move with arrows. Press Space to pin or unpin.')}
            onPointerMove={e=>{if(!hold&&!e.buttons)setPoint(pick(e))}}
            onPointerDown={e=>{if(!e.button){setPoint(pick(e));lock(!hold);e.currentTarget.focus({preventScroll:true})}}}
            onKeyDown={move}>
            <Proof frame={f}/>
            {(high||low)&&<Mask frame={f} high={high} low={low} limit={limit}/>}
            {png&&<div className="ci-reference" style={{clipPath:'inset(0 '+(100-100*split)+'% 0 0)'}}><Proof frame={png}/></div>}
            <i className="ci-probe" style={{left:(at.x+.5)/f.width*100+'%',top:(at.y+.5)/f.height*100+'%'}}/>
          </div>
          {png&&<button className="ci-grip" role="slider" aria-label={t('左がPNG、右が現在の画像','PNG on the left, current frame on the right')}
            aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(split*100)} style={{left}}
            title={t('ドラッグで比較。ダブルクリックで中央に戻します。','Drag to compare. Double-click to center.')}
            onKeyDown={e=>{
              if(e.key==='Home')setSplit(0)
              else if(e.key==='End')setSplit(1)
              else if(e.key==='ArrowLeft'||e.key==='ArrowRight')setSplit(clamp(split+(e.key==='ArrowLeft'?-.01:.01),0,1))
              else return
              e.preventDefault();e.stopPropagation()
            }}
            onPointerDown={e=>{if(!e.button)e.currentTarget.setPointerCapture(e.pointerId)}}
            onPointerMove={e=>{
              if(!e.currentTarget.hasPointerCapture(e.pointerId))return
              const box=e.currentTarget.parentElement!.getBoundingClientRect()
              setSplit(clamp((e.clientX-box.left)/box.width,0,1))
            }} onDoubleClick={()=>setSplit(.5)}><i>‹ ›</i></button>}
        </div>
      </div>
      <div className="ci-line ci-captions">
        {png&&<span>{t('左','Left')}　PNG　{dimensions(png)}</span>}
        <strong>{png?t('右　','Right　'):''}{t('現在','Current')}　{f.frame} F　{dimensions(f)}</strong>
      </div>
      <div className="ci-compare" role="status">
        {!png?t('書き出したPNGを開くと、左右に並べて比較できます。','Open an exported PNG to compare it with this frame.'):
          delta===null?t('画像サイズが異なるため、位置を合わせた目視比較のみです。','Sizes differ. The PNG is fitted for visual comparison only.'):
          delta?.changed?<><div className="ci-line">
            <span>{t('RGBAが異なる画素　','Different RGBA pixels　')+format(delta.changed)+t('　最大差　','　Max difference　')+delta.peak}</span>
            <button onClick={showPeak}>{t('最大差の位置へ','Show largest difference')}</button>
          </div>
          <p>{t('同じフレームでも、カメラ、テクスチャの縮小補間、GPUでのモデル変形などで差が出ることがあります。','The camera, texture filtering and GPU deformation can affect the result even at the same frame.')}</p></>:
          t('すべての画素が一致しました。','All pixels match.')}
      </div>
    </div>
    <div className="ci-tools">
      <div className="ci-line"><strong>{t('スポイト','Eyedropper')}</strong>
        <span>X {at.x}　Y {at.y}</span>
        <button onClick={()=>lock(!hold)} aria-pressed={hold}>{hold?t('固定を解除','Unpin'):t('固定','Pin')}</button>
      </div>
      <div className="ci-readout">
        <div className="ci-sample"><span/><span/><span/><span>R</span><span>G</span><span>B</span><span>A</span></div>
        <Sample name={t('現在','Now')} rgba={pixel(f,at)}/>
        {png&&<Sample name="PNG" rgba={match?pixel(png,match):undefined}/>}
      </div>
      <p>{t('クリックで位置を固定します。矢印キーで1画素ずつ移動できます。','Click to pin a sample. Use the arrow keys to move one pixel at a time.')}</p>
      <Histogram channels={counts.channels}/>
      <div className="ci-line"><strong>{t('警告表示','Clipping overlay')}</strong>
        <select aria-label={t('警告のしきい値','Clipping thresholds')} value={limit} onChange={e=>setLimit(+e.target.value)}>
          {[0,5,15].map(n=><option key={n} value={n}>{255-n} / {n}</option>)}
        </select>
      </div>
      <Warning high count={counts.bright[255-limit]} total={counts.total} bound={255-limit} on={high} change={setHigh}/>
      <Warning high={false} count={counts.dark[limit]} total={counts.total} bound={limit} on={low} change={setLow}/>
      <p>{t('集計と警告は現在の画像が対象です。完全に透明な画素を除き、RGBすべてがしきい値に達した箇所を示します。','Counts and warnings use the current frame. All three channels must reach the threshold. Fully transparent pixels are excluded.')}</p>
    </div>
  </div>
}

export function ColorInspector({s}:{s:Workspace}){
  const [frame,setFrame]=useState<Frame>(),[png,setPng]=useState<Frame>()
  const [split,setSplit]=useState(.5)
  const [busy,setBusy]=useState(true),[problem,warn]=useState('')
  const request=useRef(0)
  const profile=s.quality.profile
  const view=s.project.active===0?t('シーケンス','Sequence'):
    s.library?.preview!=null?t('プリセット','Preset'):
    s.dialogue&&s.faceLens!==2?t('表情確認','Expression preview'):
    s.camera||s.dialogue||s.compositeOpen?t('カメラ','Camera'):t('操作ビュー','Work view')
  async function read(reference:boolean){
    const id=++request.current
    setBusy(true);warn('')
    try{
      const inspect=reference?{kind:'png',profile,english:s.english}:{kind:'frame'}
      const bytes=await invoke<ArrayBuffer>('remember',{tab:s.tab,inspect})
      if(id!==request.current||!bytes.byteLength)return
      const next=unpack(bytes)
      if(reference){setPng(next);setSplit(.5)}
      else setFrame(next)
    }catch(e){
      if(id===request.current)warn(String(e instanceof Error?e.message:e))
    }finally{if(id===request.current)setBusy(false)}
  }
  useEffect(()=>{
    void read(false)
    return ()=>{request.current++}
  },[])
  return <Dialog className="color-inspector" title={t('色と白飛びを確認','Inspect color and clipping')} width={990}
    footer={<>
      <button disabled={busy} onClick={()=>void read(false)}>{t('画像を更新','Refresh frame')}</button>
      <button disabled={!frame||busy} onClick={()=>void read(true)}>{t('PNGと比較…','Compare PNG…')}</button>
      {png&&<button disabled={busy} onClick={()=>{setPng(undefined);warn('')}}>{t('比較を解除','Clear PNG')}</button>}
      <span className="spring"/>
      <button data-dialog-default className="prominent" onClick={()=>pane.set(null)}>{t('閉じる','Close')}</button>
    </>}>
    <div className="ci-line ci-summary">
      <strong>{displayColors[profile]}</strong>
      <b>{view}</b>
      <span>{t('表示用の色変換を適用する前の8ビット値です。書き出す色は変わりません。','Values are 8-bit samples before display conversion. Export colors are unchanged.')}</span>
      {busy&&<span role="status">{t('読み込み中…','Loading…')}</span>}
    </div>
    {!!problem&&<div role="alert" className="warn">{problem}</div>}
    {frame&&<Inspector frame={frame} png={png} split={split} setSplit={setSplit}/>}
  </Dialog>
}
