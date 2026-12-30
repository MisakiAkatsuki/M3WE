import {commandKey} from './platform'
import {composing} from './typing'
import {useEffect,useMemo,useLayoutEffect,useState,useRef} from 'react'
import {adjustItems} from './Adjust'
import {Grip,detached,enlarged} from './Dock'
import {SceneEnd} from './SceneEnd'
import type {PointerEvent as PE} from 'react'
import {doc,clock,playhead,anticipateFrame,isLight,send,t,countLabel,burst,equal,timecode,clamp,navigation} from './store'
import type {Workspace,Track,SheetRow} from './store'
import {EventName,EventTools,RecordTools} from './SceneTracks'
import {Btn,CommandStrip,Menu,Icon,NumberBox,divider,Switch,useBounds} from './widgets'
import type {SymbolName} from './widgets'
import {AudioTrack} from './AudioTrack'
import {sourceUsage,SourceContext,SourceShade} from './Sequence'
import {CutList} from './CutList'
import {MarkerMenu,keyItems,rangeItems,timeOp,openTime} from './TimeTools'
import {canMakeClip,TrackName,commandClip,clipSpan,clipRows,expandRow,togglePart} from './ClipTracks'
import {MediaName,MediaLane,MediaTools,MediaKeyTools,mediaRows} from './MediaTracks'
import {useMedia} from './Media'
import {DialogueToolbar} from './Dialogue'
import {SoundTrack} from './SoundTrack'
import {gripAt,gripTitle,horizontal,deform} from './GraphRegion'
import type {Boundary,Vertical} from './GraphRegion'
import {drawGraph,curveAtPoint,useTrace} from './GraphCanvas'
import type {Handle,Hit,Results,Ghost} from './GraphCanvas'
import './timeline.css'
export type Mode='list'|'graph'|'expression'|'clips'
const ruler=27, margin=15, hints=7
import {easeOpen,shapes as curves,shapeNames,useEase} from './Curves'
function scaleStep(dx:number){
  for(const m of [1,10,100,1000,10000,100000,1000000]){
    for(const n of [1,2,5])if(m*n*dx>=54)return m*n
  }
  return 1_000_000
}
type Move={selection?:Promise<boolean>,grip?:Boundary,pointer:number,mx:number,mapValue?:Results['value'],type:'stretch'|'marker'|'start'|'end'|'range'|'key'|'select'|'pan'|'clip-left'|'clip-right'|'clip'|'control',from:number,to:number,y:number,y2:number,row:number,keys:number[],track?:SheetRow,ctrl:boolean,subtract:boolean,handle?:Handle,point?:Hit,ghost?:Ghost,graph?:boolean}
import {minViewSpan,ReturnToPlayhead,useTimeWindow} from './TimeWindow'
import {TimeOverview,TimeZoom} from './TimeNavigator'
const workHeight=10, gripWidth=10
type WorkPart='start'|'end'|'range'
function workPart(type:Move['type']|undefined):type is WorkPart{
  return type==='start'||type==='end'||type==='range'
}
// Draw and pick the same grips. On short spans move them outwards so
// both ends can still be resized and the centre can still be dragged.
function workArea(start:number,end:number,width:number){
  const left=Math.round(start),right=Math.round(end),mid=Math.floor((left+right)/2)
  const first=Math.min(left+7,mid-3)-gripWidth,last=Math.max(right-7,mid+4)
  const showFirst=left>=0&&left<width,showLast=right>=0&&right<width
  const from=clamp(left,0,width),to=clamp(right,0,width)
  const fillStart=clamp(Math.min(left,first+gripWidth),0,width),fillEnd=clamp(Math.max(right,last),0,width)
  function hit(px:number,y:number):WorkPart|undefined{
    if(y<ruler-workHeight||y>=ruler)return
    if(showFirst&&px>=first&&px<first+gripWidth)return 'start'
    if(showLast&&px>=last&&px<last+gripWidth)return 'end'
    if(px>=(showFirst?first+gripWidth:left)&&px<(showLast?last:right))return 'range'
  }
  return {left,right,from,to,fillStart,fillEnd,first,last,showFirst,showLast,hit}
}
function rangeChange(m:Move,s:Workspace){
  const [a,b]=s.range
  if(m.type==='start')return [clamp(m.to,0,b),b]
  if(m.type==='end')return [a,clamp(m.to,a,s.end)]
  const delta=clamp(m.to-m.from,-a,s.end-b)
  return [a+delta,b+delta]
}
function diamond(ctx:CanvasRenderingContext2D,x:number,y:number,r:number,color:string){
  ctx.beginPath();ctx.moveTo(x,y-r);ctx.lineTo(x+r,y);ctx.lineTo(x,y+r);ctx.lineTo(x-r,y);ctx.closePath()
  ctx.fillStyle=color;ctx.fill()
}
type TimelineProps={s:Workspace,mode:Mode,change:(m:Mode)=>void}
export function Timeline(props:TimelineProps){
  const media=useMedia()
  const [list,setList]=useState(false)
  const [jump,setJump]=useState<number>()
  const view=props.s.project.active===0&&<Switch className="cut-view" label={t('シーケンスの表示','Sequence view')}
    options={[[ 'timeline',t('タイムライン','Timeline')],['cuts',t('カット一覧','Cut list')]]}
    value={list?'cuts':'timeline'} change={key=>{
      if((key==='cuts')===list)return
      media.close();setJump(undefined);setList(key==='cuts')
    }}/>
  if(view&&list)return <CutList s={props.s} view={view} open={frame=>{setJump(frame);setList(false)}}/>
  return <Tracks {...props} view={view} jump={jump}/>
}
function Tracks({s,mode,change,view,jump}:TimelineProps&{view:React.ReactNode,jump?:number}){
  const [panel,panelSize]=useBounds<HTMLElement>()
  const topTabs=panelSize.h>=panelSize.w
  const large=enlarged.use()
  const standalone=large==='timeline'||detached==='timeline'||s.prefs.layout.detached.includes('view')
  const [host,{w,h}]=useBounds<HTMLDivElement>()
  const light=isLight.use()
  const canvas=useRef<HTMLCanvasElement>(null)
  const valueRuler=useRef<HTMLCanvasElement>(null)
  const channels=useRef<HTMLDivElement>(null)
  const cursor=useRef<HTMLDivElement>(null)
  const [format,formatSet]=useState('keys')
  const [durations,setDurations]=useState(false)
  const [filter,setFilter]=useState(s.display.index?'display':'keyed')
  const priorFilter=useRef('keyed')
  useEffect(()=>{
    if(s.display.index){
      if(filter!=='display')priorFilter.current=filter
      setFilter('display')
    }else if(filter==='display')setFilter(priorFilter.current)
    scrollTo(0)
  },[s.actor,s.tab,s.display.index])
  const ease=useEase(s),easeExpanded=easeOpen.use()
  const [trackScroll,scrollTracks]=useState(0)
  const [clipScroll,scrollClips]=useState(0)
  const scroll=mode==='clips'?clipScroll:trackScroll
  const scrollTo=mode==='clips'?scrollClips:scrollTracks

  const [motion,setMotion]=useState<Move|null>(null)
  // Provide immediate feedback on the active lane without predicting a
  // change to the document. A reply, rejection or newer workspace wins.
  const [press,setPress]=useState<{version:number,mode:Mode,graph:boolean,track:SheetRow,frames:number[]}|null>(null)
  const pressed=press?.version===s.v&&press.mode===mode?press:null
  const [graphHover,setGraphHover]=useState(false)
  const seeking=useRef<{pointer:number,origin:number,at:number,moved:boolean}|null>(null)
  const width=Math.max(0,w-2*margin)
  const {start:a,end:b,windowTo,center,reveal,zoomAround}=useTimeWindow(s,width)
  const timeView={start:a,end:b,last:s.end,minSpan:minViewSpan,windowTo}
  const dx=width/Math.max(1,b-a)
  const x=(n:number)=>margin+(n-a)*dx
  const usage=useMemo(()=>sourceUsage(s.project),[s.project])
  const frame=(mx:number)=>clamp(Math.round(a+(mx-margin)/Math.max(.0001,dx)),0,s.end)
  const marks=Object.keys(s.markers).map(Number)
  const nearby=(mx:number,distance=7)=>marks.filter(f=>Math.abs(mx-x(f))<distance).sort((i,j)=>Math.abs(mx-x(i))-Math.abs(mx-x(j)))[0]
  const divisions=scaleStep(dx)
  const graph=mode==='graph',clips=mode==='clips',expression=mode==='expression'
  const rowHeight=clips?32:22
  const media=useMedia()
  const [channelsOpen,showChannels]=useState(new Set<number>())
  const [expanded,toggle]=useState<Set<string>>(new Set())
  const [inline,inlineSet]=useState(false)
  const [speed,speedSet]=useState(false)
  const [solo,soloSet]=useState(false)
  const [hud,showHud]=useState(true)
  const plotted=useRef<Results|null>(null)
  const [region,regionSet]=useState(false)
  const [levels,normalize]=useState(false)
  const [vertical,scaleY]=useState<Vertical|null>(null)
  useEffect(()=>{scaleY(null)},[s.tab,speed,solo,s.axis,levels,JSON.stringify(s.target)])
  useEffect(()=>{
    const abort=(e:KeyboardEvent)=>{
      if((motion||seeking.current)&&e.key==='Escape'&&!composing(e)){
        e.preventDefault();cancelMotion()
      }
    }
    window.addEventListener('keydown',abort,true)
    return ()=>window.removeEventListener('keydown',abort,true)
  },[!!motion,s.tab,mode])
  const verticalZoom=(factor:number)=>{
    const view=plotted.current?.view
    if(view)scaleY({...view,span:clamp(view.span*factor,1e-5,1e8)})
  }
  const sceneRow=s.events.active
  const focused=(r:SheetRow)=>!r.media&&equal(r.target,sceneRow??s.target)&&(r.axis==null||r.axis===s.axis)&&r.part!=='summary'&&
    (!r.part||r.bands[0].editingBase===(r.part==='base'))
  const ordinaryRows=useMemo<SheetRow[]>(()=>{
    if(clips)return s.project.active===0?[]:clipRows(s)
    const list:SheetRow[]=[...s.rows.slice(0,3),...s.events.rows,...s.rows.slice(3)]
    if(filter==='axes'){
      const r=s.rows.find(r=>equal(r.target,s.target))
      if(!r)return []
      return s.labels.map((name,axis)=>({...r,axis,name,bands:[],frames:s.graph.map(k=>k.f)}))
    }
    if(filter==='display'&&s.display.index)return s.display.rows.flatMap(i=>{
      const row=s.rows[i]
      return row?expandRow(row,expanded.has(JSON.stringify(row.target))):[]
    })
    if(filter==='picked'&&s.handles.picked.length){
      const wanted=new Set(s.handles.picked)
      return s.rows.flatMap(r=>typeof r.target==='object'&&'Bone' in r.target&&wanted.has(r.target.Bone[1])?
        expandRow(r,expanded.has(JSON.stringify(r.target))):[])
    }
    return list.filter(r=>filter==='all'||filter==='keyed'&&(r.frames.length||r.bands.length||focused(r))||
      r.kind===filter||filter==='scene'&&!['bone','morph'].includes(r.kind))
      .flatMap<SheetRow>(r=>r.kind==='event'?[r]:expandRow(r,expanded.has(JSON.stringify(r.target))))
  },[s.rows,s.target,s.events,s.labels,s.graph,filter,expanded,clips,s.clips,s.display,s.handles.picked])
  const rows=useMemo<SheetRow[]>(()=>{
    if(!clips&&(mode!=='list'||!['all','keyed','scene'].includes(filter)))return ordinaryRows
    return [...mediaRows(s,media.desk.layers,clips,channelsOpen,filter==='keyed'),...ordinaryRows]
  },[ordinaryRows,media.desk.layers,s.rig.cuts,s.project.active,s.english,clips,mode,filter,channelsOpen])
  useEffect(()=>{
    if(filter==='picked'&&!s.handles.picked.length)setFilter(s.display.index?'display':'keyed')
  },[s.handles.picked,filter,s.display.index])
  const inList=inline&&mode==='list'&&h>138&&!sceneRow
  useEffect(()=>{
    if(!sceneRow||mode!=='list')return
    if(!rows.some(focused))setFilter('scene')
  },[JSON.stringify(sceneRow),mode])
  useEffect(()=>{
    if(graph&&sceneRow)void send('choose',{target:s.target})
  },[graph,JSON.stringify(sceneRow)])
  const listHeight=inList?Math.max(2*rowHeight+ruler+hints*2,Math.floor(h*.48)):h
  const graphTop=graph?ruler:inList?listHeight:h
  const count=Math.max(1,Math.floor((listHeight-ruler-hints*2)/rowHeight))
  const start=clamp(scroll,0,Math.max(0,rows.length-count))
  const visible=rows.slice(start,start+count)
  // Each triangle maps to the nearest hidden row at that exact frame.
  // Use this table for drawing, hover text and clicks even when zoomed out.
  const edges=useMemo(()=>{
    const above=new Map<number,number>(),below=new Map<number,number>()
    if(!expression&&!graph){
      const collect=(map:Map<number,number>,first:number,dir:number)=>{
        for(let i=first;i>=0&&i<rows.length;i+=dir){
          for(const f of rows[i].frames)if(f>=a&&f<=b&&!map.has(f))map.set(f,i)
        }
      }
      collect(above,start-1,-1)
      collect(below,start+count,1)
    }
    return {above,below}
  },[expression,graph,rows,start,count,a,b])
  function edgeAt(mx:number,y:number){
    if(graph||y<ruler||y>=listHeight)return null
    const side=y<ruler+hints?edges.above:y>=listHeight-hints?edges.below:null
    if(!side)return null
    let best=6, hit:{index:number,frame:number}|null=null
    for(const [frame,index] of side){
      const distance=Math.abs(x(frame)-mx)
      if(distance<best){best=distance;hit={index,frame}}
    }
    return hit
  }
  // A mode switch alone must not reset the user's place in the track list.
  useLayoutEffect(()=>{scrollTracks(0);scrollClips(0)},[s.actor])
  useLayoutEffect(()=>{setMotion(null);seeking.current=null},[mode,s.tab,s.actor])
  const layerId=media.layer?.id
  const layerRow=clips&&layerId!=null?rows.findIndex(r=>!r.media?.field&&r.media?.layers.some(l=>l.id===layerId)):-1
  useLayoutEffect(()=>{
    if(layerRow>=0&&(layerRow<start||layerRow>=start+count))scrollClips(Math.max(0,layerRow-Math.floor(count/2)))
  },[layerRow,layerId])
  const revealMedia=(base=false)=>{
    const i=base?rows.findIndex(r=>r.media?.type==='sequence'||r.media?.type==='camera'):Math.max(0,layerRow)
    if(i>=0&&(i<start||i>=start+count))scrollClips(Math.max(0,i-Math.floor(count/2)))
  }
  const initialCut=useRef(jump)
  useLayoutEffect(()=>{
    if(initialCut.current==null||!w||!h)return
    reveal(initialCut.current,initialCut.current)
    revealMedia(true)
    initialCut.current=undefined
  },[w,h])
  const returnRow=useRef('')
  const rowKey=JSON.stringify([s.target,sceneRow,filter,inList,s.axis,s.actor])
  useLayoutEffect(()=>{
    if(mode!=='list'||rowKey===returnRow.current)return
    returnRow.current=rowKey
    const i=rows.findIndex(focused)
    if(i>=0&&(i<start||i>=start+count))scrollTracks(Math.max(0,i-Math.floor(count/2)))
  },[rowKey,mode])
  const toggleRow=async(r:Track)=>{
    const key=JSON.stringify(r.target)
    if(expanded.has(key)&&r.bands[0]?.editingBase){
      if(!await send('choose',{target:r.target,base:false}))return
    }
    toggle(before=>{const next=new Set(before);if(!next.delete(key))next.add(key);return next})
    if(visible.indexOf(r)>=count-2)scrollTo(Math.max(0,rows.indexOf(r)-1))
  }
  const adjusting=motion&&workPart(motion.type)?motion:undefined
  const range=adjusting?rangeChange(adjusting,s):s.range
  const bar=workArea(x(range[0]),x(range[1]),w)
  const group=s.axis<3?0:3
  const shortGraph=s.labels.length>=3&&s.axis<6
  const axes=s.labels.map((_,i)=>i).filter(i=>solo?i===s.axis:shortGraph?i>=group&&i<group+3:i===s.axis)
  const normalized=levels&&!speed&&axes.length>1
  // Start evaluating the actual curve while approaching the Graph tab.
  // Nothing is painted in the list and a click shares any in-flight request.
  const showPlot=graph||inList
  useLayoutEffect(()=>{
    const list=channels.current
    const row=list?.querySelector<HTMLButtonElement>('button[aria-current=true]')
    if(!row||!list)return
    const top=row.offsetTop,bottom=top+row.offsetHeight
    if(top<list.scrollTop)list.scrollTop=top
    else if(bottom>list.scrollTop+list.clientHeight)list.scrollTop=bottom-list.clientHeight
  },[s.axis,graph,inList,h])
  const preparePlot=graphHover&&mode==='list'&&!sceneRow&&!clock.get().playing
  const samples=useTrace(s,showPlot||preparePlot,a,b,w,axes,speed,mode==='list'&&!sceneRow)
  // The HUD uses the same stream as the diamond, including the original
  // channel underneath an editable clip. A speed is never a position.
  const plotSelection=pressed?.graph?pressed.frames:s.selection
  const selectedFrame=plotSelection[0]
  const layer=s.overlay?.spans.findIndex(k=>!k.base&&k.lo<=selectedFrame&&selectedFrame<=k.hi)??-1
  const selectedKeys=layer<0?(s.overlay?.base??s.graph):s.overlay!.spans[layer].keys
  const selectedValue=plotSelection.length===1?(speed?
    samples?.[layer+1]?.find(p=>p[0]===selectedFrame)?.[1+axes.indexOf(s.axis)]:
    selectedKeys.find(k=>k.f===selectedFrame)?.v[s.axis]):undefined
  const active=s.rows.find(r=>equal(r.target,s.target))
  const canEase=ease.enabled
  const scrub=useMemo(()=>burst(async(p:{frame:number,preview:boolean,release:()=>void})=>{
    try{await send('seek',{frame:p.frame,preview:p.preview},s.tab)}
    finally{p.release()}
  }),[s.tab])

  function scrollBy(delta:number){
    scrollTo(clamp(start+delta,0,Math.max(0,rows.length-count)))
  }
  const intent=navigation.use()
  const lastIntent=useRef(intent)
  useEffect(()=>{
    if(!intent||intent===lastIntent.current)return
    lastIntent.current=intent
    const op=intent.action
    if(op==='center')center(playhead.get())
    if(op==='phrase'&&intent.span)reveal(...intent.span)
    if(op==='all')windowTo(0,s.end)
    if(op==='range')windowTo(...s.range)
    if(op==='in'||op==='out')zoomAround(playhead.get(),op==='in'?.7:1.4)
    if(op==='axis')soloSet(v=>!v)
    if(op==='boneKeys')setFilter('picked')
    if(op==='selection'||op==='boneKeys'||op==='audition'){
      const span=intent.span??s.time.span??[clock.get().at,clock.get().at]
      const pad=Math.max(4,Math.round((span[1]-span[0])*.1))
      windowTo(span[0]-pad,span[1]+pad)
      if(op==='audition')return
      const idx=rows.findIndex(focused)
      if(idx>=0)scrollTo(Math.max(0,idx-Math.floor(count/2)))
    }
  },[intent])
  const paint=()=>{
    const el=canvas.current
    if(!el||w<=1||h<=1)return
    const ratio=devicePixelRatio,c=el.getContext('2d',{alpha:false,desynchronized:true})!
    if(el.width!==Math.round(w*ratio))el.width=Math.round(w*ratio)
    if(el.height!==Math.round(h*ratio))el.height=Math.round(h*ratio)
    c.setTransform(ratio,0,0,ratio,0,0)
    const style=getComputedStyle(el)
    const palette:Record<string,string>={}
    const color=(n:string)=>palette[n]??=(style.getPropertyValue('--'+n).trim())
    const hot=color('hot'),blue=color('accent'),text=color('text'),soft=color('soft')
    const rect=(x:number,y:number,w:number,h:number,col:string)=>{c.fillStyle=col;c.fillRect(x,y,w,h)}
    const line=(n:number,top:number,len:number,col:string)=>rect(Math.round(n),top,1,len,col)
    rect(0,0,w,h,color('track'));rect(0,0,w,ruler,color('layer'))
    if(!graph&&!expression){
      visible.forEach((r,i)=>{
        const y=ruler+hints+i*rowHeight
        const current=r.clip?r.clip.index===s.clips.index:focused(r)&&
          (!r.part||r.part!=='summary'&&r.bands[0].editingBase===(r.part==='base'))
        if(current)rect(0,y,w,rowHeight,color('chosen'))
        else if(i%2===0)rect(0,y,w,rowHeight,color('lane'))
        rect(0,y+rowHeight-1,w,1,color('row-rule'))
      })
    }
    c.font='11px "Segoe UI", "Yu Gothic UI", sans-serif';c.textAlign='center';c.textBaseline='middle'
    const minor=format==='grid'&&dx>=4?1:Math.max(1,divisions/5)
    for(let f=Math.floor(a/minor)*minor;f<=b+minor;f+=minor){
      const major=Math.abs(f/divisions-Math.round(f/divisions))<.0001
      if(major||dx>=4||format==='grid')line(x(f),ruler,h-ruler,color(major?'grid':'grid2'))
      if(major){
        line(x(f),ruler-workHeight-2,2,color('faint'))
        c.fillStyle=soft
        c.fillText(String(Math.round(f)),x(f),10)
      }
    }
    // Dim only the background. Keys, curves, markers and labels stay legible.
    rect(0,ruler,bar.from,h-ruler,color('outside-range'))
    rect(bar.to,ruler,w-bar.to,h-ruler,color('outside-range'))
    if(bar.showFirst)line(bar.left,ruler,h-ruler,color('range-boundary'))
    if(bar.showLast&&bar.left!==bar.right)line(bar.right,ruler,h-ruler,color('range-boundary'))
    for(const mark of marks){
      const position=x(motion?.type==='marker'&&motion.from===mark?motion.to:mark)
      if(position<0||position>w)continue
      c.fillStyle=hot;c.beginPath();c.moveTo(position-5,0);c.lineTo(position+5,0);c.lineTo(position,6);c.fill()
      c.globalAlpha=.45;line(position,ruler,Math.max(h-ruler,1),hot);c.globalAlpha=1
    }
    c.save();c.beginPath();c.rect(0,ruler,w,h-ruler);c.clip()
    if(!graph&&!expression){
      visible.forEach((r,n)=>{
        const y=ruler+hints+(n+.5)*rowHeight,same=focused(r)
        if(r.media)return
        if(r.clip){
          const clip=r.clip,span=clipSpan(clip,motion)
          const left=x(span.start),right=x(span.end),width=Math.max(8,right-left)
          const active=s.clips.index===clip.index
          c.globalAlpha=clip.muted?.32:1
          c.fillStyle=active?color('chosen'):color('layer')
          c.fillRect(left,y-9,width,18)
          if(clip.layer&&width>8&&(clip.blend.head||clip.blend.tail)){
            const scale=width/Math.max(1,clip.end-clip.start)
            c.save();c.strokeStyle=active?hot:blue;c.lineWidth=1.5;c.beginPath()
            if(clip.blend.head){c.moveTo(left,y+9);c.lineTo(left+clip.blend.head*scale,y-8)}
            if(clip.blend.tail){c.moveTo(left+width-clip.blend.tail*scale,y-8);c.lineTo(left+width,y+9)}
            c.stroke();c.restore()
          }
          rect(left,y-9,width,2,active?hot:blue)
          for(const at of [left,left+width-3])rect(at,y-6,3,12,active?hot:soft)
          if(width>34){
            c.save();c.beginPath();c.rect(left+6,y-9,width-12,18);c.clip()
            const title=clip.name.replace(/\s+\d+–\d+ F$/,'')
            c.fillStyle=text;c.textAlign='left';c.fillText(title+'    '+span.start+' – '+span.end+' F',Math.max(6,left+7),y+1)
            c.restore()
          }
          c.globalAlpha=1
          return
        }
        if(format==='bar'&&r.frames.length>1)rect(x(r.frames[0]),y-5,x(r.frames.at(-1)!)-x(r.frames[0]),10,color('chosen'))
        if(durations){
          c.fillStyle=soft;c.textAlign='center'
          for(let i=1;i<r.frames.length;i++){
            const first=r.frames[i-1],last=r.frames[i]
            if(first>b||last<a||dx*(last-first)<40)continue
            const label=(last-first)+' F'
            if(c.measureText(label).width+18<dx*(last-first))c.fillText(label,x((first+last)/2),y)
          }
        }
        const selected=new Set(pressed?.track===r?pressed.frames:r.selected)
        const front=new Set<number>()
        for(const band of r.bands){
          c.globalAlpha=r.part==='base'?.07:.18
          rect(x(band.lo)-2,y-10,Math.max(5,x(band.hi)-x(band.lo)+4),20,blue)
          for(const f of band.front)front.add(f)
          if(!r.part||r.part==='summary'){
            c.globalAlpha=.56;c.strokeStyle=soft;c.lineWidth=1
            for(const f of band.base){
              const at=x(f),v=6
              c.beginPath();c.moveTo(at-v,y);c.lineTo(at,y-v);c.lineTo(at+v,y);c.lineTo(at,y+v);c.closePath();c.stroke()
            }
          }
          c.globalAlpha=1
        }
        for(const f of r.frames){
          if(f<a-2||f>b+2)continue
          const sel=selected.has(f)
          diamond(c,x(f),y,sel?5.5:4.2,sel?hot:r.part!=='base'&&front.has(f)?blue:same?text:soft)
          if(sel&&motion?.type==='key')diamond(c,x(f+motion.to-motion.from),y,5.5,hot)
        }
      })
      for(const upper of [true,false]){
        const frames=(upper?edges.above:edges.below).keys()
        const y=upper?ruler:listHeight
        c.fillStyle=soft
        for(const f of frames){
          const n=x(f)
          c.beginPath();c.moveTo(n,y+(upper?1:-1));c.lineTo(n-3,y+(upper?6:-6));c.lineTo(n+3,y+(upper?6:-6));c.fill()
        }
      }
    }

    if(graph||inList){
      if(inList){rect(0,listHeight,w,1,color('line'));rect(0,listHeight+1,w,h-listHeight-1,color('track'))}
      plotted.current=drawGraph(c,s,axes,speed,color,x,graphTop,w,h,samples,motion?.ghost,region,normalized,vertical,plotSelection,valueRuler.current)
    }else plotted.current=null
    if(motion?.type==='select'){
      const pickColor=motion.subtract?color('danger'):blue
      c.lineWidth=1;c.strokeStyle=pickColor
      const left=x(motion.from),length=x(motion.to)-left
      c.globalAlpha=.18;rect(left,motion.y,length,motion.y2-motion.y,pickColor);c.globalAlpha=1
      c.strokeRect(left,motion.y,length,motion.y2-motion.y)
    }
    c.restore()
  }
  // Keep the cursor independent. A change to the playhead alone must not
  // repaint a full high-DPI canvas or rebuild the offscreen-key index.
  // A press/release without a drag has no ghost to draw. Only the new
  // selection or cursor needs painting, not the intervening pointer states.
  const paintMotion=motion?.type==='pan'||
    (motion?.type==='key'&&motion.from===motion.to&&!motion.ghost)?null:motion
  useLayoutEffect(paint,[w,h,light,mode,inList,rows,start,count,a,b,format,durations,
    s.target,s.axis,s.range,s.markers,s.clips.index,s.english,paintMotion,
    showPlot&&s.graph,showPlot&&s.overlay,showPlot&&s.selection,showPlot&&s.tick.values,
    solo,speed,normalized,vertical,region,showPlot&&samples,pressed])
  function showCursor(at:number){
    const el=cursor.current
    if(!el)return
    el.hidden=at<a-.01||at>b+.01
    el.style.transform='translateX('+Math.round(x(at))+'px)'
  }
  useLayoutEffect(()=>{
    const position=()=>showCursor(playhead.get())
    position()
    return playhead.listen(position)
  },[a,b,w,mode])
  function seek(frame:number,preview:boolean){
    void scrub({frame,preview,release:anticipateFrame(s.tab,frame)})
  }
  function cancelMotion(){
    const drag=seeking.current
    if(drag){
      seeking.current=null
      seek(drag.origin,false)
    }
    setMotion(null)
  }
  function pos(e:PE){
    const box=e.currentTarget.getBoundingClientRect(),mx=e.clientX-box.left,y=e.clientY-box.top
    return {mx,y,f:commandKey(e)&&(y<ruler||motion?.type==='key'||motion?.type==='stretch'||motion?.type==='range')?nearby(mx)??frame(mx):frame(mx),row:Math.floor((y-ruler-hints)/rowHeight)}
  }
  function down(e:PE<HTMLCanvasElement>){
    if(e.button===2||motion||seeking.current)return
    const {mx,y,f,row}=pos(e)
    const mark=y<8?nearby(mx):undefined
    const part=bar.hit(mx,y)
    const onGraph=graph||inList&&y>=listHeight
    let type:Move['type']='select',keys=s.selection,selection:Promise<boolean>|undefined
    const track=onGraph?active:visible[row]
    let grip:Boundary|undefined,handle:Handle|undefined,point:Hit|undefined
    if(e.button===1)type='pan'
    else if(y<ruler){
      if(mark!=null){if(e.detail>1){openTime('markers');return}type='marker'}
      else if(part)type=part
      else{
        // A press is a complete seek. Only an actual drag needs previews
        // and a final inspector refresh. Keep this off the canvas paint path.
        e.currentTarget.setPointerCapture(e.pointerId)
        seeking.current={pointer:e.pointerId,origin:Math.round(clock.get().at),at:f,moved:false}
        seek(f,false)
        return
      }
    }else if(!onGraph&&(y<ruler+hints||y>=listHeight-hints)){
      const found=edgeAt(mx,y)
      if(found)scrollTo(Math.max(0,found.index-Math.floor(count/2)))
      return
    }else if(track?.media){
      media.close()
      return
    }else if(track?.clip){
      media.close()
      const {start,end}=track.clip,l=x(start),r=Math.max(l+8,x(end))
      if(mx<l-3||mx>r+3)return
      type=r-l>12&&Math.abs(mx-l)<=6?'clip-left':r-l>12&&Math.abs(mx-r)<=6?'clip-right':'clip'
      void commandClip('select',track.clip)
    }else if(track){
      media.close()
      if(onGraph){
        const plot=plotted.current
        grip=gripAt(plot?.grips,mx,y)
        handle=plot?.controls.find(p=>Math.hypot(p.x-mx,p.y-y)<6)
        point=plot?.points.filter(p=>Math.hypot(p.x-mx,p.y-y)<7).sort((a,b)=>Math.hypot(a.x-mx,a.y-y)-Math.hypot(b.x-mx,b.y-y)||Number(a.axis!==s.axis)-Number(b.axis!==s.axis))[0]
      }
      let hit=point?.f
      if(!onGraph){
        let best=6
        for(const k of track.frames){
          const distance=Math.abs(x(k)-mx)
          if(distance<best){hit=k;best=distance}
        }
      }
      if(grip){type='stretch'}
      else if(handle){type='control'}
      else if(hit!==undefined){
        type='key'
        const set=new Set(onGraph?s.selection:track.selected)
        const was=set.has(hit)
        if(commandKey(e)&&was)set.delete(hit)
        else{if(!commandKey(e)&&!e.shiftKey&&!was)set.clear();set.add(hit)}
        keys=[...set]
        if(!onGraph&&(commandKey(e)||e.shiftKey&&!was)){
          selection=send('pick',{items:[{target:track.target,frames:[hit],base:togglePart(track),remove:commandKey(e)&&was}],add:true})
        }else if(!was||commandKey(e)||onGraph||track.part==='summary'||track.axis!=null){
          const local=!onGraph&&!inList&&!was&&!commandKey(e)&&!e.shiftKey&&track.kind!=='event'&&
            track.axis==null&&!track.bands.length
          // Show the press immediately on a known graph layer. The reply
          // remains authoritative for source changes and merged selections.
          const preview=local||onGraph&&point?.axis===s.axis&&point.base==null?
            {version:s.v,mode,graph:onGraph,track,frames:[...keys].sort((a,b)=>a-b)}:null
          if(preview)setPress(preview)
          selection=send('choose',{target:track.target,axis:point?.axis??track.axis,base:onGraph?point?.base:togglePart(track),frames:keys})
          if(preview)void selection.finally(()=>setPress(current=>current===preview?null:current))
        }
        if(commandKey(e)&&was)return
      }
    }else return
    e.currentTarget.setPointerCapture(e.pointerId)
    const origin=type==='start'?range[0]:type==='end'?range[1]:type==='range'?frame(mx):mark??f
    setMotion({type,grip,selection,pointer:e.pointerId,mx,mapValue:onGraph?plotted.current?.value:undefined,subtract:commandKey(e)&&e.shiftKey,from:origin,to:origin,row,y,y2:y,keys,track,ctrl:commandKey(e)||e.shiftKey,handle,point:grip?undefined:point,graph:onGraph})
  }
  function move(e:PE<HTMLCanvasElement>){
    const {mx,f,y}=pos(e)
    const drag=seeking.current
    if(drag){
      if(drag.pointer===e.pointerId&&drag.at!==f){
        drag.at=f;drag.moved=true
        seek(f,true)
      }
      return
    }
    if(!motion){
      const clip=visible[Math.floor((y-ruler-hints)/rowHeight)]?.clip
      const grip=gripAt(plotted.current?.grips,mx,y)
      const control=plotted.current?.controls.some(p=>Math.hypot(p.x-mx,p.y-y)<6)
      const mark=y<8?nearby(mx):undefined
      const edge=edgeAt(mx,y)
      const part=bar.hit(mx,y)
      if(e.currentTarget.dataset.area!==(part??''))e.currentTarget.dataset.area=part??''
      const title=part==='start'?t('再生開始を変更','Drag to set playback start')+'　'+range[0]+' F':
        part==='end'?t('再生終了を変更','Drag to set playback end')+'　'+range[1]+' F':
        part==='range'?t('再生範囲を移動','Drag to move playback range')+'　'+range[0]+' – '+range[1]+' F':
        grip?gripTitle(grip.edge):edge?rows[edge.index].name+'　'+edge.frame+' F　'+t('行を中央に表示','Center this row'):
        mark==null?'':mark+' F　'+s.markers[mark]
      if(e.currentTarget.title!==title)e.currentTarget.title=title
      e.currentTarget.style.cursor=part?(part==='range'?'grab':'ew-resize'):grip?(horizontal(grip.edge)?'ew-resize':'ns-resize'):edge?'pointer':mark!=null?'grab':control?'move':clip&&y>=ruler&&(Math.abs(x(clip.start)-mx)<6||Math.abs(x(clip.end)-mx)<6)?'ew-resize':
        clip&&f>=clip.start&&f<=clip.end?'grab':y<ruler?'pointer':'default'
      return
    }
    if(motion.pointer!==e.pointerId)return
    if(motion.type==='pan'){
      windowTo(a-e.movementX/dx,b-e.movementX/dx)
      const view=plotted.current?.view
      if(motion.graph&&view&&e.movementY)scaleY({...view,center:view.center+e.movementY*view.span/Math.max(1,h-graphTop-16)})
      return
    }
    setMotion(projectDrag(motion,e,mx,f,y))
  }
  // Pointer-up can arrive after a coalesced move or a short drag without a
  // paint. Evaluate both preview and commit against the original graph scale.
  function projectDrag(m:Move,e:PE,mx:number,f:number,y:number):Move{
    if(workPart(m.type)){
      // Work from the pointer-down offset, even at a very wide zoom.
      // Clicking the side of a grip must never change the frame.
      const delta=Math.round((mx-m.mx)/Math.max(.0001,dx))
      const to=m.from+delta
      return {...m,to:commandKey(e)&&delta?nearby(x(to))??to:to}
    }
    let ghost:Ghost|undefined
    if(m.grip&&m.mapValue){
      const edge=m.grip
      let delta=f-m.from
      if(commandKey(e)&&horizontal(edge.edge)){
        const origin=edge.edge==='left'?edge.first:edge.last
        const destination=origin+frame(mx)-m.from
        delta=(nearby(x(destination))??destination)-origin
      }
      ghost=deform(edge,m.keys,s.axis,delta,m.mapValue(y)-m.mapValue(m.y),s.end)
    }
    if(m.handle&&(mx!==m.mx||y!==m.y))ghost={f:m.handle.of,curve:curveAtPoint(m.handle,mx,y)}
    if(m.point){
      const axis=m.point.axis
      const offset=m.mapValue&&!speed&&Math.abs(y-m.y)>2?m.mapValue(y,axis)-m.mapValue(m.y,axis):0
      ghost={f:m.point.f,base:m.point.base,delta:f-m.from,axis,frames:new Set(m.keys),offset,
        value:offset?m.point.value+offset:undefined}
    }
    return {...m,to:f,y2:y,ghost}
  }
  async function up(e:PE<HTMLCanvasElement>){
    const drag=seeking.current
    if(drag){
      if(drag.pointer!==e.pointerId)return
      const {f}=pos(e)
      seeking.current=null
      if(drag.moved||drag.at!==f)seek(f,false)
      return
    }
    if(!motion||motion.pointer!==e.pointerId)return
    const {mx,f,y}=pos(e)
    const m=projectDrag(motion,e,mx,f,y)
    setMotion(null)
    // A short drag can end before the backend acknowledges selection.
    // Never move the preceding selection or a different document.
    if(m.type==='key'&&m.selection&&(m.from!==m.to||m.ghost?.value!=null)){
      if(!await m.selection||doc.get()?.tab!==s.tab||doc.get()?.revision!==s.revision)return
    }
    if(m.type==='marker'){
      if(m.from!==m.to)void timeOp('marker',{source:m.from,frame:m.to,name:s.markers[m.from]})
      else void send('seek',{frame:m.from})
    }
    else if(m.type==='stretch'&&m.ghost?.stretch){
      const {first,last,start,end,by,upper}=m.ghost.stretch
      if(start!==first||end!==last)void timeOp('stretch',{start,end})
      else if(by)void send('scaleGraph',{axis:s.axis,target:s.target,keys:m.keys,by,upper,revision:s.revision})
    }
    else if(m.type==='control'&&m.ghost?.curve&&m.handle)void ease.adjust(m.ghost.curve,[m.handle.h,m.handle.h+1])
    else if(m.type==='key'&&m.point&&m.ghost?.value!=null&&m.keys.length){
      void send('moveGraph',{frame:m.point.f,axis:m.point.axis,delta:m.to-m.from,value:m.ghost.value,keys:m.keys,target:s.target,revision:s.revision})
    }else if(m.type==='key'&&m.to!==m.from&&m.keys.length)void send('move',{delta:m.to-m.from})
    else if(m.track?.clip&&m.type.startsWith('clip')&&m.from!==m.to){
      void commandClip('position',m.track.clip,clipSpan(m.track.clip,m))
    }else if(m.type==='select'&&m.track){
      const ymin=Math.min(m.y,y),ymax=Math.max(m.y,y)
      const fmin=Math.min(m.from,m.to),fmax=Math.max(m.from,m.to)
      if(!m.graph&&m.track.axis!=null){
        const chosen=new Set(m.ctrl?m.keys:[])
        for(const f of m.track.frames)if(f>=fmin&&f<=fmax){if(m.subtract)chosen.delete(f);else chosen.add(f)}
        void send('choose',{target:m.track.target,frames:[...chosen],axis:m.track.axis})
      }else if(m.graph){
        const hits=plotted.current?.points.filter(p=>p.f>=fmin&&p.f<=fmax&&p.y>=ymin&&p.y<=ymax)??[]
        const frames=new Set(m.ctrl?m.keys:[])
        for(const hit of hits){if(m.subtract)frames.delete(hit.f);else frames.add(hit.f)}
        const axis=m.subtract||hits.some(h=>h.axis===s.axis)?s.axis:hits[0]?.axis
        void send('choose',{target:m.track.target,axis,frames:[...frames]})
      }else{
        // Each row has one active editing source. A rectangle crossing both
        // subrows uses the one where the drag began, or the active subrow.
        const sources=new Map<string,boolean>()
        for(const r of visible){
          if(r.part==='front'||r.part==='base'){
            const primary=equal(m.track.target,r.target)&&(m.track.part==='front'||m.track.part==='base')
            sources.set(JSON.stringify(r.target),primary?m.track.part==='base':r.bands[0].editingBase)
          }
        }
        const hits=visible.flatMap((r,i)=>{
          const top=ruler+hints+i*rowHeight
          if(r.media||top+rowHeight<=ymin||top>ymax||r.part==='summary')return []
          const frames=r.frames.filter(k=>k>=fmin&&k<=fmax)
          return frames.length?[{target:r.target,base:togglePart(r),frames}]:[]
        })
        const items=hits.map(item=>({...item,remove:m.subtract})).filter(item=>{
          const base=sources.get(JSON.stringify(item.target))
          return base===undefined||base===item.base||!hits.some(h=>h.base===base&&equal(h.target,item.target))
        })
        if(items.length>1||m.ctrl)void send('pick',{items,add:m.ctrl})
        else void send('choose',items[0]??{target:m.track.target,base:togglePart(m.track),frames:[]})
      }
    }else if(workPart(m.type)){
      const [start,end]=rangeChange(m,s)
      if(start!==s.range[0]||end!==s.range[1])void send('range',{start,end})
    }
  }
  const wheel=(deltaX:number,deltaY:number,ctrl:boolean,shift:boolean,mx:number)=>{
    if(shift&&graph&&!ctrl){verticalZoom(deltaY>0?1.24:.8)}
    else if(ctrl){zoomAround(frame(mx),deltaY>0?1.24:.8)}
    else if(!graph&&!expression&&shift){scrollBy(Math.sign(deltaY||deltaX)*3)}
    else{const diff=(deltaX||deltaY)/Math.max(.001,dx);windowTo(a+diff,b+diff)}
  }
  const ref=s.refCurve
  const compare=(kind:'store'|'previous'|'clear'|'visibility')=>send('graphReference',{kind})
  const graphSettings=<Menu icon="settings" arrow={false} tip={t('カーブの比較・縦軸の表示','Reference curve and vertical scale')} items={[
    {label:t('変更前のカーブと比較','Compare with curve before last edit'),disabled:!s.flags.undo,run:()=>compare('previous')},
    {label:ref?t('現在のカーブで基準を更新','Update reference from current curve'):t('現在のカーブを記憶','Store current curve'),run:()=>compare('store')},
    {label:t('基準を表示','Show reference'),checked:!!ref&&!ref.hidden,disabled:!ref,run:()=>compare('visibility')},
    {label:t('比較を解除','Clear reference'),disabled:!ref,run:()=>compare('clear')},'',
    {label:t('軸ごとに正規化','Normalize each channel'),checked:normalized,disabled:speed||axes.length<2,run:()=>normalize(!levels)},
    {label:t('縦軸を合わせる','Fit vertical axis'),run:()=>scaleY(null)},
    {label:t('縦軸を拡大','Zoom in vertically'),run:()=>verticalZoom(.7)},
    {label:t('縦軸を縮小','Zoom out vertically'),run:()=>verticalZoom(1.4)},
    {label:t('選択した軸だけ表示','Solo active channel'),checked:solo,run:()=>soloSet(!solo)},
    {label:t('速度を表示','Show speed'),checked:speed,run:()=>speedSet(!speed)},
    {label:t('範囲変形','Transform selection'),checked:region,run:()=>regionSet(!region)},
  ]}/>
  const names=shapeNames()
  const modes:[Mode,string,SymbolName][]=[['list',t('キー一覧','Keys'),'list'],['graph',t('グラフ','Graph'),'graph'],['expression',t('表情編集','Expressions'),'morph'],['clips',t('トラック','Tracks'),'clip']]
  const channelRows=showPlot&&<div ref={channels} className="graph-channels" onWheel={e=>e.stopPropagation()}>
    {s.labels.map((name,i)=><button key={i} aria-current={s.axis===i} onClick={()=>send('choose',{target:s.target,axis:i})}>
      <i className={'swatch ch'+i%3}/><span className="text" title={name}>{name}</span><span className="spring"/>{s.tick.values[i].toFixed(2)}</button>)}
  </div>
  return <section className="timeline" ref={panel}>
    {s.project.active!==0&&<div className="mode"><Grip panel="timeline"/>
    <nav role="tablist" aria-orientation={topTabs?'horizontal':'vertical'} aria-label={t('タイムラインの表示','Timeline view')}
      onKeyDown={e=>{
        if(composing(e)||e.ctrlKey||e.altKey||e.metaKey||!(e.target as Element).matches('[role=tab]'))return
        const buttons=Array.from(e.currentTarget.querySelectorAll<HTMLButtonElement>('[role=tab]'))
        const pos=buttons.indexOf(e.target as HTMLButtonElement)
        const next=e.key==='Home'?0:e.key==='End'?buttons.length-1:e.key===(topTabs?'ArrowLeft':'ArrowUp')?(pos+buttons.length-1)%buttons.length:e.key===(topTabs?'ArrowRight':'ArrowDown')?(pos+1)%buttons.length:-1
        if(next<0)return
        e.preventDefault();e.stopPropagation();buttons[next].focus();change(modes[next][0])
      }}>{modes.map(([id,label,icon])=><button role="tab" key={id} tabIndex={mode===id?0:-1} aria-label={label} aria-controls="tracks" title={label+((id==='graph'||id==='list')?'  F3':'')}
      onPointerEnter={id==='graph'?()=>setGraphHover(true):undefined} onPointerLeave={id==='graph'?()=>setGraphHover(false):undefined}
      onPointerDown={e=>{if(e.button===0&&e.pointerType==='mouse')change(id)}}
      aria-selected={mode===id} onClick={()=>change(id)}>
      <Icon name={icon} size={16}/><span>{label}</span></button>)}</nav></div>}
    <div className="tl-main" role="tabpanel" aria-label={modes.find(m=>m[0]===mode)?.[1]} id="tracks" data-audio={!!s.audio.name} data-clips={clips}>
      <div className="timeline-actions">
      <CommandStrip key={mode} className="tl-tools" grip={s.project.active===0&&<Grip panel="timeline"/>}>
        {view&&<>{view}{divider}</>}
        {s.project.active!==0&&standalone&&<><SceneEnd key={s.tab} s={s}/>{divider}</>}
        {expression?<DialogueToolbar s={s} fit={windowTo} reveal={reveal}/>:clips?<MediaTools change={change} scroll={revealMedia}/>:
          !graph&&(media.layer||media.shot)?<MediaKeyTools/>:<>
        <div className="tl-group record-group" role="group" aria-label={t('キー登録','Record keys')}>
          <RecordTools s={s}/>
          <Btn tip={t('ボーン・モーフ・アクセサリの編集時にキーを自動登録','Set keys when editing bones, morphs and accessories')} active={!s.flags.manual} onClick={()=>send('autoKey')}>{t('自動キー','Auto key')}</Btn>
        </div>
        <div className="tl-group" role="group" aria-label={t('表示設定','Track display')}>
          {!graph?<><Menu icon="filter" tip={t('表示する行','Filter tracks')} items={[...[
          ['keyed',t('キーあり','Keyed')],['all',t('すべて','All')],['scene',t('シーン','Scene')],['bone',t('ボーン','Bones')],['morph',t('モーフ','Morphs')],
          ['axes',t('選択トラックの軸別表示','Channels of active track')],['event',t('制御キー','Control keys')],
          ...(s.handles.picked.length?[['picked',t('選択ボーン','Selected bones')]]:[]),
          ...(s.display.index?[['display',t('表示枠','Display frame')+' · '+s.display.labels[s.display.index-1]]]:[])
        ].map(([key,label])=>({label,run:()=>{setFilter(key);scrollTo(0)},disabled:key==='axes'&&!!sceneRow,checked:key===filter})),
          '',{label:t('キーの間隔を表示','Show time between keys'),checked:durations,run:()=>setDurations(!durations)}
        ]}>{filter==='axes'?t('軸別','Channels'):filter==='event'?t('制御キー','Controls'):filter==='display'?t('表示枠','Group'):filter==='picked'?t('選択ボーン','Picked'):filter==='keyed'?t('キーあり','Keyed'):filter==='bone'?t('ボーン','Bones'):filter==='morph'?t('モーフ','Morphs'):filter==='scene'?t('シーン','Scene'):t('すべて','All')}</Menu>
        <Switch value={format} change={formatSet} options={[[ 'keys',t('キー','Keys')],['bar',t('区間','Bars')],['grid',t('方眼','Grid')]]}/>
          </>:<>
          <Btn icon="boundaries" tip={t('キーを2つ以上選び、左右の端をドラッグすると時間を、上下の端をドラッグすると値を伸縮できます。','Select two or more keys. Drag the left or right edge to scale time, or the top or bottom edge to scale values.')} active={region} onClick={()=>regionSet(!region)}>{t('範囲変形','Transform')}</Btn>
          <Btn tip={t('選択中の軸だけを表示  /','Show only active channel  /')} active={solo} onClick={()=>soloSet(!solo)}>{t('単独','Solo')}</Btn>
          <Btn tip={t('補間後の1秒あたりの変化量','Rate of change per second after interpolation')} active={speed} onClick={()=>speedSet(!speed)}>{t('速度','Speed')}</Btn>
          <Btn tip={t('選択中のキー情報','Show selected key details')} active={hud} onClick={()=>showHud(!hud)}>HUD</Btn>
          </>}
        </div>
        <div className="tl-group" role="group" aria-label={t('キーの編集','Key editing')}>
        <Btn icon="copy" tip={t('コピー  Ctrl＋C','Copy  Ctrl+C')} disabled={!s.events.count} onClick={()=>send('copy')}/>
        <Btn icon="paste" tip={t('貼り付け  Ctrl＋V','Paste  Ctrl+V')} disabled={!s.flags.paste} onClick={()=>send('paste')}/>
        <Btn icon="delete" tip={t('削除  Delete','Delete')} disabled={!s.events.count} onClick={()=>send('delete')}/>
          {!sceneRow&&(active?.kind==='bone'||active?.kind==='morph')&&
            <Btn icon="clip" disabled={!canMakeClip(s)} tip={t('選択キーから元の動きを残したままクリップを作成','Create a non-destructive motion clip')} onClick={async()=>{
              if(await commandClip('create'))toggle(prev=>new Set([...prev,JSON.stringify(active.target)]))
            }}>{t('クリップ化','Create clip')}</Btn>}
          <Menu tip={t('キーの移動・伸縮・フレーム列','Timing and frame operations')} items={keyItems(s)}>{t('時間','Timing')}</Menu>
          <Menu tip={t('キーの一括補正・不要キーの整理','Adjust or clean keys')} items={adjustItems(s)}>{t('補正','Adjust')}</Menu>
        </div>
        <div className="tl-group" role="group" aria-label={sceneRow?t('制御キー','Control keys'):t('補間','Interpolation')}>
        {sceneRow?<EventTools s={s}/>:<>
        <Btn icon="graph" tip={t('補間を詳しく編集','Edit interpolation curves')} active={easeExpanded} onClick={()=>easeOpen.set(!easeExpanded)}>{t('補間','Curves')}</Btn>
        <Btn active={ease.xyz} disabled={!canEase} tip={t('移動のXYZをまとめて補間','Link XYZ position channels')} onClick={ease.toggle}>XYZ</Btn>
        {curves.map((curve,i)=><Btn key={i} tip={names[i]} className="curve" disabled={!canEase} onClick={()=>ease.set(curve)}>
          <svg aria-hidden viewBox="0 0 20 16" width="19" height="16"><path d={'M2 14C'+[2+16*curve[0]/127,14-12*curve[1]/127,2+16*curve[2]/127,14-12*curve[3]/127,18,2].join(' ')} fill="none" stroke="currentColor" strokeWidth="1.5"/></svg>
          <span>{names[i]}</span></Btn>)}
        </>}
        </div>
        </>}
      </CommandStrip>
      <div className="strip timeline-navigation">
        <div className="tl-group timeline-range" role="group" aria-label={t('マーカーと再生範囲','Markers and playback range')}>
          <MarkerMenu s={s}/>
          <Menu tip={t('再生範囲を変更・保存','Change or store range')} items={rangeItems(s)}>{t('再生範囲','Range')}</Menu>
          <div className="range">
            <NumberBox label={t('再生開始','In')} v={range[0]} min={0} max={range[1]} onSet={start=>send('range',{start,end:s.range[1]})}/>
            <span>–</span>
            <NumberBox label={t('再生終了','Out')} v={range[1]} min={range[0]} max={s.end} onSet={end=>send('range',{start:s.range[0],end})}/>
          </div>
        </div>
        <div className="tl-group">
          <TimeZoom {...timeView} zoom={factor=>zoomAround(playhead.get(),factor)} shortcuts/>
        </div>
      </div>
      </div>
      <div className="tl-reference">
        <TimeOverview {...timeView}/>
        {usage&&<SourceContext s={s} usage={usage} w={w} x={x} wheel={wheel} reveal={reveal}/>}
        <AudioTrack s={s} start={a} end={b} margin={margin} wheel={wheel}/>
      </div>
      <div className="lanes" data-expression={expression}>
        <div className="gutter" onWheel={e=>scrollBy(Math.sign(e.deltaY)*3)} onPointerDownCapture={e=>{if(!(e.target as Element).closest('.media-name'))media.close()}}>
          <div className="gutter-head">{expression?t('セリフ・口パク','Dialogue & lip sync'):graph?<span className="text">{s.title}</span>:!clips&&filter==='axes'?<span className="text">{s.title}</span>:t('トラック','Tracks')}<span className="spring"/>{expression?s.dialogue?.tracks.length:graph?graphSettings:rows.length}</div>
          {expression?null:graph?channelRows:
            visible.map((r,i)=>r.media?<MediaName clips={clips} key={i} lane={r.media} label={r.name} expand={id=>{
              showChannels(set=>{const next=new Set(set);if(!next.delete(id))next.add(id);return next})
              if(!channelsOpen.has(id)&&i>=count-2)scrollTo(Math.max(0,start+i-1))
            }}/>:r.kind==='event'?<EventName key={i} r={r} s={s}/>:<TrackName key={i} r={r} s={s} opened={!!r.part}
              expand={()=>toggleRow(r)} graph={async full=>{
                const same=focused(r)
                if((!same||r.part)&&!await send('choose',{target:r.target,base:togglePart(r),axis:r.axis}))return
                if(full)change('graph');else inlineSet(!inList||!same)
              }}/>)}
          {inList&&<div className="inline-axes" style={{top:listHeight}}>
            <div className="strip"><strong className="text">{s.title}</strong><span className="spring"/>
            {graphSettings}<Btn icon="graph" tip={t('グラフタブで開く','Open Graph tab')} onClick={()=>change('graph')}/>
            <Btn icon="close" tip={t('グラフを閉じる','Close graph')} onClick={()=>inlineSet(false)}/></div>
            {channelRows}
          </div>}
          {showPlot&&<canvas className="value-ruler" ref={valueRuler} aria-hidden style={{top:graphTop,height:Math.max(0,h-graphTop)}}/>}
        </div>
        <div className="keys" ref={host}>
          <canvas ref={canvas} onPointerLeave={e=>{delete e.currentTarget.dataset.area}} onPointerDown={down} onPointerMove={move} onPointerUp={up} onPointerCancel={cancelMotion} onLostPointerCapture={cancelMotion}
            onWheel={e=>wheel(e.deltaX,e.deltaY,commandKey(e)||e.altKey,e.shiftKey,e.clientX-e.currentTarget.getBoundingClientRect().left)}/>
          <div className="work-area" data-drag={adjusting?.type} aria-hidden style={{top:ruler-workHeight,height:workHeight}}>
            <span style={{left:bar.fillStart,width:bar.fillEnd-bar.fillStart}}/>
            {bar.showFirst&&<i className="in-grip" style={{left:bar.first,width:gripWidth}}/>}
            {bar.showLast&&<i className="out-grip" style={{left:bar.last,width:gripWidth}}/>}
          </div>
          {!graph&&!expression&&visible.map((r,i)=>r.media&&<MediaLane key={r.media.type+'-'+(r.media.layers[0]?.id??0)+'-'+(r.media.field?.id??'')}
            lane={r.media} top={ruler+hints+i*rowHeight} height={rowHeight} clips={clips} x={x} dx={dx} w={w} wheel={wheel}/>)}
          {usage&&<SourceShade usage={usage} x={x} w={w} top={ruler}/>}
          <div ref={cursor} className="playhead" aria-hidden style={{top:ruler-4}}><i style={{top:4-ruler}}/></div>
          <ReturnToPlayhead start={a} end={b} center={center}/>
          {(graph&&hud||inList&&motion?.graph)&&<div className="graph-hud"><i className={'swatch ch'+s.axis%3}/><b>{s.title}</b> {s.labels[s.axis]}
            {motion?.ghost?.stretch?
              <span>{motion.ghost.stretch.start} – {motion.ghost.stretch.end} F
                {!!motion.ghost.stretch.by&&'　Δ '+motion.ghost.stretch.by.toFixed(3)}</span>
             :motion?.ghost?.delta!=null?
             <span>{countLabel(motion.keys.length,'キー','key')}　{motion.ghost.f+motion.ghost.delta} F
               {!!motion.ghost.offset&&'　Δ '+(motion.ghost.offset>0?'+':'')+motion.ghost.offset.toFixed(3)}</span>
             :plotSelection.length>1?<span>{countLabel(plotSelection.length,'キー','key')}　{plotSelection[0]} – {plotSelection[plotSelection.length-1]} F</span>
             :<span>{plotSelection.length?(plotSelection[0]+' F　'+(selectedValue?.toFixed(3)??'—')):t('キー未選択','No keys selected')}</span>}
            {normalized&&<span>{t('正規化','Normalized')}</span>}
            {ref&&!ref.hidden&&<b className="text">{ref.sameUnit?t('比較','Reference'):t('単位が違うため非表示','Different units')}　{ref.title}</b>}
            {speed&&<span>{t('速度 / 秒','Speed / s')}</span>}
          </div>}
          {!expression&&!graph&&count<rows.length&&<input type="range" style={{height:listHeight-40}} aria-label={t('表示する行','Track scroll')} className="row-scroll"
           value={start} min={0} max={rows.length-count} step={1} onChange={e=>scrollTo(Number(e.target.value))}/>}
        </div>
        {expression&&<SoundTrack s={s} x={x} frame={frame} dx={dx} width={w} height={h-ruler} wheel={wheel}/>}
      </div>
    </div>
  </section>
}
