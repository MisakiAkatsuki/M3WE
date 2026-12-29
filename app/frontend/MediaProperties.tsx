import {useLayoutEffect,type ReactNode} from 'react'
import {objectPanel} from './Objects'
import {Grip} from './Dock'
import {Btn,Icon,NumberBox} from './widgets'
import {send,t} from './store'
import {useMedia,shots} from './Media'
import type {Shot} from './Media'
import {Inspector} from './CompositeInspector'
import {TransitionField} from './LayerFields'

export const cameraName=(index:number)=>t('カメラ ','Camera ')+(index+1)

function CameraProperties({shot:q}:{shot:Shot}){
  const {desk:d,cut,place,close}=useMedia()
  const {s}=d,all=shots(s)
  const i=all.findIndex(v=>v.start===q.start),prev=all[i-1],next=all[i+1]
  const actual=s.rig.cuts[q.start]!=null
  const moveTo=(n:number)=>d.seek({frame:n,preview:false})
  const first=prev?prev.start+1:0
  const edit=async()=>{
    const ok=await send('rig',{action:{SelectCamera:q.source}})
    if(ok){await send('rig',{action:{Look:q.source}});close()}
  }
  return <aside className="comp-inspector">
    <div className="strip comp-selection"><strong className="text">{cameraName(q.source)}</strong>
      <span className="spring"/>
      <Btn icon="left" tip={t('最初のフレーム','First frame')} onClick={()=>moveTo(q.start)}/>
      <Btn icon="right" tip={t('最後のフレーム','Last frame')} onClick={()=>moveTo(q.end)}/>
    </div>
    <div className="comp-params">
      <div className="comp-field"><span>{t('カメラ','Camera')}</span>
        <select aria-label={t('使用するカメラ','Source camera')} value={q.source} onChange={e=>place(q.start,Number(e.target.value),q.frames)}>
          {Array.from({length:s.rig.cameras},(_,n)=><option key={n} value={n}>{cameraName(n)}</option>)}
        </select>
      </div>
      <div className="comp-field"><span>{t('適用区間','Range')}</span><div className="comp-length">
        <NumberBox label={t('開始フレーム','First frame')} v={q.start} min={first} max={q.end} disabled={!actual} onSet={v=>cut(q.start,v)}/>
        <span>–</span>
        <NumberBox label={t('終了フレーム','Last frame')} v={q.end} min={q.start} max={(next?.end??s.end)-1} disabled={!next} onSet={v=>cut(next.start,v+1)}/><span>F</span>
      </div></div>
      <div className="comp-field"><span>{t('長さ','Duration')}</span><span>{q.end+1-q.start} F</span></div>
      <div className="strip">
        <Btn icon="camera" tip={t('このカメラを表示し、位置や画角を調整','Edit this camera and its lens')} onClick={edit}>{t('カメラを編集','Edit camera')}</Btn>
        <span className="spring"/>
        <Btn icon="delete" tip={t('切り替えを削除して前のカメラを延長','Remove the cut and extend the preceding camera')}
          disabled={!actual} onClick={()=>cut(q.start)}>{t('切り替えを削除','Remove cut')}</Btn>
      </div>
    </div>
    {[prev&&q,next].map(b=>b&&<div className="shot-transition" key={b.start}>
      <div className="strip comp-fx-bar">
        <strong>{cameraName((b===q?prev:q).source)} → {cameraName(b.source)}</strong><span className="spring"/>
        <Btn tip={t('切り替え位置に移動','Go to cut')} onClick={()=>moveTo(b.start)}>{b.start} F</Btn>
      </div>
      <div className="comp-params">
        <TransitionField frames={b.frames} max={b.max} change={n=>cut(b.start,b.start,n)}/>
        <span className="comp-note">{!b.max?t('同じカメラが続いています','Same camera on both sides'):b.frames?
          t('前のカメラの映像から次のカメラの映像に徐々に切り替わります。','The two camera shots blend into each other.'):t('この位置で次のカメラに切り替わります。','The camera switches immediately at this frame.')}</span>
      </div>
    </div>)}
    {all.length===1&&<p className="comp-note">{t('切り替えたい位置に移動し、「トラック」タブの「カメラ切替」で次のカメラを選びます。','Move to the cut point, then choose another camera from Switch camera in the Tracks tab.')}</p>}
  </aside>
}
export function MediaProperties({children}:{children:ReactNode}){
  const {desk,layer,shot,close}=useMedia()
  const outline=objectPanel.use()==='outline'
  useLayoutEffect(()=>{if(outline&&(layer||shot))close()},[outline,layer,shot,close])
  if(!layer&&!shot)return <>{children}</>
  return <section className="media-panel">
    <div className="strip media-head">
      <Grip panel="properties"/>
      <Icon name={shot?'camera':layer?.text?'title':'layers'} size={15}/>
      <strong className="text">{shot?t('出力カメラ','Output camera'):layer?.text?t('テキスト','Text'):t('調整レイヤー','Adjustment layer')}</strong>
      <span className="spring"/>
      {layer&&<Btn icon={layer.enabled?'visible':'hidden'} tip={layer.enabled?t('非表示','Hide'):t('表示','Show')} onClick={()=>desk.edit(layer.id,c=>c.enabled=!c.enabled)}/>}
      <Btn icon="close" tip={t('クリップの選択を解除　Esc','Deselect clip  Esc')} onClick={close}/>
    </div>
    {shot?<CameraProperties shot={shot}/>:<Inspector desk={desk} compact/>}
  </section>
}
