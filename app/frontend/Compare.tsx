import {composing,editingText} from './typing'
import {invoke} from '@tauri-apps/api/core'
import {useEffect,useState} from 'react'
import {atom,t,doc,alertMsg,error,clamp,pane} from './store'
import type {Workspace} from './store'
import {Menu} from './widgets'
import type {Entry} from './widgets'

type Still={src:string,frame:number,ratio:number,split:number|null}
const shots=atom(new Map<string,Still>())
const pending=new Set<string>()
const held=atom<string|null>(null)
function assign(tab:string,image?:Still) {
  const copy=new Map(shots.get())
  const previous=copy.get(tab)
  if(previous&&previous.src!==image?.src)URL.revokeObjectURL(previous.src)
  if(image)copy.set(tab,image)
  else copy.delete(tab)
  shots.set(copy)
}
doc.listen(()=>{
  const tabs=doc.get()?.tabs
  for(const key of shots.get().keys())if(!tabs?.some(row=>row.id===key))assign(key)
  if(held.get()!==doc.get()?.tab)held.set(null)
})
async function remember(tab:string){
  if(pending.has(tab))return
  pending.add(tab)
  try{
    const bytes=await invoke<ArrayBuffer>('remember',{tab})
    if(!doc.get()?.tabs.some(x=>x.id===tab))return
    const header=new DataView(bytes)
    const frame=header.getUint32(0,true),ratio=header.getUint32(4,true)/header.getUint32(8,true)
    const src=URL.createObjectURL(new Blob([new Uint8Array(bytes,12)],{type:'image/png'}))
    assign(tab,{src,frame,ratio,split:shots.get().get(tab)?.split??null})
    if(doc.get()?.tab===tab)alertMsg.set(frame+' F　'+t('比較元に設定しました。F5を押している間、比較元の画像を表示します。','Reference frame saved. Hold F5 to view it.'))
  }catch(e){error(e)}finally{pending.delete(tab)}
}
export function compareItems(s:Workspace):Entry[]{
  const tab=s.tab,current=shots.get().get(tab)
  return [
    {label:t('比較元に設定','Remember frame'),shortcut:'Shift+F5',disabled:!s.preview.ready,run:()=>remember(tab)},
    {label:t('左右比較','Split comparison'),checked:current?.split!=null,disabled:!current,
      run:()=>current&&assign(tab,{...current,split:current.split==null?.5:null})},
    {label:t('比較元を消去','Clear reference'),disabled:!current,run:()=>assign(tab)},
    {label:t('色と白飛びを確認…','Inspect color and clipping…'),disabled:!s.preview.ready,
      keywords:'RGB PNG ヒストグラム スポイト 黒つぶれ 色比較 histogram eyedropper shadows highlights',
      run:()=>pane.set('color-inspector')}
  ]
}
export function useComparison(tab:string){
  const reference=shots.use().get(tab)
  useEffect(()=>{
    function press(e:KeyboardEvent){
      if(composing(e)||editingText(e.target)||e.key!=='F5'||e.ctrlKey||e.altKey||e.metaKey)return
      e.preventDefault()
      if(e.repeat||document.querySelector('.popup,[role=dialog]'))return
      if(e.shiftKey){void remember(tab);return}
      if(shots.get().has(tab))held.set(tab)
      else alertMsg.set(t('Shift＋F5を押すと、現在の画像を比較元に設定できます。','Press Shift+F5 to set this frame as the reference.'))
    }
    function release(e:KeyboardEvent){if(e.key==='F5')held.set(null)}
    function blur(){held.set(null)}
    addEventListener('keydown',press,true);addEventListener('keyup',release);addEventListener('blur',blur)
    return ()=>{removeEventListener('keydown',press,true);removeEventListener('keyup',release);removeEventListener('blur',blur);blur()}
  },[tab])
  return reference
}
export function CompareMenu({s}:{s:Workspace}){
  const ref=shots.use().get(s.tab)
  return <Menu items={compareItems(s)} tip={t('F5を押している間、比較元を表示','Hold F5 to view the reference')} className={ref?.split!=null?'comparing':''}>
    {t('比較','Compare')}{ref?' '+ref.frame+' F':''}
  </Menu>
}
export function Reference({s}:{s:Workspace}){
  const ref=shots.use().get(s.tab)
  const show=held.use()===s.tab
  if(!s.preview.ready||!ref||(!show&&ref.split==null))return null
  return <Frame key={ref.src} reference={ref} tab={s.tab} show={show} ratio={s.size[0]/s.size[1]}/>
}
function Frame({reference:r,tab,show,ratio}:{reference:Still,tab:string,show:boolean,ratio:number}){
  const [drag,setDrag]=useState<number>()
  const at=show?1:drag??r.split??.5
  function move(n:number){assign(tab,{...r,split:clamp(n,.01,.99)})}
  const left=(at*100)+'%'
  return <div className="compare-frame">
    <div style={{clipPath:'inset(0 '+(100-100*at)+'% 0 0)'}}>
      <img alt="" draggable={false} src={r.src} style={{objectFit:Math.abs(ratio-r.ratio)<.001?'fill':'contain'}}/>
      <span>{t('比較元','Reference')}　{r.frame} F</span>
    </div>
    {!show&&<button className="compare-grip" role="slider" aria-valuemin={1} aria-valuemax={99} aria-valuenow={Math.round(at*100)}
      title={t('境界線を左右にドラッグします。ダブルクリックすると中央に戻ります。','Drag the divider left or right. Double-click to center it.')}
      aria-label={t('左右比較の境界','Split position')} style={{left}}
      onKeyDown={e=>{
        if(composing(e))return
        if(e.key==='ArrowLeft'||e.key==='ArrowRight'){e.preventDefault();e.stopPropagation();move(at+(e.key==='ArrowLeft'?-.01:.01))}
      }}
      onPointerDown={e=>{if(!e.button)e.currentTarget.setPointerCapture(e.pointerId)}}
      onPointerMove={e=>{
        if(!e.currentTarget.hasPointerCapture(e.pointerId))return
        const b=e.currentTarget.parentElement!.getBoundingClientRect()
        setDrag(clamp((e.clientX-b.left)/b.width,.01,.99))
      }}
      onLostPointerCapture={()=>{if(drag!=null){move(drag);setDrag(undefined)}}}
      onDoubleClick={()=>move(.5)}><i>‹　›</i></button>}
  </div>
}
