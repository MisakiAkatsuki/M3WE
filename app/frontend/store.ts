import {platformLabel} from './platform'
import {invoke} from '@tauri-apps/api/core'
import {listen,emit,emitTo} from '@tauri-apps/api/event'
import {getCurrentWebviewWindow} from '@tauri-apps/api/webviewWindow'
export const panelLabel=getCurrentWebviewWindow().label
import {useSyncExternalStore} from 'react'

export type Target='Camera'|'Light'|'Wind'|{Bone:[number,string]}|{Face:[number,string]}|{Accessory:number}
export type Band={lo:number,hi:number,base:number[],front:number[],editingBase:boolean}
export type Track={axis?:number,name:string,target:Target,kind:'camera'|'light'|'wind'|'bone'|'morph'|'accessory',frames:number[],group:number,
  bands:Band[],selected:number[],part?:'front'|'base'|'summary',clip?:Clip,media?:import('./MediaTracks').Lane}
export type EventRowId='Shadow'|'Gravity'|{Switch:number}
export type EventTrack=Omit<Track,'kind'|'target'>&{kind:'event',target:EventRowId}
export type SheetRow=Track|EventTrack
type RecordingChoice={id:Target|'Shadow'|'Gravity',label:string,active:boolean,owner:boolean}
export type Clip={index:number,id:string,name:string,actor:number,start:number,end:number,gain:number,muted:boolean,layer:boolean,
  blend:{head:number,tail:number,smooth:boolean},
  text:string,linked:boolean,lanes:{target:Target,name:string,keys:number[]}[]}
export type ViewDirection=[number,number,number]
export type Tick={tab:string,at:number,audition?:[number,number]|null,playing:boolean,values:number[],out?:number,rate?:number|null,
  workAxes?:[ViewDirection,ViewDirection,ViewDirection]|null,workLabel?:string|null}
export type AxisKey={f:number,v:number[],curves:number[][]|null}
export type Actor={index:number,pmd:boolean,name:string,fileName?:string,accessory:boolean,hidden:boolean,vertices:number,bones:number,morphs:number,materials:number}
export type Tab={id:string,name:string,dirty:boolean,parked?:string[]}
export type Matte=[number,'visible'|'isolated']
export type ShadowOutput={ground:boolean,splitGround:boolean,caster:number|null,models:'none'|'together'|'separate',clean:boolean,stages:number[]}
export type RenderMap='normal'|'worldNormal'|'depth'|'depthExr'|'albedo'|'objectId'|'materialId'|'uv'|'position'
export type MapOutput={passes:RenderMap[],near:number,far:number}
export type OutputSummary={file:string,directory:string,format:string,start:number,end:number,fps:number,width:number,height:number,folder:boolean,passes:number}
export type OutputInfo={directory:string|null,result:null|{id:number,owner:string,path:string,name:string,mode:string,total:number,settings:OutputSummary},width:number,height:number,fps:number,scale:number,format:string,mattes:Matte[],shadowMattes:ShadowOutput,maps:MapOutput,aeScene:boolean,
  bitrate:number,aviLimit:number,mipmaps:boolean,transparent:boolean,simulate:boolean,hasPreview:boolean,
  active:null|{id:number,owner:string,mode:string|null,settings:OutputSummary|null,total:number,name:string,preview:boolean,stopping:boolean,visible:boolean}}
