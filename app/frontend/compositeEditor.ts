import {commandKey} from './platform'
import {useEffect,useLayoutEffect,useMemo,useRef,useState} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {anticipateFrame,burst,clock,doc,error,playhead,send,t} from './store'
import type {Workspace} from './store'
import {ALL,STAGE,addLayer,bound,ids,makeEffect,markers,MISSING,names,preset,presetHints,setValue,toggle,
  layerGroups,maxLayers,moveTrack,normalizeLayers,title,splitLayer,setDissolve} from './compositeModel'
import type {Channel,Kind,Layer,Preset,Stack} from './compositeModel'

export type Compare='before'|'split'|'after'
export type Mutate=(l:Layer)=>void
export type Edit=(id:number,mutate:Mutate,live?:boolean,base?:Stack)=>void
export function useComposite(s:Workspace){
  const [selected,select]=useState(0)
  const [mode,setMode]=useState<Compare>('after')
  const [mask,setMask]=useState(false),[picker,setPicker]=useState(false)
  const [wipe,setWipe]=useState(.32)
  const [draft,show]=useState<Stack|null>(null)
  // Preview and commit the same editable stack.
  type Trial={key:Preset,result:ReturnType<typeof preset>}
  const [trial,displayTrial]=useState<Trial|null>(null)
  // Enter and leave can both arrive before React paints. Always cancel
  // the actual queued render, even if its label hasn't appeared yet.
  const liveTrial=useRef<Trial|null>(null)
  const setTrial=(next:Trial|null)=>{liveTrial.current=next;displayTrial(next)}
  const [browsing,browse]=useState(false)
  const comparison=mode
  const [expanded,expand]=useState<Record<number,number>>({})
  const [renaming,rename]=useState(0)
  const active=useRef<Stack|null>(null)
  const pending=useRef(0)
  const mounted=useRef(true)
  const track=s.compositing
  const stack=draft??track
  const layers=stack.layers
  const current=layers.find(l=>l.id===selected)??layers[0]
  const selectedTrack=useMemo(()=>layerGroups(layers).find(g=>g.includes(current)),[layers,current])
  const above=selectedTrack?layers.indexOf(selectedTrack[0])-1:-1
  const below=selectedTrack?layers.indexOf(selectedTrack.at(-1)!)+1:layers.length
  const gallery=s.compositeOpen&&(browsing||!current)
  const target=current?.target??ALL
  const maskable=target!==ALL&&target!==MISSING
  const showMask=!trial&&mask&&maskable
  const picking=!trial&&picker&&!!current&&!current.text
  const times=useMemo(()=>current?markers(current).filter(n=>n>=current.start&&n<=current.end&&n<=s.end):[],[current,s.end])
  const actors=s.actors.filter(a=>!a.accessory&&a.vertices>0)
  const model=actors.find(a=>a.index===s.actor)?.index??actors[0]?.index??STAGE
  const targets:[number,string][]=[[ALL,t('画面全体','Entire image')],...actors.map(a=>[a.index,a.name] as [number,string]),
    [STAGE,t('背景・ステージ','Background & stage')],...s.actors.filter(a=>a.accessory&&a.vertices>0).map(a=>[a.index,a.name+' · '+(a.index+1)] as [number,string])]
  const now=()=>bound(Math.floor(playhead.get()),0,s.end)
  const call=(control:Record<string,unknown>)=>send('composite',{control},s.tab)
  const view=useMemo(()=>burst((control:Record<string,unknown>)=>call(control)),[s.tab])
  const keyTimes=useRef(times)
  keyTimes.current=times
  useEffect(()=>{
    if(!s.compositeOpen)return
    if(!current||current.text)setPicker(false)
    if(!maskable)setMask(false)
    void view({kind:'view',compare:{mode:showMask?'mask':comparison,wipe,target},picker:picking,gallery})
  },[comparison,wipe,showMask,picking,target,view,s.compositeOpen,gallery])
  const setView=(v:Compare)=>{setMask(false);setPicker(false);setMode(v)}
  const setSelected=(id:number)=>{browse(false);rename(0);select(id);setPicker(false)}
  const request=<T,>(kind:string,more:Record<string,unknown>={})=>
    invoke<T>('perform',{tab:s.tab,action:{op:'composite',control:{kind,...more}}})
  // Coalesce pointer moves, and serialize commits. Every completed gesture
  // becomes exactly one document edit, regardless of the refresh rate.
  const seq=useRef(0)
  const writer=useRef(Promise.resolve())
  // A queued edit may build on an earlier local commit, never on an
  // unrelated undo or replacement that arrived during a gesture.
  const committed=useRef(s.revision)
  const preview=useMemo(()=>burst(async (item:{stack:Stack|null,id:number})=>{
    await writer.current
    const d=doc.get()
    if(item.id!==seq.current||!mounted.current||d?.tab!==s.tab||d.compositeOpen!==s.compositeOpen)return
    await call({kind:'preview',revision:d.revision,stack:item.stack})
  }),[s.tab,s.compositeOpen])
  const audition=(next:Stack|null)=>void preview({stack:next,id:++seq.current})
  const cancel=()=>{active.current=null;show(null);audition(null)}
  useLayoutEffect(()=>{
    mounted.current=true
    return ()=>{mounted.current=false;seq.current++
      if(active.current&&!pending.current)void call({kind:'preview',revision:committed.current,stack:null})}
  },[])
  useLayoutEffect(()=>{
    if(!pending.current){seq.current++;active.current=null;show(null)}
    setTrial(null)
  },[s.revision])
  const write=(next:Stack,live=false)=>{
    const queued=pending.current>0||!!active.current
    if(!mounted.current||(!queued&&doc.get()?.revision!==s.revision))return
    active.current=next;show(next)
    if(live){audition(next);return}
    pending.current++
    seq.current++
    writer.current=writer.current.then(async()=>{
      const d=doc.get()
      let saved=false
      if(d?.tab===s.tab&&d.compositeOpen===s.compositeOpen&&(d.revision===s.revision||queued&&d.revision===committed.current)){
        saved=await call({kind:'commit',revision:d.revision,stack:next})
        if(saved)committed.current=doc.get()?.revision??d.revision
      }
      if(!saved&&mounted.current)audition(null)
    }).finally(()=>{
      pending.current--
      if(!pending.current&&mounted.current&&active.current===next){active.current=null;show(null)}
    })
  }
  const change=(mutate:(layers:Layer[],next:()=>number)=>void,live=false,base?:Stack)=>{
    const copy=structuredClone(base??active.current??stack)
    copy.preset=null
    mutate(copy.layers,ids(copy))
    normalizeLayers(copy.layers)
    write(copy,live)
  }
  const edit:Edit=(id,mutate,live,base)=>change(ls=>{const l=ls.find(l=>l.id===id);if(l)mutate(l)},live,base)
  const resetPreview=()=>{
    if(!liveTrial.current)return
    setTrial(null)
    audition(null)
  }
  // Presets change grading only. Keep captions and their links intact,
  // including when a preset reuses a previously allocated layer ID.
  const withTitles=(key:Preset)=>{
    const result=preset(key,s.project.active===0?ALL:model,s.end,now(),s.english)
    const titles=stack.layers.filter(l=>l.text)
    if(titles.length){
      const uid=ids(stack),chosen=result.selected
      for(const l of result.stack.layers){
        const was=l.id;l.id=uid()
        if(was===chosen)result.selected=l.id
        for(const e of l.effects)e.id=uid()
      }
      result.stack.layers.unshift(...titles)
    }
    return result
  }
  const testPreset=(key:Preset)=>{
    if(liveTrial.current?.key===key||pending.current||active.current)return
    const result=withTitles(key)
    setTrial({key,result})
    audition(result.stack)
  }
  const apply=(key:Preset)=>{
    const result=trial?.key===key?trial.result:withTitles(key)
    setTrial(null)
    write(result.stack);setSelected(result.selected);setMask(false);setPicker(false)
    const pick=result.stack.layers.find(l=>l.id===result.selected)
    expand(pick&&pick.effects.length?{[pick.id]:pick.effects[0].id}:{})
  }
  const presetItem=(key:Preset)=>{
    const disabled=key!=='plain'&&stack.layers.filter(l=>l.text).length>=maxLayers
    const hint=disabled?t('レイヤー数の上限です','Layer limit reached'):t(...presetHints[key])
    return {label:t(...names[key]),hint,disabled,run:()=>apply(key),
      preview:disabled||key==='plain'?undefined:()=>testPreset(key)}
  }
  const insert=(caption:boolean,from=0,to=s.end)=>{
    if(layers.length>=maxLayers)return
    let id:number|undefined
    change((ls,uid)=>{
      const base=caption?t('テキスト ','Text '):t('調整レイヤー ','Adjustment ')
      id=uid()
      let n=1;while(ls.some(l=>l.name===base+n))n++
      const l=addLayer(id,base+n,to,caption?1:2,caption?[]:[makeEffect(uid(),'color',model)])
      l.start=from
      if(caption)l.text=title(t('テキスト','Text'),s.size)
      // Newly added layers are in front of the selected track. Adjacent
      // segments of one type can still be joined at their common boundary.
      const activeIndex=ls.findIndex(a=>a.id===current?.id)
      const active=ls[activeIndex]
      let index=Math.max(0,activeIndex)
      if(active&&!!active.text===caption&&!active.join&&active.end+1===from)index++
      else while(index>0&&ls[index-1].join)index--
      ls.splice(index,0,l)
      setSelected(l.id)
      if(!caption)expand(prev=>({...prev,[l.id]:l.effects[0].id}))
    })
    return id
  }
  const add=()=>insert(false)
  const addTitle=()=>insert(true,now(),Math.min(s.end,now()+89))
  const split=(l:Layer,at=now())=>change((ls,uid)=>{
    const b=splitLayer(ls,l.id,at,uid)
    if(b){setSelected(b.id);if(b.effects.length)expand(prev=>({...prev,[b.id]:b.effects[0].id}))}
  })
  const dissolve=(l:Layer,frames:number,live=false,base?:Stack)=>change(ls=>{
    const i=ls.findIndex(a=>a.id===l.id)
    if(i>=0&&ls[i+1])setDissolve(ls[i],ls[i+1],frames)
  },live,base)
  const copy=(l:Layer)=>change((ls,uid)=>{
    const c=structuredClone(l)
    c.id=uid();c.name=c.name.slice(0,84)+t(' のコピー',' copy')
    c.effects.forEach(f=>f.id=uid())
    delete c.join
    let index=ls.findIndex(a=>a.id===l.id)
    while(index>0&&ls[index-1].join)index--
    ls.splice(index,0,c)
    setSelected(c.id)
  })
  const remove=(l:Layer)=>change(ls=>{
    const i=ls.findIndex(r=>r.id===l.id)
    if(i<0)return
    ls.splice(i,1)
    if(current?.id===l.id)setSelected((ls[i]??ls[i-1])?.id??0)
  })
  const order=(id:number,to:number)=>{
    const destination=layers[to]
    if(!destination||layerGroups(layers).some(g=>g.includes(destination)&&g.some(l=>l.id===id)))return
    change(ls=>moveTrack(ls,id,destination.id))
  }
  const open=(id:number)=>{if(current)expand(prev=>({...prev,[current.id]:id}))}
  const addEffect=(kind:Kind)=>change((ls,uid)=>{
    const l=ls.find(r=>r.id===current.id)
    if(l){const id=uid();l.effects.push(makeEffect(id,kind,model));open(id)}
  })
  const duplicateEffect=(id:number)=>change((ls,uid)=>{
    const l=ls.find(r=>r.id===current.id)
    if(!l)return
    const i=l.effects.findIndex(f=>f.id===id)
    if(i<0)return
    const f=structuredClone(l.effects[i]);f.id=uid()
    l.effects.splice(i+1,0,f);open(f.id)
  })
  const setParam=(access:(l:Layer)=>Channel,x:number,frame:number,live=false)=>edit(current.id,l=>setValue(access(l),frame,x),live)
  const key=(access:(l:Layer)=>Channel)=>edit(current.id,l=>toggle(access(l),now()))
  const seek=useMemo(()=>burst(async(v:{frame:number,preview:boolean})=>{
    const done=anticipateFrame(s.tab,v.frame)
    try{await send('seek',v,s.tab)}finally{done()}
  }),[s.tab])
  const jump=(forward:boolean)=>{
    const n=now(),all=keyTimes.current
    const frame=forward?all.find(v=>v>n):all.slice().reverse().find(v=>v<n)
    if(frame!=null)void seek({frame,preview:false})
    else if(all.length)void seek({frame:bound(forward?all[0]:all[all.length-1],0,s.end),preview:false})
  }
  const pick=async(uv:number[])=>{
    try{
      const slot=await request<number>('pick',{uv})
      if(current&&mounted.current&&doc.get()?.revision===s.revision&&typeof slot==='number'){
        edit(current.id,l=>l.target=slot);setPicker(false)
      }
    }catch(e){error(e)}
  }
  const blendPreview=(l:Layer,m?:string)=>{
    if(!m){audition(null);return}
    const next=structuredClone(stack)
    const item=next.layers.find(a=>a.id===l.id)
    if(item){item.mode=m;audition(next)}
  }
  useEffect(()=>{
    if(!s.compositeOpen)return
    function onKey(e:KeyboardEvent){
      if(e.defaultPrevented||e.isComposing||e.target instanceof HTMLInputElement||e.target instanceof HTMLTextAreaElement||e.target instanceof HTMLSelectElement||
        document.querySelector('.popup,[role=dialog]'))return
      if(e.key==='Escape'&&liveTrial.current){e.preventDefault();resetPreview();return}
      if(e.key==='Escape'&&browsing){e.preventDefault();browse(false);return}
      if(e.key==='Escape'&&(picker||mask)){e.preventDefault();setView(mode)}
      if(commandKey(e)&&e.shiftKey&&e.key.toLowerCase()==='z'){e.preventDefault();void send('redo')}
      if(e.ctrlKey||e.altKey||e.metaKey||e.shiftKey)return
      if(e.key.toLowerCase()==='j'||e.key.toLowerCase()==='k'){e.preventDefault();jump(e.key.toLowerCase()==='k')}
    }
    window.addEventListener('blur',resetPreview)
    window.addEventListener('keydown',onKey,true)
    return ()=>{window.removeEventListener('keydown',onKey,true);window.removeEventListener('blur',resetPreview)}
  })
  return {s,stack,layers,current,model,targets,mode:comparison,mask:showMask,picker:picking,wipe,times,view:setView,setWipe,
    gallery,toggleGallery:()=>{resetPreview();setMask(false);setPicker(false);browse(v=>!v)},
    testing:trial?.key,resetPreview,clearLayers:()=>change(ls=>ls.splice(0)),
    setMask:()=>{if(!mask&&clock.get().playing)void send('play');setPicker(false);setMask(!mask)},
    setPicker:()=>{if(clock.get().playing)void send('play');setMask(false);setPicker(!picker)},
    select:setSelected,renaming,rename,expanded,open,presetItem,edit,add,copy,above,below,order,remove,addEffect,duplicateEffect,
    key,setParam,cancel,jump,seek,pick,request,blendPreview,insert,addTitle,split,dissolve,change}
}
export type Desk=ReturnType<typeof useComposite>
export function reorder<T extends {id:number}>(list:T[],id:number,to:number){
  const from=list.findIndex(item=>item.id===id)
  if(from>=0&&from!==to&&to>=0&&to<list.length)list.splice(to,0,...list.splice(from,1))
}
// The same drag contract is used by the ruler, curve, trim handles and the
// comparison wipe. Escape/pointercancel restores the original value.
export function drag(e:React.PointerEvent,step:(e:PointerEvent,final:boolean)=>void,cancel:()=>void){
  if(e.button!==0)return
  e.preventDefault();e.stopPropagation()
  const id=e.pointerId
  const move=(ev:PointerEvent)=>{if(id===ev.pointerId)step(ev,false)}
  const release=(ev:PointerEvent)=>{if(id===ev.pointerId){clear();step(ev,true)}}
  const abort=()=>{clear();cancel()}
  const key=(ev:KeyboardEvent)=>{if(ev.key==='Escape'){ev.preventDefault();ev.stopImmediatePropagation();abort()}}
  function clear(){
    removeEventListener('pointermove',move);removeEventListener('pointerup',release)
    removeEventListener('pointercancel',abort);removeEventListener('blur',abort);removeEventListener('keydown',key,true)
  }
  addEventListener('pointermove',move);addEventListener('pointerup',release)
  addEventListener('pointercancel',abort);addEventListener('blur',abort);addEventListener('keydown',key,true)
}
export function sortDrag(e:React.PointerEvent,selector:string,from:number,apply:(to:number)=>void){
  const rows=Array.from(document.querySelectorAll<HTMLElement>(selector))
  let to=from
  const clear=()=>rows.forEach(row=>row.classList.remove('drop-above','drop-below'))
  drag(e,(v,end)=>{
    clear()
    to=rows.findIndex(row=>{const rect=row.getBoundingClientRect();return v.clientY<rect.top+rect.height*.5})
    if(to<0)to=rows.length
    if(to>from)to--
    if(to===from)return
    if(end)apply(to)
    else rows[to]?.classList.add(to<from?'drop-above':'drop-below')
  },clear)
}
