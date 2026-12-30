import {useEffect,useLayoutEffect,useMemo,useRef,useState} from 'react'
import type {PointerEvent as PE,ReactNode} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {Btn,CommandStrip,NumberBox,divider,useBounds} from './widgets'
import {Grip} from './Dock'
import {clamp,doc,playhead,t,timecode} from './store'
import type {Workspace} from './store'
import {drag} from './compositeEditor'
import {composing} from './typing'
import {editProject,selectCut,SequenceInsert,SequenceTools} from './Sequence'
import type {Piece} from './Sequence'
import './cut-list.css'

// The source stays immutable while the sequence is open. Identical frames
// share an image even when a cut is duplicated or moved.
let rendering=Promise.resolve()
function useImages(s:Workspace,first:number,end:number){
  const {tab,revision}=s
  const {width,height}=s.output
  const tiles=useMemo(()=>s.project.cuts.slice(first,end).map((cut,i)=>({
    cut,index:first+i,key:JSON.stringify([cut.scene,cut.thumbnail,cut.effects,width,height])
  })),[s.project.cuts,first,end,width,height])
  const cache=useRef(new Map<string,string|null>())
  const [,redraw]=useState(0)
  const [attempt,retry]=useState(0)
  useEffect(()=>{
    const images=cache.current
    const missing=new Map<string,number>()
    for(const {key,cut} of tiles){
      if(!images.has(key))missing.set(key,cut.id)
      else{
        const image=images.get(key)!
        images.delete(key);images.set(key,image)
      }
    }
    if(!missing.size)return
    let cancelled=false
    // Serialize batches, also across rapid tab changes. Discard work for
    // rows that have left the viewport before requesting another batch.
    rendering=rendering.then(async()=>{
      const pending=Array.from(missing)
      while(pending.length&&!cancelled){
        const batch=pending.splice(0,6)
        const data=await invoke<(string|null)[]>('cut_images',{tab,revision,ids:batch.map(([,id])=>id)}).catch(()=>[])
        if(cancelled)return
        batch.forEach(([key],i)=>images.set(key,data[i]??null))
        while(images.size>Math.max(96,tiles.length))images.delete(images.keys().next().value!)
        redraw(n=>n+1)
      }
    })
    return ()=>{cancelled=true}
  },[tab,revision,first,end,width,height,attempt])
  const images=cache.current
  const failed=tiles.filter(tile=>images.get(tile.key)===null)
  return {tiles,images,again:failed.length?()=>{
    for(const tile of failed)images.delete(tile.key)
    retry(n=>n+1)
  }:null}
}

function ThumbnailControls({s,cut:c}:{s:Workspace,cut:Piece}){
  const at=Math.floor(playhead.use()),last=c.offset+c.sourceLength-1
  const here=at>=c.start&&at<c.start+c.length
  const frame=Math.min(last,c.offset+at-c.start)
  const set=(frame:number|null)=>editProject(s,'thumbnail',{id:c.id,frame})
  return <div className="tl-group cut-frame">
    <label>{t('サムネイル','Thumbnail')}
      <NumberBox label={t('サムネイルに使うシーン内のフレーム','Source frame for thumbnail')}
        min={c.offset} max={last} v={c.thumbnail} onSet={set}/> F
    </label>
    <Btn tip={here?t('現在位置をサムネイルに設定','Use the playhead frame for this thumbnail'):
      t('選んだカット内に再生位置を移動してください。','Move the playhead inside the selected cut.')}
      disabled={!here||c.thumbnail===frame} onClick={()=>set(frame)}>{t('現在位置','Use playhead')}</Btn>
    <Btn tip={t('サムネイルをカットの先頭に戻す','Use the first frame of the cut')} disabled={!c.customThumbnail}
      onClick={()=>set(null)}>{t('先頭に戻す','Reset')}</Btn>
  </div>
}