export type ExportProgress={id:number,frame:number,number:number,percent:number,part:number,parts:number,canCancel:boolean,img?:string}
export type SampleDevice={gpu:string,backend:string,samples:number,mipmaps:boolean}
export type RenderImage={tab:string,frame:number,img:string,devices:SampleDevice[],reference?:string,delta?:number}
export type Layer={name:string,x:number,y:number,visible:boolean,scale:number,opacity:number,cover:boolean,flip:boolean,movie:boolean}
// Round-trip the legacy field for saved projects and their permission receipts.
export type FxAssignment={target:string,object:string,subset?:string,effect:string}
export type FxLayer={file:string,root:string,material:string,native?:boolean,scale:number,opacity:number,params:string,assignments?:FxAssignment[],controllers?:Record<string,string>}
export type Workspace={
  project:import('./Sequence').Project,
  compositing:import('./compositeModel').Stack,compositeOpen:boolean,
  // View of the same lane data used by the scene tree. A selection-only
  // response changes the timeline highlights, not model names or key counts.
  treeRows:Pick<Track,'target'|'kind'|'name'|'frames'|'group'>[],
  object:import("./Objects").Info|null,
  correction:import('./Adjust').Layers,
  version:string,forces:import("./Physics").Dynamics,
  handles:import('./Handles').Tools,
  attachment:import('./Attachment').Relation|null,bake:import('./Attachment').Calculation|null,
  replacement:import('./Management').Review|null,
  modelAdd:import('./ModelAdd').Candidates|null,
  pmd:import('./Pmd').Draft|null,
  sceneFx:(FxLayer & {after?:FxLayer[]})|null,fxLive:boolean,fxInputs?:number,
  savedPng:boolean,fxAvailable:boolean,
  v:number, basis?:number|null, tabs:Tab[], tab:string, flags:{pmmCopy:'missing'|'rig'|'structure'|'ready',undo:boolean,redo:boolean,paste:boolean,manual:boolean,morphReset:boolean,pending:number,register:boolean},startScreen:boolean,
  diagnosticMode?:'clips'|'graph'|null,
  selectionOnly?:boolean,selectedCount?:number,
  busy:{opens:number,writes:string[],capturing:number},revision:string,
  audio:{name?:string,assembled?:boolean,offset:number,gain:number,muted:boolean,audition:boolean,loading:boolean,ready:boolean,revision:number,range?:number[],rangeLabel?:string,duration:number,hz:number,format:string},
  backdrop:{loading:boolean,basis:[number,number],primary:Layer|null,still:Layer|null,offset:number,active:boolean,color:number[],top:boolean,screen:number,
    work:{basis:[number,number],mode:'output'|'solid'|'reference',color:number[],offset:number,loading:boolean,layer:(Layer&{missing:boolean})|null}},
  output:OutputInfo, motion:import("./Motion").Staging|null,
  dialogue:import("./Dialogue").DialogueData|null,faceLens:number,
  library:import("./Library").Catalog|null,
  shelf:import("./PoseShelf").ScratchList|null,
  preview:{ready:boolean,error:string|null,reused:boolean,ms:number|null,pending:boolean},
  displayStats:boolean,counts:number[],projector:{full:boolean,pin:boolean}|null,
  access:'off'|'read'|'edit',renderAllowed:boolean,
  decision:import("./SaveDecision").SaveState|null,
  recovery:import("./Recovery").RecoveryState|null,
  quality:import('./Quality').QualityState,
  info?:{gpu:string,backend:string}, title:string, actors:Actor[], actor:number, lens:string|null,
  tick:Tick, end:number, lastKey:number, range:[number,number], looped:boolean,hz:number,speed:number,size:[number,number],
  events:{rows:EventTrack[],active:EventRowId|null,armed:number,choices:RecordingChoice[],count:number,shadow:{mode:number,range:number}},
  rows:Track[], target:Target, axis:number, labels:string[],selection:number[],graph:AxisKey[],interval:[number,number]|null,curveBlock:string|null,
  refCurve:null|{id:number,title:string,hidden:boolean,sameUnit:boolean},
  savedFrame:number,markers:Record<string,string>, clips:{index:number|null,lane:number,conflict:number|null,entries:Clip[]},
  time:{cursor:boolean,follow:boolean,marks:{name:string,start:number,end:number}[],span:[number,number]|null,scope:string,stage:boolean,
    curves:[number,number]|null,active:[number,number]|null},
  overlay:null|{base:AxisKey[],spans:{lo:number,hi:number,base:boolean,keys:AxisKey[]}[]},
  display:{index:number,labels:string[],rows:number[]},
  rig:{perspective:boolean,camera:number,cameras:number,light:number,lights:{kind:string,off:boolean}[],out:number,cuts:Record<number,number>,dissolves:Record<number,number>,
    gaze:import('./Gaze').GazeState|null,
    aim:import('./TargetCamera').Aim|null,aimPoint:[number,number,number],aimed:number[],
    cameraRig:import('./CameraRig').CameraRig|null,
    base:number,finder:number|null,anchor:'Center'|'Bone'|null,edit:boolean,playback:boolean},
  grid:boolean,prefs:{
    thumbnail:{enabled:boolean,mode:'current'|'cover'|'scenes'},recoverySeconds:number,
    reopenLast:boolean,maximize:boolean,startupMaximized:boolean|null,largeText:boolean,defaultPreviewHz:number,
    scrollMode:import("./gestures").ScrollMode,trackpad:import("./gestures").Trackpad,overlay:{saver:boolean,anchor:[number,number],size:number,frame:boolean,time:boolean,fps:boolean,counts:boolean},previewCap:number,projectFolders:boolean,mmdKeys:boolean,layout:import("./Dock").Layout,namedLayouts:import("./Dock").NamedLayout[],savedLayout:import("./Dock").Layout|null,englishNames:boolean,theme:number,language:'japanese'|'english'|'system',overscan:boolean,margin:'narrow'|'standard'|'wide',hideOutside:boolean,monitor:boolean,mouthEase:[number,number],sceneFaceLight:boolean,curves:Record<string,number[]>,
         quality:{msaa:boolean,filter:string}},
  drawing:{look:'mmd'|'soft'|'realistic',gate:number,edges:boolean,high:boolean,wire:number,ground:{enabled:boolean,brightness:number,opacity:number,translucent:number}}
  english:boolean,notices:string[], camera:boolean,physics:string,shadows:string,modern:boolean
}
export type Args=Record<string,unknown>
export type Intent= {op:string}&Args
export const equal=(a:Target|EventRowId,b:Target|EventRowId)=>a===b||JSON.stringify(a)===JSON.stringify(b)
export const clamp=(x:number,min:number,max:number)=>Math.min(max,Math.max(min,x))
export const timecode=(t:number)=>[Math.floor(t/108000),Math.floor(t/1800)%60,Math.floor(t/30)%60,Math.floor(t)%30].map(n=>String(n).padStart(2,'0')).join(':')
export function atom<T>(initial:T){
  let value=initial
  const listeners=new Set<()=>void>()
  function listen(f:()=>void){listeners.add(f);return ()=>{listeners.delete(f)}}
  const get=()=>value
  return {get,listen,use:()=>useSyncExternalStore(listen,get),set(next:T){
    if(value===next)return
    value=next
    listeners.forEach(f=>f())
  }}
}
// Only navigation choices cross windows. Document contents stay authoritative
// in Rust, and time updates never trigger a full panel snapshot.
const views=new Map<string,{read:()=>unknown,write:(v:unknown)=>void}>()
export function shared<T>(key:string,initial:T){
  const base=atom(initial)
  views.set(key,{read:base.get,write:v=>base.set(v as T)})
  return {...base,set(value:T){
    if(base.get()===value)return
    base.set(value)
    if(doc.get()?.prefs.layout.detached.length)void emit('panel-choice',{source:panelLabel,key,value})
  }}
}
export const selectedMode=shared<import('./Timeline').Mode>('mode','list')
// Independent of the scene being edited. Moving the native preview across
// the workspace may change its origin without triggering a resize.
export const panelSides=atom({effectsLeft:false,layersTop:false})
export const navigation=shared<{action:string,span?:[number,number],nonce:string}|null>('navigation',null)
export function navigate(action:string,span?:[number,number]){navigation.set({action,span,nonce:crypto.randomUUID()})}
export const doc=atom<Workspace|null>(null)
export const overlay=atom<import('./Handles').GuideData|null>(null)
export const bakeStatus=atom<{id:string,frame:number}|null>(null)
export const pane=atom<string|null>(null)
export function fxDisabled(s:Workspace){
  return !s.fxAvailable||s.project.active===0||s.compositeOpen||!!s.dialogue||!!s.output.active
}
export function openFxEditor(add=false){
  const s=doc.get()
  if(!s||fxDisabled(s))return
  // File selection and permission to run an FX stay in the main window.
  if(panelLabel!=='main'){
    void emitTo('main','open-fx-editor',{tab:s.tab,scene:s.project.active,add})
    return
  }
  if(pane.get())return
  if(clock.get().playing)void send('play')
  pane.set(add?'mme-add':'mme-fx')
}
export const vmdReview=atom<import('./VmdExport').VmdOptions|null>(null)
pane.listen(()=>{if(pane.get()!=='vmd-review')vmdReview.set(null)})
export const delivery=atom<ExportProgress|null>(null)
export const renderImage=atom<RenderImage|null>(null)
export const renderAttempts=new Map<string,import('./Output').RenderAttempt>()
export const audition=atom<[number,number]|null>(null)
export const clock=atom<Tick>({tab:'',at:0,playing:false,values:[]})
// Ruler, waveform and time readout follow the same pointer position. Editing
// actions continue to use the frame and values confirmed by the renderer.
export const playhead=atom(0)
let pendingFrame:{tab:string,at:number}|null=null
clock.listen(()=>{
  const tick=clock.get()
  if(pendingFrame?.tab!==tick.tab)pendingFrame=null
  playhead.set(pendingFrame?.at??tick.at)
})
export function anticipateFrame(tab:string,at:number){
  const next={tab,at}
  pendingFrame=next
  playhead.set(at)
  return ()=>{
    if(pendingFrame!==next)return
    pendingFrame=null
    playhead.set(clock.get().at)
  }
}
const notice=atom('')
let interruptedTab:string|null=null
export const alertMsg={...notice,set(text:string){
  interruptedTab=null
  notice.set(text)
}}
function renderProblem(owner:string,text:string){
  interruptedTab=owner
  notice.set(text)
}
function dismissInterruption(tab:string){
  if(interruptedTab===tab)alertMsg.set('')
}
export const device=atom('')
export const isLight=atom(false)
export function t(ja:string,en:string){return platformLabel(doc.get()?.english?en:ja)}
export function countLabel(n:number,ja:string,one:string,many=one+'s'){
  return n+' '+t(ja,n===1?one:many)
}
export const previewRates=[0,24,30,60,120]
export function previewLabel(hz:number){
  return hz===0?t('モニター同期','Monitor sync'):hz+' fps'
}
export function error(err:unknown){alertMsg.set(err instanceof Error?err.message:String(err))}
const osTheme=matchMedia('(prefers-color-scheme: light)')
function applyTheme(){
  const mode=doc.get()?.prefs.theme??0
  const light=mode===2||(mode===0&&osTheme.matches)
  document.documentElement.dataset.theme=light?'light':'dark'
  document.documentElement.dataset.text=doc.get()?.prefs.largeText?'large':'normal'
  document.documentElement.lang=doc.get()?.english?'en':'ja'
  isLight.set(light)
}
osTheme.addEventListener('change',applyTheme)
applyTheme()
function onTick(next:Tick){
  if(next.tab!==doc.get()?.tab)return
  if(!next.playing&&unchanged(clock.get(),next))return
  clock.set(next)
  // Menus only depend on the preview boundaries, not on the playhead.
  const last=audition.get()
  if(last?.[0]!==next.audition?.[0]||last?.[1]!==next.audition?.[1])audition.set(next.audition??null)
}
// IPC returns new object identities for every snapshot. Reuse unchanged
// timeline data so a device, transport or property update doesn't invalidate
// all the rows, the graph, and the audio canvas. Never mutate a prior snapshot.
function unchanged(a:unknown,b:unknown):boolean{
  if(a===b)return true
  if(!a||!b||typeof a!=='object'||typeof b!=='object')return false
  if(Array.isArray(a)){
    if(!Array.isArray(b)||a.length!==b.length)return false
    for(let i=0;i<a.length;i++)if(!unchanged(a[i],b[i]))return false
    return true
  }
  if(Array.isArray(b))return false
  const x=a as Record<string,unknown>,y=b as Record<string,unknown>
  const keys=Object.keys(x)
  if(keys.length!==Object.keys(y).length)return false
  for(const key of keys)if(!unchanged(x[key],y[key]))return false
  return true
}
function reuseTimeline(next:Workspace,before:Workspace){
  function reuse<K extends keyof Workspace>(key:K){
    if(unchanged(next[key],before[key]))next[key]=before[key]
  }
  reuse('rows');reuse('display');reuse('labels');reuse('events')
  reuse('target');reuse('selection');reuse('clips');reuse('graph');reuse('overlay')
  reuse('range');reuse('markers');reuse('audio');reuse('compositing')
  if(unchanged(next.handles.picked,before.handles.picked))next.handles.picked=before.handles.picked
  if(unchanged(next.tick.values,before.tick.values))next.tick.values=before.tick.values
}
function update(next:Workspace){
  if(next.v<=(doc.get()?.v??0))return
  const before=doc.get()
  if(next.basis!=null){
    // Only apply a partial timeline to the identical snapshot. A tab switch,
    // another window, or an out-of-order reply must never mix two documents.
    if(!before||before.v!==next.basis||before.tab!==next.tab){
      void send('state',{},null)
      return
    }
    if(next.selectionOnly){
      const {selectionOnly,selectedCount,...delta}=next
      if(selectedCount==null){void send('state',{},null);return}
      next={...before,...delta,events:selectedCount===before.events.count?
        before.events:{...before.events,count:selectedCount}}
    }
    next.treeRows=before.treeRows
    // A local track change keeps the actor's lanes but sends new curves.
    // Even two identical selections (e.g. both at 0 F) must move to the
    // new track. Preserve all unaffected row identities for the tree.
    const switched=!equal(before.target,next.target)
    if(switched&&next.graph==null){void send('state',{},null);return}
    next.rows=!switched&&unchanged(before.selection,next.selection)?before.rows:before.rows.map(row=>
      equal(row.target,next.target)?{...row,selected:next.selection}:
      switched&&row.selected.length?{...row,selected:[]}:row)
    if(!switched){
      next.graph=before.graph
      next.overlay=before.overlay
    }
  }
  if(before&&before.tab===next.tab)reuseTimeline(next,before)
  if(next.basis==null)next.treeRows=next.rows
  if(next.basis==null)for(const id of renderAttempts.keys()){
    if(!next.tabs.some(tab=>tab.id===id))renderAttempts.delete(id)
  }
  doc.set(next)
  if(!before||before.english!==next.english||before.prefs.theme!==next.prefs.theme||before.prefs.largeText!==next.prefs.largeText)applyTheme()
  onTick(next.tick)
  if(before?.tab!==next.tab&&pane.get()==='ground')pane.set(null)
  if(panelLabel==="main"&&next.motion&&(!before?.motion||before.tab!==next.tab||next.motion.total>before.motion.total))pane.set('motion')
  if(!next.motion&&pane.get()==='motion')pane.set(null)
  if(next.notices?.length)alertMsg.set(next.notices.join('\n'))
}
type Result=(Partial<Workspace>&{gpu?:string,view?:boolean,editCredits?:string,vmdReview?:import("./VmdExport").VmdOptions})|null
// Structural replies are versioned. Frame updates bypass the workspace tree.
export async function send(op:string,args:Args={},tab=doc.get()?.tab??null){
  // A preview is generated automatically. Only an explicit new export
  // supersedes the last failure for this tab.
  const output=op==='render'&&args.preview===false
  if(output&&tab)dismissInterruption(tab)
  try{
    const current=doc.get()
    const basis=(op==='choose'||op==='seek'||op==='expression')&&current?.tab===tab?current?.v:null
    const result=await invoke<Result>('perform',{tab,action:{op,...args},basis})
    if(result?.editCredits){
      if(result.editCredits===doc.get()?.tab){
        pane.set('notes-public')
        window.dispatchEvent(new Event('m3we-edit-credits'))
      }
      return true
    }
    if(result?.vmdReview){
      if(result.vmdReview.tab===doc.get()?.tab){vmdReview.set(result.vmdReview);pane.set('vmd-review')}
      return true
    }
    if(result?.v)update(result as Workspace)
    if(op==='saveAsset'&&args.review&&result?.output?.active&&pane.get()==='vmd-review')pane.set(null)
    if(op==='adjust'&&result?.output?.active&&pane.get()==='adjust-selection'&&doc.get()?.tab===tab)pane.set(null)
    if(!result?.v&&result?.tick)onTick(result.tick)
    if(result?.gpu)device.set(result.gpu)
    return true
  }catch(e){
    if(output&&tab)renderProblem(tab,e instanceof Error?e.message:String(e))
    else error(e)
    return false
  }
}
export async function textCopy(value:string){
  try{await navigator.clipboard.writeText(value);alertMsg.set(t('コピーしました','Copied'))}
  catch(e){error(e)}
}
export function scratch(s:Workspace,kind:string,params:Args={}){
  const list=s.shelf
  return send('shelf',{actor:s.actor,at:list?.at??Math.floor(s.tick.at),version:s.version,
    current:list?.entries[list.index]?.[0]??null,command:{kind,...params}},s.tab)
}
export function burst<T>(step:(v:T)=>Promise<unknown>){
  let busy=false, pending:T|undefined
  return async (v:T)=>{
    pending=v
    if(busy)return
    busy=true
    try{while(pending!==undefined){const arg=pending;pending=undefined;await step(arg)}}
    finally{busy=false}
  }
}
export async function boot(){
  try{
    await Promise.all([
      listen<{source:string,key:string,value:unknown}>('panel-choice',({payload:e})=>{
        if(e.source!==panelLabel)views.get(e.key)?.write(e.value)
      }),
      listen<string>('panel-ready',({payload:label})=>{
        if(panelLabel!=='main'||!label.startsWith('panel-'))return
        for(const [key,ch] of views)void emitTo(label,'panel-choice',{source:panelLabel,key,value:ch.read()})
      }),
      listen<{tab:string,scene:number,add:boolean}>('open-fx-editor',({payload:e})=>{
        const s=doc.get()
        if(panelLabel==='main'&&s&&e.tab===s.tab&&e.scene===s.project.active)openFxEditor(e.add===true)
      }),
      listen<Workspace>('workspace',e=>update(e.payload)),
      listen<import('./Handles').GuideData|null>('handles',e=>overlay.set(e.payload)),
      listen<{id:string,frame:number}>('bake-progress',e=>bakeStatus.set(e.payload)),
      listen<Tick>('tick',e=>onTick(e.payload)),
      listen<ExportProgress>('output-progress',({payload:m})=>{
        const old=delivery.get()
        delivery.set({...m,img:m.img??(old?.id===m.id?old.img:undefined)})
      }),
      listen<{owner:string,message:string}>('render-interrupted',({payload})=>renderProblem(payload.owner,payload.message)),
      listen<{owner:string,path:string}>('render-finished',({payload})=>{
        dismissInterruption(payload.owner)
        renderAttempts.delete(payload.owner)
        if(panelLabel==='main'&&(doc.get()?.tab!==payload.owner||!pane.get()?.startsWith('output-'))){
          alertMsg.set(t('書き出し完了','Export complete')+'　'+payload.path)
        }
      }),
      listen<RenderImage>('output-image',e=>renderImage.set(e.payload)),
      listen<{tab:string,img:string,delta:number}>('output-compare',({payload:m})=>{
        const old=renderImage.get()
        if(old?.tab===m.tab)renderImage.set({...old,reference:m.img,delta:m.delta})
      }),
      listen<string>('problem',e=>error(e.payload))
    ])
    await send('state',{},null)
    if(panelLabel!=='main')await emitTo('main','panel-ready',panelLabel)
  }catch(e){error(e)}
}
