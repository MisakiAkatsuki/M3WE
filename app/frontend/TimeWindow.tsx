import {useLayoutEffect,useState,useSyncExternalStore} from 'react'
import {clamp,playhead,t} from './store'
import type {Workspace} from './store'
import {Btn} from './widgets'

// Bounds are inclusive. Only an explicit pan/zoom or a requested reveal
// changes the user's framing. Playback itself must never scroll the canvas.
type View={start:number,end:number}
export const minViewSpan=5
const views=new Map<string,View&{full:boolean}>()
function within(from:number,to:number,end:number):View{
  const limit=Math.max(1,end)
  const span=clamp(to-from,Math.min(minViewSpan,limit),limit)
  const start=clamp(from,0,limit-span)
  return {start,end:start+span}
}
export function useTimeWindow(s:Workspace,width:number){
  const [initial]=useState(()=>s.tick.at)
  const [saved,set]=useState(()=>views.get(s.tab))
  const span=Math.max(120,Math.round(width/7))
  // Keep "show full timeline" fitted across length edits without disturbing a zoomed view.
  const view=saved?within(saved.start,saved.full?s.end:saved.end,s.end):
    s.project.active===0?within(0,s.end,s.end):within(initial-span/2,initial+span/2,s.end)
  useLayoutEffect(()=>{
    // A scene can be hidden behind another scene in the same file tab.
    for(const key of views.keys())if(!s.tabs.some(tab=>tab.id===key||tab.parked?.includes(key)))views.delete(key)
  },[s.tabs])
  const windowTo=(from:number,to:number)=>{
    const bounds=within(from,to,s.end)
    const next={...bounds,full:bounds.start===0&&bounds.end===s.end}
    views.set(s.tab,next)
    set(next)
  }
  const zoomAround=(at:number,factor:number)=>{
    const {start,end}=view
    const width=end-start
    const focus=at>=start&&at<=end?at:(start+end)/2
    const limit=Math.max(1,s.end)
    const span=clamp(width*factor,Math.min(minViewSpan,limit),limit)
    const left=focus+(start-focus)*span/width
    windowTo(left,left+span)
  }
  const center=(at:number)=>{
    const half=(view.end-view.start)/2
    windowTo(at-half,at+half)
  }
  const reveal=(start:number,end:number)=>{
    if(start>=view.start&&end<=view.end)return
    const mid=(start+end)/2,half=Math.max((view.end-view.start)/2,(end-start)/2+4)
    windowTo(mid-half,mid+half)
  }
  return {...view,windowTo,center,reveal,zoomAround}
}

// The component re-renders only when the head crosses a boundary.
export function ReturnToPlayhead({start,end,center}:{start:number,end:number,center:(at:number)=>void}){
  const direction=useSyncExternalStore(playhead.listen,()=>{
    const at=playhead.get()
    return at<start-.01?'left':at>end+.01?'right':null
  })
  if(!direction)return null
  const tip=direction==='left'?t('現在のフレームは表示範囲の左にあります。クリックすると中央に表示できます。','The playhead is offscreen to the left. Click to center it.'):
    t('現在のフレームは表示範囲の右にあります。クリックすると中央に表示できます。','The playhead is offscreen to the right. Click to center it.')
  return <Btn className={'locate-frame '+direction} icon={direction} size={14} tip={tip} onPointerDown={e=>e.stopPropagation()} onClick={()=>center(playhead.get())}/>
}