const gap=8,row=116
export function CutList({s,view,open}:{s:Workspace,view:ReactNode,open:(frame:number)=>void}){
  const [host,{w,h}]=useBounds<HTMLDivElement>()
  const [scroll,scrolled]=useState(0)
  const [drop,mark]=useState<{id:number,slot:number}|null>(null)
  const {cuts,scenes,selected}=s.project
  const pos=cuts.findIndex(c=>c.id===selected)
  const columns=Math.max(1,Math.floor((w-gap)/162))
  const cell=(w-gap)/columns
  const rows=Math.ceil(cuts.length/columns)
  const first=Math.max(0,Math.floor((scroll-gap/2)/row))*columns
  const end=w&&h?Math.min(cuts.length,(Math.ceil((scroll+h)/row)+1)*columns):0
  const {tiles,images,again}=useImages(s,first,end)
  const names=new Map(scenes.map(a=>[a.id,a.name]))
  const show=(i:number)=>{
    if(i<0||!host.current)return
    const top=Math.floor(i/columns)*row,el=host.current
    if(el.scrollTop>top)el.scrollTop=top
    else if(el.scrollTop+h<top+row+gap)el.scrollTop=top+row+gap-h
  }
  useLayoutEffect(()=>{if(h&&w)show(pos)},[pos,columns,h])
  const jump=async(c:Piece)=>{if(await selectCut(s,c,true))open(c.start)}
  const begin=(e:PE,c:Piece,i:number)=>{
    if(e.button!==0)return
    const el=host.current!,x=e.clientX,y=e.clientY
    const box=el.getBoundingClientRect()
    let moved=false,raf=0
    const clear=()=>{cancelAnimationFrame(raf);mark(null)}
    const slot=(ev:PointerEvent)=>{
      const dx=ev.clientX-box.left,dy=ev.clientY-box.top
      if(dx<0||dx>w||dy<0||dy>h)return -1
      const line=Math.max(0,Math.floor((dy+el.scrollTop-gap/2)/row))
      return Math.min(cuts.length,line*columns+clamp(Math.round((dx-gap/2)/cell),0,columns))
    }
    const track=(ev:PointerEvent)=>{
      if(!el.isConnected)return
      const n=slot(ev)
      mark(n<0||n===i||n===i+1?null:{id:c.id,slot:n})
      if(n<0)return
      const prev=el.scrollTop
      if(ev.clientY<box.top+20)el.scrollTop-=8
      else if(ev.clientY>box.bottom-20)el.scrollTop+=8
      if(prev!==el.scrollTop)raf=requestAnimationFrame(()=>track(ev))
    }
    drag(e,(ev,final)=>{
      if(!moved&&Math.hypot(ev.clientX-x,ev.clientY-y)<5){
        if(final&&el.isConnected)void selectCut(s,c)
        return
      }
      moved=true
      cancelAnimationFrame(raf)
      if(!final){track(ev);return}
      clear()
      if(!el.isConnected||doc.get()?.tab!==s.tab||doc.get()?.revision!==s.revision)return
      const n=slot(ev)
      if(n>=0&&n!==i&&n!==i+1)void editProject(s,'move',{id:c.id,before:cuts[n]?.id??null})
    },clear)
  }
  const label=t('カット一覧','Cut list')
  const help=t('ドラッグで並べ替え、ダブルクリックでこのカットの先頭をタイムラインに表示します。','Drag to reorder. Double-click to go to this cut in the timeline.')
  const marker=drop&&drop.slot===cuts.length?drop.slot-1:drop?.slot??0
  return <section className="timeline cut-list" aria-label={label}>
    <div className="timeline-actions">
      <CommandStrip className="tl-tools" grip={<Grip panel="timeline"/>}>
        {view}{divider}
        {pos>=0&&<><ThumbnailControls key={cuts[pos].id} s={s} cut={cuts[pos]}/>{divider}</>}
        {again&&<Btn tip={t('表示できなかったサムネイルを再作成','Retry unavailable previews')} onClick={again}>{t('再試行','Retry')}</Btn>}
        <SequenceInsert s={s} scroll={()=>{}}/>
        <SequenceTools s={s}/>
      </CommandStrip>
    </div>
    <div className="cut-gallery" ref={host} onScroll={e=>scrolled(e.currentTarget.scrollTop)}>
      {!cuts.length?<p className="project-note">{t('「シーン」からカットに使うシーンを選んでください。','Choose a scene from the Scene menu to add a cut.')}</p>:
      <div className="cut-sheet" style={{height:rows*row+gap}}>
        {tiles.map(({cut:c,index:i,key})=>{
          const img=images.get(key)
          const name=names.get(c.scene)
          const description=(i+1)+'　'+name+'　'+c.start+' – '+(c.start+c.length-1)+' F　'+timecode(c.length)
          return <button key={c.id} className="cut-tile" data-id={c.id} data-frame={c.thumbnail}
            data-dragging={drop?.id===c.id} aria-current={c.id===selected} title={description+'\n'+help}
            aria-label={description+'　'+c.length+' F'} style={{width:cell-gap,left:gap+i%columns*cell,top:gap+Math.floor(i/columns)*row}}
            onPointerDown={e=>begin(e,c,i)} onDoubleClick={()=>void jump(c)}
            onClick={e=>{if(e.detail===0)void selectCut(s,c)}}
            onKeyDown={e=>{
              if(composing(e)||e.ctrlKey||e.metaKey||e.shiftKey||e.altKey)return
              if(e.key==='Enter'){e.preventDefault();e.stopPropagation();void jump(c)}
            }}>
            <span className="cut-picture">
              {img?<img draggable={false} src={'data:image/png;base64,'+img} alt=""/>:
                img===null?t('画像を取得できません','Preview unavailable'):'…'}
            </span>
            <span className="cut-caption"><b>{i+1}</b><span className="text">{name}</span><span>{c.length} F</span></span>
          </button>
        })}
        {drop&&<i className="cut-insert" style={{top:gap+Math.floor(marker/columns)*row,
          left:gap/2+(marker%columns+(drop.slot===cuts.length?1:0))*cell}}/>}
      </div>}
    </div>
  </section>
}
