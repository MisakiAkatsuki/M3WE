import {commandKey} from './platform'
import {composing} from './typing'
import {useRef,useState,useEffect} from 'react'
import type {PointerEvent as PE,ReactNode} from 'react'
import type {Workspace} from './store'
import {t,clamp} from './store'
import {usePhrases,pct} from './Dialogue'
import type {Phrase,Range,Pair} from './Dialogue'
import {Icon,Btn} from './widgets'

type Props={s:Workspace,x:(f:number)=>number,frame:(x:number)=>number,dx:number,width:number,height:number,
  wheel:(x:number,y:number,zoom:boolean,shift:boolean,mx:number)=>void}
type Preview={slot?:number,range?:Range,edges?:number[],shift?:number,point?:[number,number,boolean],selection?:Pair,extend?:[number,string,Pair]}
type Delta={x:number,y:number,near:boolean,moved:boolean}
function drag(e:PE,move:(d:Delta,done:boolean)=>void,cancel:()=>void){
  if(e.button!==0)return
  e.preventDefault()
  e.stopPropagation()
  const target=e.currentTarget
  const id=e.pointerId
  let moved=false
  target.setPointerCapture(id)
  const update=(p:PointerEvent)=>{
    if(p.pointerId!==id)return
    const x=p.clientX-e.clientX,y=p.clientY-e.clientY
    moved||=Math.hypot(x,y)>2
    const done=p.type==='pointerup'
    if(done)clear()
    move({x,y,moved,near:commandKey(p)||commandKey(e)},done)
  }
  const stop=()=>{clear();cancel()}
  const key=(p:KeyboardEvent)=>{if(!composing(p)&&p.key==='Escape')stop()}
  function clear(){
    window.removeEventListener('pointermove',update)
    window.removeEventListener('pointerup',update)
    window.removeEventListener('pointercancel',stop)
    window.removeEventListener('keydown',key)
    if(target.hasPointerCapture(id))target.releasePointerCapture(id)
  }
  window.addEventListener('pointermove',update)
  window.addEventListener('pointerup',update)
  window.addEventListener('pointercancel',stop)
  window.addEventListener('keydown',key)
}
export function SoundTrack({s,x,dx,frame,width,height,wheel}:Props){
  const {q,focus,phrases,select,update,region,note,action,create}=usePhrases(s)
  const pane=useRef<HTMLDivElement>(null)
  const [p,preview]=useState<Preview>({})
  const cancel=()=>preview({})
  const left=()=>pane.current?.getBoundingClientRect().left??0
  const [picking,pick]=useState(false)
  const edgeSel=(p.edges??focus.edges).filter(i=>i>0&&i<(q?.notes.length??0))
  const lanes=useRef<HTMLDivElement>(null)
  useEffect(()=>{pick(false)},[s.tab,s.actor,q?.slot])
  useEffect(()=>{
    if(!picking)return
    function escape(e:KeyboardEvent){if(!composing(e)&&e.key==='Escape')pick(false)}
    window.addEventListener('keydown',escape)
    return ()=>window.removeEventListener('keydown',escape)
  },[picking])
  const scroll=useRef(wheel)
  scroll.current=wheel
  useEffect(()=>{
    const el=pane.current?.closest<HTMLElement>('.voice-track')
    if(!el)return
    const handle=(e:WheelEvent)=>{
      e.preventDefault()
      const zoom=commandKey(e)||e.altKey
      if(!zoom&&e.shiftKey){
        lanes.current?.scrollBy(0,Math.sign(e.deltaY||e.deltaX)*90)
      }else scroll.current(e.deltaX,e.deltaY,zoom,false,e.clientX-left())
    }
    // Avoid moving the vertical list while panning or zooming the time axis.
    el.addEventListener('wheel',handle,{passive:false})
    return ()=>el.removeEventListener('wheel',handle)
  },[])
  const split=!!q&&focus.split
  const openH=split?66:Math.max(72,height-96)
  const graphH=openH-22
  const pointY=(level:number)=>10+graphH*(1-level)
  const visible=(l:number,h:number)=>x(h)>=-5&&x(l)<=width+5
  function bounds(r:Range){
    const l=x(r.start)
    return {left:l,width:Math.max(2,x(r.end)-l)}
  }
  function rangeDrag(e:PE,track:Phrase|undefined,side:number){
    const base=track??region
    if(track)select(track,q===track?note:0)
    const l=phrases.filter(p=>p!==track&&p.end<=base.start).at(-1)?.end??0
    const h=phrases.find(p=>p!==track&&p.start>=base.end)?.start??1000000
    const minimum=track?.notes.reduce((n,v)=>n+(v.lock?v.hi-v.lo:1),0)??1
    drag(e,({x,moved},done)=>{
      if(!moved){if(done)cancel();return}
      const delta=Math.round(x/Math.max(dx,.001))
      const shift=clamp(delta,l-base.start,h-base.end)
      const range=side<0?{start:clamp(base.start+delta,l,base.end-minimum),end:base.end}:
        side>0?{start:base.start,end:clamp(base.end+delta,base.start+minimum,h)}:
        {start:base.start+shift,end:base.end+shift}
      if(done){
        if(track)void action({kind:'range',...range},track.slot)
        else create(range)
        cancel()
      }else preview({slot:track?.slot,range})
    },cancel)
  }
  function bar(track?:Phrase){
    const r=p.range&&p.slot===track?.slot?p.range:track??region
    const active=q===track
    const title=track?.text??t('新規セリフ','New phrase')
    return <div key={track?.slot??'new'} className={'speech-bar '+(track?'':'draft')} aria-current={active} data-muted={track?.active===false}
      style={bounds(r)} title={title+'　'+r.start+' – '+(r.end-1)+' F · '+t('中央をドラッグすると移動し、端をドラッグすると長さが変わります。','Drag the middle to move the phrase or either end to change its duration.')}
      onPointerDown={e=>rangeDrag(e,track,0)}>
      <i title={t('開始を変更','Adjust start')} onPointerDown={e=>rangeDrag(e,track,-1)}/>
      {track&&<button title={track.active?t('セリフを無効化','Mute phrase'):t('セリフを有効化','Enable phrase')}
        onPointerDown={e=>e.stopPropagation()} onClick={()=>action({kind:'enable',active:!track.active},track.slot)}>
        <Icon name={track.active?'visible':'hidden'} size={14}/></button>}
      <span className="text">{title}</span><span className="spring"/>
      {dx*(r.end-r.start)>140&&<small>{r.start} – {r.end-1} F</small>}
      <i title={t('終了を変更','Adjust end')} onPointerDown={e=>rangeDrag(e,track,1)}/>
    </div>
  }
  function empty(e:PE){
    if(!s.actors[s.actor]?.morphs)return
    const f=frame(e.clientX-left())
    const lo=phrases.filter(p=>p.end<=f).at(-1)?.end??0,hi=phrases.find(p=>p.start>=f)?.start??1000000
    if(hi<=lo||phrases.some(p=>p.start<=f&&f<p.end))return
    drag(e,({x,moved},done)=>{
      const to=clamp(f+(moved?Math.round(x/dx):60),lo,hi)
      const start=clamp(Math.min(f,to),lo,hi-1)
      const range={start,end:clamp(Math.max(f,to),start+1,hi)}
      if(done){cancel();create(range)}else preview({range})
    },cancel)
  }
  function box(e:PE){
    if(!q)return
    const from=e.clientX-left()
    drag(e,({x},done)=>{
      const l=Math.min(from,from+x)-4,h=Math.max(from,from+x)+4
      const edges=q.notes.flatMap((n,i)=>i&&l<=fromX(n.lo)&&fromX(n.lo)<=h?[i]:[])
      if(done){update({slot:q.slot,edges});pick(false);cancel()}
      else preview({selection:[l,h],edges})
    },cancel)
  }
  const fromX=x
  function boundary(e:PE,i:number){
    if(!q)return
    if(e.shiftKey||picking)return box(e)
    const selected=edgeSel.includes(i)
    const edges=selected?edgeSel:commandKey(e)?[...edgeSel,i]:[i]
    const first=Math.min(...edges),last=Math.max(...edges)
    const before=q.notes.slice(0,first),after=q.notes.slice(last)
    const spare=(items:typeof before)=>items.reduce((sum,n)=>sum+(n.lock?0:n.hi-n.lo-1),0)
    const ripple=focus.ripple&&first===last&&!!before.at(-1)?.pause
    drag(e,({x,moved,near},done)=>{
      const delta=clamp(Math.round(x/dx),ripple?1-(before.at(-1)!.hi-before.at(-1)!.lo):-spare(before),ripple?1000000-q.end:spare(after))
      if(done){
        cancel()
        update({edges:!moved&&selected&&commandKey(e)?edges.filter(n=>n!==i):edges,slot:q.slot})
        if(moved&&delta)void action({kind:'boundary',first,last,delta,near,ripple})
      }else preview({edges,shift:delta})
    },cancel)
  }
  function point(e:PE,i:number,junction:boolean){
    if(!q)return
    if(e.shiftKey)return box(e)
    const n=q.notes[i]
    if(n.lock||junction&&!n.editable)return
    select(q,i)
    const origin=junction?n.junction:pct(n.level)
    drag(e,({y,moved},done)=>{
      const v=clamp(origin-Math.round(100*y/graphH),0,100)
      if(done){
        cancel()
        if(moved&&v!==origin)void action(junction?{kind:'join',note:i,value:v}:{kind:'level',note:i,level:v/100})
        else select(q,i,true)
      }else preview({point:[i,v,junction]})
    },cancel)
  }
  function row(name:string,content:ReactNode,h:number,cls:string){
    return <div className={'pron-row '+cls} key={cls+name} style={{height:h}} data-box={cls==='reading-row'&&picking}>
      <div className="pron-label"><span className="text" title={name}>{name}</span><span className="spring"/>
        {cls==='opening'&&p.point&&<strong>{p.point[1]}%</strong>}
        {cls==='reading-row'&&(p.shift!==undefined?<strong>{p.shift>0?'+':''}{p.shift} F</strong>:
          <Btn icon="boundaries" active={picking} disabled={!q||q.notes.length<2}
            tip={t('ドラッグすると複数の仕切りを選べます。Shift＋ドラッグでも選択できます。','Drag to select several boundaries. You can also hold Shift while dragging.')}
            onClick={()=>pick(!picking)}>{picking?t('範囲を選択','Drag to select'):t('仕切り','Edges')}{edgeSel.length?' '+edgeSel.length:''}</Btn>)}
      </div>
      <div className="pron-lane" onPointerDown={e=>{if(e.shiftKey||picking&&cls==='reading-row')box(e)}}>{content}</div>
    </div>
  }
  const path=q?.envelope.map(([f,v],i)=>(i?'L':'M')+x(f).toFixed(2)+' '+pointY(v).toFixed(2)).join(' ')
  return <div className="voice-track">
    <div className="pron-row phrase-bars">
      <div className="pron-label">{t('セリフ','Phrases')}<span className="spring"/><small>{t('両端で伸縮','Drag ends to trim')}</small></div>
      <div className="pron-lane" ref={pane} onPointerDown={empty}>
        {phrases.map(p=>bar(p))}
        {(!q||p.range&&p.slot===undefined)&&bar()}
      </div>
    </div>
    {q?<div className="sound-lines" ref={lanes} data-muted={!q.active}>
      {row(t('読み・長さ','Reading & length'),<>
        {q.notes.map((v,i)=>{
          if(!visible(v.lo,v.hi))return null
          const w=Math.max(1,(v.hi-v.lo)*dx)
          return <button key={i} title={v.text+' · '+v.lo+' – '+(v.hi-1)+' F'} aria-current={note===i} style={{left:x(v.lo),width:w}}
            onPointerDown={e=>{if(e.shiftKey||picking){e.stopPropagation();box(e)}else select(q,i,true)}}>
            {w>=14&&<span>{v.pause?t('間','Rest'):v.text}</span>}
            {w>=33&&<small>{v.hi-v.lo} F{v.lock?' ◆':''}</small>}
          </button>})}
        {q.notes.map((n,i)=>i&&visible(n.lo,n.lo)?<i className="note-edge" key={i} data-chosen={edgeSel.includes(i)}
          style={{left:x(n.lo+(edgeSel.includes(i)?p.shift??0:0))}}
          title={t('ドラッグすると前後の音の長さを調整できます。Ctrlを押すと近い音から長さが変わります。Shift＋ドラッグで複数の仕切りを選べます。','Drag to adjust the sounds on either side. Hold Ctrl to adjust the nearest sounds first. Shift+drag to select several boundaries.')}
          onPointerDown={e=>boundary(e,i)}/>:null)}
        {p.selection&&<div className="pron-box" style={{left:p.selection[0],width:p.selection[1]-p.selection[0]}}/>}
      </>,52,'reading-row')}
      {row(t('口の開き','Opening'),<>
        <div className="pron-active" style={bounds({start:q.notes[note].lo,end:q.notes[note].hi})}/>
        <svg width={width} height={openH}><path d={path} stroke="var(--hot)" strokeWidth="1.6" fill="none"/></svg>
        {q.notes.map((v,i)=>{
          if(!visible(v.lo,v.hi))return null
          const value=(j:boolean)=>p.point?.[0]===i&&p.point[2]===j?p.point[1]:j?v.junction:pct(v.level)
          return <span key={i}>
            {v.parts.length>0&&<button aria-current={note===i} className="open-point" title={v.text+'　'+value(false)+'%'} disabled={v.lock}
              style={{left:x(v.peak),top:pointY(value(false)/100)}} onPointerDown={e=>point(e,i,false)}/>}
            {v.editable&&dx*(v.hi-v.lo)>19&&<button className="open-point join" title={t('つなぎ','Join')+'　'+value(true)+'%'}
              style={{left:x(v.lo),top:pointY(value(true)/100)}} onPointerDown={e=>point(e,i,true)}/>}
          </span>})}
      </>,openH,'opening')}
      {split&&q.parts.map(([name,segments])=>row(name,segments.map(v=>{
        const n=q.notes[v.note]
        const extra=p.extend&&p.extend[0]===v.note&&p.extend[1]===name?p.extend[2]:v.extra
        const from=v.times[0]+v.extra[0]-extra[0],to=v.times[3]-v.extra[1]+extra[1]
        if(!visible(from,to))return null
        const y=22-18*n.level*v.weight*q.gain
        function handle(e:PE,side:number){
          if(n.lock)return
          select(q!,v.note)
          drag(e,({x},done)=>{
            const pair:Pair=[...v.extra]
            pair[side]=clamp(pair[side]+Math.round(x/dx)*(side?1:-1),0,v.limits[side])
            if(done){cancel();void action({kind:'overlap',note:v.note,name,extra:pair})}
            else preview({extend:[v.note,name,pair]})
          },cancel)
        }
        return <div key={v.note} aria-current={note===v.note} className="blend-note" style={bounds({start:from,end:to})}
          onClick={()=>select(q,v.note)} title={name+'　'+t('前 ','Before ')+extra[0]+' F　'+t('後 ','After ')+extra[1]+' F'}>
          <svg width="100%" height={24}><path d={'M0 23 L'+((v.times[1]-from)*dx)+' '+y+' L'+((v.times[2]-from)*dx)+' '+y+' L'+((to-from)*dx)+' 23Z'}/></svg>
          {!!v.limits[0]&&<i onPointerDown={e=>handle(e,0)}/>}
          {!!v.limits[1]&&<i className="end" onPointerDown={e=>handle(e,1)}/>}
        </div>
      }),30,'blend-row'))}
    </div>:<div className="pron-intro" onPointerDown={empty}>
      <strong>{t('トラックをドラッグして、セリフの区間を選びます。','Drag across the track to select a range for the phrase.')}</strong>
      <span>{t('「読み」にひらがなかカタカナを入力し、Enterを押してください。','Enter hiragana or katakana in Reading and press Enter.')}</span>
    </div>}
  </div>
}
