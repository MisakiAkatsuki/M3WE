import {useEffect,useLayoutEffect,useRef,useState} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {t,countLabel,send,pane,delivery,renderImage,clamp,playhead,renderAttempts} from './store'
import type {Workspace,Matte,ShadowOutput,RenderMap,OutputSummary} from './store'
import {Btn,Icon,NumberBox,Menu,Switch} from './widgets'
import {RenderRange,type Scope} from './RenderRange'
import {EncoderRow,useEncoder} from './EncoderRow'
import {Dialog} from './Panel'
import {SpaceLine,spaceError,type Space} from './SpaceLine'
import {PendingKeys} from './PendingKeys'
import {LookSwitch} from './Quality'
import {RenderConditions} from './RenderConditions'
import {editProject} from './Sequence'
import './output.css'

type Mode='still'|'sequence'|'movie'|'ae'
type ShadowTarget='ground'|'stage'|'models'|{model:number}|{groundBy:number}
const formats=['png','jpeg','bmp','tiff','tga','exr']
const movies=['mp4','prores4444','prores422hq','avi']
const labelFor=(f:string)=>f==='prores4444'?'ProRes 4444  (.mov)':f==='prores422hq'?'ProRes 422 HQ  (.mov)':f==='mp4'?'MP4  (H.264)':f.toUpperCase()
const dimensions=[[1920,1080],[3840,2160],[1280,720],[1080,1920],[1080,1080]]
export function openOutput(mode:Mode){pane.set('output-'+mode)}
function RenderSummary({info,mode,count}:{info:OutputSummary,mode:string,count:number}){
  const rows=[
    [info.folder?t('フォルダー名','Folder name'):t('ファイル名','File name'),info.file],
    [t('保存先','Destination'),info.directory],
    [t('形式','Format'),info.format],
    [t('解像度','Resolution'),info.width+' × '+info.height+(mode==='still'?'':'　/　'+info.fps+' fps')],
    [t('フレーム','Frames'),mode==='still'?info.start+' F':info.start+' – '+info.end+' F　/　'+countLabel(count,'フレーム','frame')],
  ]
  if(info.passes)rows.push([t('マット・マップ','Mattes and maps'),countLabel(info.passes,'種類','pass','passes')])
  return <dl className="render-summary">{rows.map(([label,value])=>
    <div key={label}><dt>{label}</dt><dd>{value}</dd></div>)}</dl>
}

export function RenderStatus({s,full=false}:{s:Workspace,full?:boolean}){
  const a=s.output.active
  const latest=delivery.use()
  if(!a)return null
  const p=latest?.id===a.id?latest:null
  const title=a.preview?t('プレビュー準備中','Preparing preview'):a.stopping?t('中止しています','Cancelling'):t('書き出し中','Exporting')
  const text=title+'　'+a.name+(p?'　'+p.number+' / '+a.total+'　'+p.percent+'%':'')
  if(!full)return <button className="job-link" onClick={()=>openOutput((a.mode as Mode)||'movie')}>{text}</button>
  return <section>
    <div className="strip"><strong className="text">{text}</strong><span className="spring"/>
      {!a.preview&&<Btn icon="camera" tip={t('処理中の画像','Show frames')} active={a.visible} onClick={()=>send('renderMonitor',{visible:!a.visible})}/>}
      <Btn tip={t('中止','Cancel')} disabled={a.stopping||p?.canCancel===false} onClick={()=>send('cancelRender')}>{t('中止','Cancel')}</Btn>
    </div>
    <progress max={100} value={p?.percent}/>
    {a.visible&&p?.img&&<img className="proof" src={p.img} alt={text}/>}
    {a.settings&&a.mode&&<RenderSummary info={a.settings} mode={a.mode} count={a.total}/>}
  </section>
}
type TargetInfo={folder:boolean,ext:string,error:string|null,space?:Space|null}
const nameFor=(f:string)=>f.startsWith('prores')?'mov':f==='jpeg'?'jpg':f==='tiff'?'tif':f
const close=()=>pane.set(null)
function displayPath(path:string){
  if(path.length<=32)return path
  const parts=path.split(/[\\/]/)
  if(parts.length<3)return path
  const sep=path.includes('\\')?'\\':'/'
  const leaf=parts.at(-1)??''
  const pair=parts.slice(-2).join(sep)
  return [parts[0],'…',pair.length<=24?pair:leaf].join(sep)
}
const defaultTransfer={scriptOnly:true,camera:true,lights:true,models:true,anchor:'center',selected:null as [number,string]|null}

// The encoder decides whether an AVI needs multiple parts. Resolve the
// destination using the same job as the writer, after editing has paused.
function useRenderTarget(tab:string,settings:object,enabled:boolean){
  const key=enabled?JSON.stringify(settings):''
  const [plan,set]=useState<{key:string,data:TargetInfo}>()
  const [focusTick,refresh]=useState(0)
  useEffect(()=>{
    const focus=()=>refresh(n=>n+1)
    window.addEventListener('focus',focus)
    return ()=>window.removeEventListener('focus',focus)
  },[])
  useEffect(()=>{
    if(!key)return
    let live=true
    const timer=setTimeout(()=>{
      invoke<TargetInfo>('perform',{tab,action:{op:'renderTarget',settings:JSON.parse(key)},basis:null})
        .then(data=>{if(live)set({key,data:{...data,error:data.error||spaceError(data.space)}})},
          err=>{if(live)set({key,data:{folder:false,ext:'',space:null,error:String(err)}})})
    },150)
    return ()=>{live=false;clearTimeout(timer)}
  },[key,tab,focusTick])
  return plan?.key===key?plan.data:null
}

function initialValues(s:Workspace){
  const o=s.output
  return {
    look:s.drawing.look as string,width:o.width,height:o.height,fps:o.fps,scale:o.scale,mattes:o.mattes,shadowMattes:o.shadowMattes,maps:o.maps,
    mipmaps:o.mipmaps,simulate:o.simulate,bitrate:o.bitrate,aviLimit:o.aviLimit,aeScene:o.aeScene,composite:true,
    audio:!!s.audio.name,background:s.backdrop.active,transparent:o.transparent,videoAlpha:true,aeAudio:false,aeAlpha:true,aeBackground:false,
    video:movies.includes(o.format)?o.format:'mp4',image:formats.includes(o.format)?o.format:'png'
  }
}
// Only retain editable inputs. Never reuse approval to exclude pending edits.
export type RenderAttempt={
  source:string,mode:Mode,values:ReturnType<typeof initialValues>,range:{start:number,end:number},
  filename:string,transfer:typeof defaultTransfer
}
export function Output({s,tool}:{s:Workspace,tool:string}){
  const sequence=s.project.active===0
  const mode=(sequence&&tool==='output-ae'?'movie':tool.slice(7)) as Mode
  const scopeName=sequence?s.project.name:s.project.scenes.find(a=>a.id===s.project.active)?.name
  const o=s.output
  const project=s.tabs.find(tab=>tab.id===s.tab)?.name??'M3WE'
  const still=mode==='still',movie=mode==='movie',ae=mode==='ae',busy=!!o.active&&!o.active.preview
  const identity=JSON.stringify([s.project.active,s.actors.map(a=>[a.name,a.vertices,a.bones])])
  const pending=renderAttempts.get(s.tab)
  const attempt=pending?.source===identity?pending:undefined
  const retry=attempt?.mode===mode?attempt:undefined
  const [values,set]=useState(()=>retry?.values??initialValues(s))
  const [scope,setScope]=useState<Scope>(retry&&!still?'custom':'playback')
  const [custom,setCustom]=useState<{start:number,end:number}|null>(!still&&retry?retry.range:null)
  const [frame,setFrame]=useState<number|null>(still&&retry?retry.range.start:null)
  const [basename,rename]=useState<string|null>(retry?.filename??null)
  const [details,detail]=useState(false)
  const [resolution,customize]=useState(false)
  const [submitted,submit]=useState(false)
  const [review,showReview]=useState(false)
  const [excluded,exclude]=useState<[string,number,number]>()
  const approved=!!excluded&&excluded[0]===s.version&&excluded[2]===s.flags.pending
  const pendingReason=s.flags.pending&&!approved?t('未登録の変更を確認してください。','Review pending changes first.'):''
  const [previous,dismiss]=useState(o.result?.id)
  const done=o.result&&o.result.id!==previous?o.result:null
  const scroll=useRef<HTMLDivElement>(null)
  const returnToMaps=useRef(false)
  useLayoutEffect(()=>{
    const body=scroll.current
    if(!body)return
    if(returnToMaps.current){
      returnToMaps.current=false
      const more=body.querySelector<HTMLElement>('.render-more')
      if(more){more.focus({preventScroll:true});more.scrollIntoView({block:'nearest'});return}
    }
    body.scrollTop=0
    if(details)body.querySelector<HTMLElement>('.render-passes button')?.focus({preventScroll:true})
  },[mode,details,done?.id])
  function backToSettings(){returnToMaps.current=true;detail(false)}
  useEffect(()=>{detail(false)},[mode])
  const [transfer,transferSet]=useState(retry?.transfer??defaultTransfer)
  const aeSet=(changes:Partial<typeof transfer>)=>transferSet({...transfer,...changes})
  const picked=typeof s.target==='object'&&'Bone' in s.target?s.target.Bone:null
  const [matte,select]=useState<number|ShadowTarget|{map:RenderMap}|null>(null)
  const [index,at]=useState<number|null>(null)
  const [split,slide]=useState(50)
  const rendered=renderImage.use()
  const jsx=ae&&transfer.scriptOnly
  const [cursor]=useState(()=>Math.floor(playhead.get()))
  const source=scope==='scene'?{start:0,end:s.end}:scope==='custom'&&custom?custom:{start:s.range[0],end:s.range[1]}
  const start=clamp(still?frame??cursor:source.start,0,s.end)
  const end=still?start:clamp(source.end,start,s.end)
  const format=movie?values.video:ae?'png':values.image
  const encoder=useEncoder(format,s.english,!busy&&!done)
  const {width,height,scale,fps,mattes,shadowMattes:sh,maps}=values
  const settings={...values,mode,format,start,end,look:sequence?undefined:values.look,
    audio:(movie?values.audio:ae&&values.aeAudio)&&!!s.audio.name,
    transparent:ae?values.aeAlpha:format==='prores4444'?values.videoAlpha:values.transparent,
    background:(ae?values.aeBackground:values.background)&&s.backdrop.active&&!(format==='prores4444'&&values.videoAlpha)}
  const update=(p:Partial<typeof values>)=>set(v=>({...v,...p}))
  const mapNames:Record<RenderMap,string>={
    normal:t('ノーマル（カメラ）','Camera normals'),worldNormal:t('ノーマル（ワールド）','World normals'),
    depth:t('デプス（白黒）','Depth · grayscale'),depthExr:t('デプス（実距離）','Depth · distance'),
    albedo:t('アルベド','Albedo'),objectId:t('モデルID','Object ID'),materialId:t('材質ID','Material ID'),
    uv:'UV',position:t('ワールド座標','World position'),
  }
  const sampleMap=matte&&typeof matte==='object'&&'map' in matte?matte.map:null
  function toggleMap(pass:RenderMap,on:boolean){
    if(!on&&pass===sampleMap)select(null)
    update({maps:{...maps,passes:on?[...maps.passes,pass]:maps.passes.filter(m=>m!==pass)}})
  }
  const count=still?1:Math.ceil((end-start+1)*fps/30)
  const where=clamp(index??Math.round((cursor-start)*fps/30),0,Math.max(0,count-1))
  const hash=JSON.stringify([settings,ae&&transfer,where,matte,s.revision,s.project.active,approved&&excluded])
  function modeSet(m:string){
    at(null);setFrame(null);detail(false)
    if(attempt?.mode===m){
      set(attempt.values);rename(attempt.filename);transferSet(attempt.transfer)
      if(m==='still')setFrame(attempt.range.start)
      else{setScope('custom');setCustom(attempt.range)}
    }
    if(done)dismiss(done.id)
    openOutput(m as Mode)
  }
  function check(name:'simulate'|'transparent'|'mipmaps'|'audio'|'composite'|'background',label:string,disabled=false){
    const prop=ae?({audio:'aeAudio',transparent:'aeAlpha',background:'aeBackground'} as Record<string,string>)[name]??name:name
    return <label><input type="checkbox" disabled={disabled} checked={!!settings[name]&&!disabled}
      onChange={e=>{
        const on=e.target.checked
        if(format==='prores4444'&&name==='transparent')update({videoAlpha:on})
        else if(format==='prores4444'&&name==='background'&&on)update({background:true,videoAlpha:false})
        else update({[prop]:on})
      }}/>{label}</label>
  }
  function resetOutput(){
    if(attempt)renderAttempts.delete(s.tab)
    select(null);at(null);setScope('playback');setFrame(null);setCustom(null);transferSet(defaultTransfer)
    rename(null);customize(false)
    update({look:s.drawing.look,width:s.size[0],height:s.size[1],fps:30,scale:1,video:'mp4',image:'png',
      audio:!!s.audio.name,aeAudio:false,aeAlpha:true,aeBackground:false,composite:true,
      mipmaps:false,simulate:false,bitrate:0,aviLimit:0,aeScene:true,transparent:false,videoAlpha:true,
      background:s.backdrop.active,mattes:[],maps:{passes:[],near:0,far:100},shadowMattes:{ground:false,splitGround:false,caster:null,models:'none',clean:false,stages:[]}})
  }
  const visibleActors=s.actors.filter(a=>a.vertices>0)
  const actorLabel=(i:number)=>(i+1)+' · '+(s.actors[i]?.name??'')
  const candidates=visibleActors.filter(a=>!a.accessory)
  const models=candidates.filter(a=>!sh.stages.includes(a.index))
  const shadowTargets:ShadowTarget[]=[]
  if(sh.ground&&visibleActors.length){
    if(sh.splitGround){
      for(const a of models)if(sh.caster===null||sh.caster===a.index)shadowTargets.push({groundBy:a.index})
      if(sh.caster===null&&visibleActors.length>models.length)shadowTargets.push('stage')
    }else shadowTargets.push('ground')
  }
  if(sh.models==='together'&&models.length)shadowTargets.push('models')
  if(sh.models==='separate')for(const a of models)shadowTargets.push({model:a.index})
  const layerName=(v:typeof matte)=>v===null?sh.clean&&shadowTargets.length?t('本体・影なし','Beauty · no shadows'):t('全体','Full image'):
    typeof v==='number'?actorLabel(v):v==='ground'?t('影・地面とステージ','Shadows · stage'):
    v==='stage'?t('ステージ自身の影','Stage self-shadows'):
    v==='models'?t('影・全モデル','Shadows · all models'):
    'map' in v?mapNames[v.map]:
    'groundBy' in v?actorLabel(v.groundBy)+t(' → 地面・ステージ',' → floor and stage'):t('影・','Shadow · ')+actorLabel(v.model)
  function shadows(p:Partial<ShadowOutput>){
    const next={...sh,...p}
    if(next.caster!==null&&next.stages.includes(next.caster))next.caster=null
    if(!next.ground&&next.models==='none')next.clean=false
    if(matte!==null&&typeof matte!=='number')select(null)
    update({shadowMattes:next})
  }
  const allMattes=(type:Matte[1]|'none')=>{
    select(null)
    update({mattes:type==='none'?[]:visibleActors.map(a=>[a.index,type])})
  }
  const transparency=format==='prores4444'||(!settings.background&&['png','exr','tga','tiff'].includes(format))
  const cap=width*scale>8192||height*scale>8192||width*height*scale*scale>33554432
  const invalid=sequence&&!s.project.cuts.length?t('シーケンスにシーンを追加してください。','Add a scene to the sequence.'):
    jsx&&!transfer.camera&&!transfer.lights&&!transfer.selected&&(!transfer.models||!candidates.some(a=>a.bones))?
    t('書き出す項目を選んでください。','Select at least one item to export.'):
    ae&&Math.min(width,height)<4?t('幅と高さはそれぞれ4 px以上にしてください。','Set the width and height to at least 4 px each.'):
    !jsx&&cap?t('補正後の画像がサイズの上限を超えます。幅か高さを小さくしてください。','The adjusted image exceeds the size limit. Reduce the width or height.'):
    !still&&end<start?t('終了フレームには開始フレーム以上の値を指定してください。','Set the end frame to the start frame or later.'):
    format.startsWith('prores')&&(width%2||height%2||Math.min(width,height)<16)?t('ProResの幅と高さには、16 px以上の偶数を指定してください。','ProRes requires even dimensions of at least 16 px.'):
    format==='mp4'&&(width%2||height%2||width<64||height<64||width>4096||height>4096||width*height>4096*2304)?t('MP4の幅と高さには、64〜4096 pxの偶数を指定してください。','MP4 requires even dimensions between 64 and 4096 px.'):''
  const filename=basename??(project.replace(/\.(m3we|pmm)$/i,'')+(still?'_'+String(start).padStart(6,'0'):mode==='sequence'||(ae&&!jsx)?'-output':''))
  const job={...settings,aeScene:ae||settings.aeScene,aeData:ae?transfer:undefined,
    transparent:transparency&&settings.transparent,destination:{directory:o.directory??'',name:filename}}
  const target=useRenderTarget(s.tab,job,!invalid&&!busy&&!done)
  const folder=mode==='sequence'||(ae&&!jsx)||(format==='avi'&&!!target?.folder)
  const ext=jsx?'jsx':nameFor(format)
  const reason=invalid||encoder.issue||pendingReason||(!o.directory?t('保存先のフォルダーを選んでください。','Choose a destination folder.'):target?.error)
  const [request,requested]=useState<{key:string,exact:boolean}>()
  const sampling=!!o.active?.preview
  const previewBlocked=invalid||pendingReason||review
  // Sample a single frame. Nothing in this path chooses a filename, writes
  // a file or applies project settings. Keep the full job for exact comparisons.
  const proxyRatio=Math.min(1,960/Math.max(width,height))
  const useProxy=proxyRatio<1&&Math.min(width,height)*proxyRatio>=64
  const previewJob=useProxy?{...job,width:Math.round(width*proxyRatio/2)*2,height:Math.round(height*proxyRatio/2)*2,scale:1}:job
  async function execute(preview:boolean,exact=true){
    if(submitted||o.active||done||(preview?previewBlocked||jsx:reason||!target))return
    if(preview){
      renderImage.set(null)
      requested({key:hash,exact:exact||!useProxy})
    }
    const shadow=preview&&!sampleMap&&typeof matte!=='number'?matte:null
    submit(true)
    const render=preview&&!exact?previewJob:job
    if(!preview)renderAttempts.set(s.tab,{source:identity,mode,values,range:{start,end},filename,transfer})
    await send('render',{settings:{...render,shadow,map:preview?sampleMap:null,pendingReview:approved?excluded:undefined},index:where,preview,
      target:typeof matte==='number'?matte:null},s.tab)
    submit(false)
  }
  const proof=rendered?.tab===s.tab&&request?.key===hash&&o.hasPreview?rendered:null
  const changed=request?.key!==hash
  useEffect(()=>{
    if(!changed||previewBlocked||jsx||done||o.active||submitted)return
    const timer=setTimeout(()=>void execute(true,false),280)
    return ()=>clearTimeout(timer)
  },[changed,hash,previewBlocked,jsx,done?.id,o.active?.id,submitted])
  const loading=sampling||submitted||changed
  if(review)return <PendingKeys s={s} choice={{kind:'render',back:()=>showReview(false),
    done:(version,frame,count)=>{exclude(count?[version,frame,count]:undefined);showReview(false)}}}/>
  function dismissDialog(){
    if(sampling&&request)void send('cancelRender')
    close()
  }
  const matteName=(mode:string)=>mode==='visible'?t('見える部分','Visible'):mode==='isolated'?t('単体','Isolated'):t('なし','None')
  const labels:[Mode,string][]=[['movie',t('動画','Movie')],['sequence',t('画像連番','Image sequence')],['still',t('静止画','Still')]]
  if(!sequence)labels.push(['ae','After Effects'])
  const passCount=mattes.length+shadowTargets.length+maps.passes.length
  const customSize=resolution||![s.size,...dimensions].some(([w,h])=>w===width&&h===height)
  const destination=t('保存先','Destination')
  const nameLabel=folder?t('新規フォルダー名','New folder'):t('ファイル名','File name')
  const heading=t('レンダリング','Render')
  const action=retry?t('再試行','Retry'):jsx?t('書き出し開始','Export'):t('レンダリング開始','Start render')
  const meta=[jsx?'JSX':ae?t('JSX＋PNG連番','JSX + PNGs'):labelFor(format),width+' × '+height,
    !still&&fps+' fps',still?start+' F':start+' – '+end+' F'].filter(Boolean).join('　 /　')
  const showSettings=!busy&&!done
  const preview=<section className="render-proof" aria-label={t('プレビュー','Preview')}>
    {jsx?<div className="transfer-summary">
      <h3>{t('書き出すデータ','Export summary')}</h3>
      <strong className="text">{scopeName}</strong>
      <span>{width} × {height}　/　{fps} fps　/　{start} – {end} F</span>
      <ul>
        {transfer.camera&&<li>{t('出力カメラ','Output camera')}</li>}
        {transfer.lights&&<li>{t('ライト','Lights')}　{s.rig.lights.length}</li>}
        {transfer.models&&candidates.filter(a=>a.bones).map(a=><li key={a.index}>{t('モデルのヌル','Model null')}　{actorLabel(a.index)}</li>)}
        {transfer.selected&&<li>{t('ボーンのヌル','Bone null')}　{transfer.selected[1]}</li>}
      </ul>
      <p className="faint">{t('JSXのみを選ぶと、映像ファイルは作成されません。','JSX only exports data without rendering any images.')}</p>
    </div>:<>
      <div className="strip render-sample">
        <strong>{t('プレビュー','Preview')}</strong>
        <Menu tip={t('プレビューの対象','Preview target')} items={[{label:layerName(null),checked:matte===null,run:()=>select(null)},
            ...maps.passes.map(map=>({label:mapNames[map],checked:sampleMap===map,run:()=>select({map})})),
            ...shadowTargets.map(v=>({label:layerName(v),checked:JSON.stringify(matte)===JSON.stringify(v),run:()=>select(v)})),
            ...mattes.slice().sort(([a],[b])=>a-b).map(([i])=>({label:actorLabel(i),checked:matte===i,run:()=>select(i)}))]} className="matte-target">
            <span className="text">{layerName(matte)}</span></Menu>
        <span className="spring"/>
        <Btn tip={t('出力と同じ画質で1枚レンダリング','Render one frame at output quality')}
          disabled={!!previewBlocked||sampling||submitted} onClick={()=>execute(true)}>
          {t('出力画質で確認','Full quality')}
        </Btn>
      </div>
      <div className="proof-frame" aria-busy={!previewBlocked&&loading}>
        {proof?<div className="proof-area" style={{aspectRatio:width+'/'+height,width:'min(100cqw, '+100*width/Math.max(1,height)+'cqh)'}}
          onPointerDown={e=>{
            if(!proof.reference)return
            e.currentTarget.setPointerCapture(e.pointerId)
            slide(clamp(100*(e.clientX-e.currentTarget.getBoundingClientRect().left)/e.currentTarget.clientWidth,0,100))
          }}
          onPointerMove={e=>{
            if(proof.reference&&e.buttons===1)slide(clamp(100*(e.clientX-e.currentTarget.getBoundingClientRect().left)/e.currentTarget.clientWidth,0,100))
          }}>
          <img alt={t('出力前の画像','Output sample')} src={proof.img}/>
          {proof.reference&&<><img alt={t('比較用の画像','Comparison')} src={proof.reference} style={{clipPath:'inset(0 '+(100-split)+'% 0 0)'}}/>
            <span className="proof-divider" style={{left:split+'%'}}/></>}
        </div>:<span role="status">{previewBlocked||
          (loading?t('プレビューを準備中…','Preparing preview…'):t('プレビューを作成できませんでした。','Preview unavailable.'))}</span>}
      </div>
      {sampleMap==='position'&&<p className="faint">{t('プレビューでは、各軸の−20から20までの値を色で表示します。','The preview maps values from −20 to 20 on each axis to colors.')}</p>}
        {sampleMap==='uv'&&<p className="faint">{t('プレビューではUVを0～1で繰り返して表示します。','UV preview repeats over 0–1.')}</p>}
      {!still&&<div className="strip proof-time">
        <Btn icon="left" disabled={where===0} tip={t('前のコマ','Previous frame')} onClick={()=>at(where-1)}/>
        <Btn icon="right" disabled={where>=count-1} tip={t('次のコマ','Next frame')} onClick={()=>at(where+1)}/>
        <input type="range" min={1} max={Math.max(1,count)} value={where+1} onChange={e=>at(+e.target.value-1)}
          aria-label={t('プレビューのコマ','Preview frame')}/>
        <NumberBox label={t('出力画像の番号','Sample index')} min={1} max={Math.max(1,count)} v={where+1} onSet={n=>at(n-1)}/>
        <span>/ {Math.max(0,count)}</span>
      </div>}
      <div className="strip proof-caption">
        <span>{+(proof?.frame??(start+where*30/fps)).toFixed(2)} F</span>
        {proof&&<span className="faint">{request?.exact?t('出力画質','Full quality'):t('縮小表示','Reduced quality')}</span>}
        {proof?.delta!==undefined&&<span>{t('平均差','Mean difference')} {proof.delta.toFixed(2)}</span>}
        <span className="spring"/>
        {sampling?<Btn tip={t('プレビューの作成を中止','Stop preview')} onClick={()=>send('cancelRender')}>{t('中止','Stop')}</Btn>:
          <Btn disabled={!proof||!request?.exact} tip={t('出力画質のプレビューを同じ解像度の別の画像と比較','Compare the full-quality preview with another image of the same resolution')}
            onClick={()=>send('compareRender')}>{t('比較…','Compare…')}</Btn>}
      </div>
    </>}
  </section>
  const actions=<div className="render-actions">
      {!busy&&!done&&!details&&<div className={reason?'render-issue':'render-meta'} role="status" title={meta}>
        {!!s.flags.pending&&<button className="render-pending" disabled={submitted||sampling}
          onClick={()=>showReview(true)}>{approved?t('未登録分を除外','Pending edits excluded'):t('未登録の変更を確認…','Review pending changes…')} ({s.flags.pending})</button>}
        {reason===pendingReason&&pendingReason?'':reason||meta}
      </div>}
      <div className="render-buttons">
        {done?<><Btn icon="left" tip={t('設定に戻る','Back to settings')} onClick={()=>{detail(false);dismiss(done.id)}}>{t('設定に戻る','Back to settings')}</Btn>
          <span className="spring"/>
          <Btn className="workflow-primary" tip={t('編集に戻る　Esc','Back to editor  Esc')} onClick={dismissDialog}>{t('編集に戻る','Back to editor')}</Btn></>:
        <><Btn tip={busy?t('閉じる　Esc','Close  Esc'):t('キャンセル　Esc','Cancel  Esc')} onClick={dismissDialog}>{busy?t('閉じる','Close'):t('キャンセル','Cancel')}</Btn>
          <span className="spring"/>
          {busy?<span>{t('閉じても処理は続きます','Processing continues in the background.')}</span>:
            details?<Btn icon="left" className="workflow-primary" tip={t('設定に戻る　Esc','Back to settings  Esc')}
              onClick={backToSettings}>{t('設定に戻る','Back to settings')}</Btn>:
              <Btn className="workflow-primary" icon={jsx?'export':'play'} solid={!jsx} disabled={!!reason||!target||submitted||sampling}
                tip={reason||action} onClick={()=>execute(false)}>{action}</Btn>}
        </>}
      </div>
    </div>
  return <Dialog id="render-panel" title={heading} className="render-panel" width={showSettings?1016:480}
    tabs={showSettings?{className:'render-modes',prefix:'render',options:labels,value:mode,change:modeSet}:undefined}
    preview={showSettings?preview:undefined} footer={actions} returnFocus=".render-launch" close={dismissDialog}
    escape={()=>details&&showSettings?backToSettings():dismissDialog()}>
    {busy?<div className="render-body render-progress"><RenderStatus s={s} full/></div>:
    done?<div className="render-body render-finished" role="status">
      <h3><Icon name="check" size={19}/>{done.settings.format==='JSX'?t('書き出し完了','Export complete'):t('レンダリング完了','Render complete')}</h3>
      <strong>{done.name}　/　{labels.find(([k])=>k===done.mode)?.[1]}</strong>
      <RenderSummary info={done.settings} mode={done.mode} count={done.total}/>
    </div>:<div className="render-body" ref={scroll}>
      {!details?<><section className="render-group">
        <h3>{t('出力設定','Output settings')}</h3>
        {attempt&&!retry&&<Btn icon="left" tip={t('前回の設定に戻ります','Restore the last attempt')}
          onClick={()=>modeSet(attempt.mode)}>{t('中断時の設定を復元','Restore previous settings')}</Btn>}
        <div className="render-row"><span>{t('出力対象','Source')}</span>
          <Menu className="render-scope" tip={(sequence?t('シーケンス','Sequence'):t('シーン','Scene'))+'　'+scopeName+'　'+t('出力対象を変更','Change render source')}
            icon={sequence?'sequence':'scene'} items={[
              t('シーケンス','Sequence'),
              {label:s.project.name,icon:'sequence',checked:sequence,disabled:ae,run:()=>!sequence&&editProject(s,'open',{id:0})},
              t('シーン','Scenes'),...s.project.scenes.map(a=>({label:a.name,icon:'scene' as const,
                checked:a.id===s.project.active,run:()=>a.id!==s.project.active&&editProject(s,'open',{id:a.id})}))
            ]}><span className="text">{scopeName}</span></Menu>
        </div>
        <div className="render-row"><span>{t('形式','Format')}</span><div className="render-pair">
          {ae?<Switch value={jsx?'script':'package'} change={v=>aeSet({scriptOnly:v==='script'})}
            options={[[ 'script',t('JSXのみ','JSX only')],['package',t('JSX＋PNG連番','JSX + PNGs')]]}/>:
            <Menu tip={t('ファイル形式','File format')} items={(movie?movies:formats).map(f=>({label:labelFor(f),checked:f===format,
              run:()=>update(movie?{video:f}:{image:f})}))}>{labelFor(format)}</Menu>}
          {!still&&<Menu tip={t('フレームレート','Frame rate')} items={[24,25,30,50,60].map(n=>({label:n+' fps',checked:fps===n,run:()=>{at(null);update({fps:n})}}))}>{fps} fps</Menu>}
        </div></div>
        {encoder.visible&&<EncoderRow {...encoder}/>}
        <div className="render-row"><span>{t('解像度','Resolution')}</span><div className="render-size">
          <Menu tip={t('解像度','Resolution')} items={[
            ...[s.size,...dimensions.filter(([w,h])=>w!==s.size[0]||h!==s.size[1])].map(([w,h],i)=>({
              label:(i===0?t('作品　','Scene  '):'')+w+' × '+h,checked:!customSize&&w===width&&h===height,
              run:()=>{customize(false);update({width:w,height:h})}})),'',
            {label:t('カスタム…','Custom…'),checked:customSize,run:()=>customize(true)},
            {label:t('幅と高さを入れ替え','Swap width and height'),disabled:width===height,run:()=>update({width:height,height:width})}
          ]}>{customSize?t('カスタム','Custom'):width+' × '+height+(width===s.size[0]&&height===s.size[1]?t('　作品と同じ','  Scene size'):'')}</Menu>
          {customSize&&<><NumberBox label={t('幅','Width')} v={width} min={1} max={8192} onSet={width=>update({width})}/>×
            <NumberBox label={t('高さ','Height')} v={height} min={1} max={8192} onSet={height=>update({height})}/></>}
        </div></div>
        <div className="render-row"><span>{destination}</span>
          <Btn className="render-path" icon="open" tip={o.directory||t('保存先のフォルダーを選択','Choose a destination folder')} onClick={()=>send('renderFolder')}>
            <span className="text">{o.directory?displayPath(o.directory):t('フォルダーを選択…','Choose folder…')}</span><span>{t('参照…','Browse…')}</span>
          </Btn></div>
        <div className="render-row"><span>{nameLabel}</span><label className="render-name">
          <input type="text" spellCheck={false} aria-label={nameLabel} value={filename} onChange={e=>rename(e.target.value)}
            onBlur={()=>{if(!folder&&filename.toLowerCase().endsWith('.'+ext)&&filename.length>ext.length+1)rename(filename.slice(0,-ext.length-1))}}/>
          {!folder&&!filename.toLowerCase().endsWith('.'+ext)&&<span>.{ext}</span>}
        </label></div>
        {!invalid&&<div className="render-row"><span>{t('必要容量','Storage')}</span><SpaceLine space={target?.space}/></div>}
      </section>
      {!jsx&&<RenderConditions s={s} sample={proof?.devices} width={width} height={height} start={start} end={end}
        exact={!!request?.exact} scale={scale} look={settings.look} composite={values.composite}/>}
      <RenderRange start={start} end={end} still={still} last={s.end} count={count} fps={fps} scope={scope} sequence={sequence}
        setScope={v=>{at(null);if(v==='custom'&&!custom)setCustom({start,end});setScope(v)}}
        change={range=>{at(null);if(still)setFrame(range.start);else{setScope('custom');setCustom(range)}}}/>
      {ae&&<section className="render-group ae-transfer"><h3>{t('After Effectsに渡す項目','After Effects data')}</h3>
        <div className="strip">
          <label><input type="checkbox" checked={transfer.camera} onChange={e=>aeSet({camera:e.target.checked})}/>{t('出力カメラ','Output camera')}</label>
          <label><input type="checkbox" checked={transfer.lights} onChange={e=>aeSet({lights:e.target.checked})}/>{t('ライト','Lights')}（{s.rig.lights.length}）</label>
        </div>
        <div className="strip"><label><input type="checkbox" checked={transfer.models} onChange={e=>aeSet({models:e.target.checked})}/>
          {t('モデル別ヌル','Model nulls')}</label><span className="spring"/>
          {transfer.models&&<Switch value={transfer.anchor} change={anchor=>aeSet({anchor})}
            options={[[ 'center',t('センター','Center')],['root',t('ルート','Root')],['head',t('頭','Head')]]}/>}</div>
        {(picked||transfer.selected)&&<div className="strip"><label className="text" title={actorLabel((transfer.selected??picked)![0])}>
          <input type="checkbox" checked={!!transfer.selected} onChange={e=>aeSet({selected:e.target.checked?picked:null})}/>
          {t('ボーンのヌル','Bone null')}　{(transfer.selected??picked)![1]}</label>
          {transfer.selected&&picked&&JSON.stringify(transfer.selected)!==JSON.stringify(picked)&&
            <Btn tip={actorLabel(picked[0])+' / '+picked[1]} onClick={()=>aeSet({selected:picked})}>{t('選択中のボーン','Use selection')}</Btn>}</div>}
        <p className="faint">{jsx?t('JSXファイルだけを保存します。映像は書き出しません。','Only the JSX file is saved. No footage is rendered.'):t('画像連番とJSXファイルを同じフォルダーに保存します。','The image sequence and JSX file are saved in the same folder.')}
          {t('After Effectsで「ファイル」→「スクリプト」からJSXファイルを実行すると、コンポジションが作成されます。','In After Effects, run the JSX file from File → Scripts to create the composition.')}</p>
      </section>}
      {!jsx&&<>
        <section className="render-group render-image-options">
          <h3>{movie||ae?t('映像と音声','Video and audio'):t('画像','Image')}</h3>
          {!sequence&&<LookSwitch s={s} value={values.look} onChange={look=>update({look})}/>}
          <div className="render-row"><span>{t('輪郭補正','Supersampling')}</span>
            <Switch options={['1','2','4'].map(n=>[n,n+'×'])} value={String(scale)} change={n=>update({scale:+n})}/>
          </div>
          <div className="render-row"><span>{t('含める項目','Include')}</span><div className="render-checks">
            {check('composite',sequence?t('シーケンスのレイヤー','Sequence layers'):t('コンポジット','Composite'))}
            {(movie||ae)&&check('audio',ae?t('音声をコピー','Copy audio'):t('音声','Audio'),!s.audio.name)}
            {s.backdrop.active&&check('background',t('背景','Background'))}
            {((!sequence&&!movie)||format==='prores4444')&&check('transparent',t('背景を透過','Transparent'),!transparency)}
            {!sequence&&still&&check('simulate',t('物理演算','Physics'))}
          </div></div>
        </section>
        {!sequence&&<button type="button" className="render-more" onClick={()=>detail(true)}>
          <Icon name="list"/>{t('マット・マップ','Mattes and maps')}<span className="spring"/>
          <span className="text">{passCount?countLabel(passCount,'種類を出力','pass','passes'):t('追加出力なし','No extra passes')}</span><Icon name="right" size={14}/>
        </button>}
      </>}
      <details className="render-advanced">
        <summary>{t('詳細設定','Advanced settings')}</summary>
        {!jsx&&!sequence&&<div className="strip">{check('mipmaps',t('ミップマップ','Mipmaps'))}</div>}
        {format==='mp4'&&<label>{t('ビットレート','Bitrate')}<NumberBox label="Mbps" min={0} max={200} v={settings.bitrate} onSet={bitrate=>update({bitrate})}/>Mbps　{t('0で自動','0 for automatic')}</label>}
        {format==='avi'&&<label>{t('分割するフレーム数','Frames per AVI part')}<NumberBox label="F" min={0} v={settings.aviLimit} onSet={aviLimit=>update({aviLimit})}/> F　{t('0で自動','0 for automatic')}</label>}
        <div className="strip">
          <Btn tip={t('作品の出力サイズに設定','Set scene output size')} disabled={s.size[0]===width&&s.size[1]===height}
            onClick={()=>send('outputSize',{width,height})}>{t('解像度を作品に適用','Apply size to scene')}</Btn>
          <span className="spring"/>
          <Btn tip={t('書き出しとマットの設定を初期値に戻します。作品の素材は残ります。','Reset the export and matte settings. The project keeps all its assets.')} onClick={resetOutput}>{t('初期値に戻す','Reset')}</Btn>
        </div>
      </details>
      </>:<section className="render-passes">
        <div className="strip"><Btn tip={t('設定に戻る　Esc','Back to settings  Esc')} icon="left" onClick={backToSettings}/>
          <h3>{t('マット・マップ','Mattes and maps')}</h3>
          <span className="spring"/><span>{width} × {height}　{still?start:start+' – '+end} F</span></div>
      <details className="mattes"><summary>{t('モデル別マット','Model mattes')}　{mattes.length}</summary>
        <div className="strip matte-bulk">
          <Menu tip={t('モデルとアクセサリに一括設定','Set mattes for all meshes')} disabled={!visibleActors.length}
            items={(['visible','isolated','none'] as const).map(type=>({label:matteName(type),run:()=>allMattes(type)}))}>
            {t('一括設定','Set all')}</Menu><span className="spring"/>
        </div>
        <div>{visibleActors.map(a=>{
          const type=mattes.find(([i])=>a.index===i)?.[1]??'none'
          return <div className="strip" key={a.index}><span className="text" title={actorLabel(a.index)}>{actorLabel(a.index)}</span>
            <Switch value={type} options={['none','visible','isolated'].map(m=>[m,matteName(m)])} change={m=>{
              const next=mattes.filter(([i])=>i!==a.index)
              if(m!=='none'){
                next.push([a.index,m as Matte[1]])
                next.sort(([a],[b])=>a-b)
              }
              else if(matte===a.index)select(null)
              update({mattes:next})
            }}/></div>
        })}</div>
      </details>
      <details className="mattes shadow-settings">
        <summary>{t('シャドウマット','Shadow mattes')}　{shadowTargets.length}</summary>
        <div className="strip"><span>{t('地面・ステージの影','Floor and stage')}</span><span className="spring"/>
          <Switch value={!sh.ground?'none':sh.splitGround?'separate':'together'}
            options={[[ 'none',t('なし','None')],['together',t('一括','Together')],['separate',t('モデル別','Per model')]]}
            change={v=>shadows({ground:v!=='none',splitGround:v==='separate',caster:null})}/></div>
        {sh.ground&&sh.splitGround&&<div className="strip"><span>{t('影を落とすモデル','Cast by')}</span><span className="spring"/>
          <Menu tip={t('地面とステージに落ちる影の出力対象','Choose whose shadow to export onto the floor and stage')}
            items={[{label:t('すべて','All'),checked:sh.caster===null,run:()=>shadows({caster:null})},
              ...models.map(a=>({label:actorLabel(a.index),checked:sh.caster===a.index,run:()=>shadows({caster:a.index})}))]}>
            {sh.caster===null?t('すべて','All'):actorLabel(sh.caster)}</Menu></div>}
        <div className="strip"><span>{t('ステージに含めるモデル','Stage geometry')}</span><span className="spring"/>
          <Menu tip={t('アクセサリは自動的に含まれます。ステージとして扱うPMX・PMDモデルを選んでください。','Accessories are included automatically. Select the PMX and PMD models to treat as stages.')}
            disabled={!candidates.length} items={candidates.map(({index:i})=>({label:actorLabel(i),checked:sh.stages.includes(i),
              run:()=>shadows({stages:sh.stages.includes(i)?sh.stages.filter(n=>n!==i):[...sh.stages,i]})}))}>
            {t('ステージ指定','Stage models')}{sh.stages.length?' '+sh.stages.length:''}</Menu></div>
        <div className="strip"><span>{t('モデルが受ける影','On models')}</span><span className="spring"/>
          <Switch value={sh.models} options={[[ 'none',t('なし','None')],['together',t('一括','Together')],['separate',t('モデル別','Per model')]]}
            change={v=>shadows({models:v as ShadowOutput['models']})}/></div>
        {shadowTargets.length>0&&<>
          <div className="strip"><span>{t('本体の映像','Beauty pass')}</span><span className="spring"/>
            <Switch value={sh.clean?'clean':'normal'} options={[[ 'normal',t('通常','Normal')],['clean',t('影なし','No shadows')]]}
              change={v=>shadows({clean:v==='clean'})}/></div>
          <p className="faint">{t('影が濃い部分ほど白いマットをPNGで書き出します。モデルが受ける影には、そのモデルの髪や服が落とす影も含まれます。','The PNG matte is brighter where shadows are darker. Shadows on a model include those cast by its own hair and clothing.')}</p>
          {s.shadows==='off'&&<p className="problem">{t('影が無効です。ビューワーの「見た目」で影の方式を選んでください。','Choose a shadow mode in the viewer’s Look menu.')}</p>}
        </>}
      </details>
      <details className="mattes map-settings">
        <summary>{t('合成用マップ','Compositing maps')}　{maps.passes.length}</summary>
        <div className="map-grid">
          {(Object.keys(mapNames) as RenderMap[]).map(pass=>
            <label key={pass}><input type="checkbox" checked={maps.passes.includes(pass)}
                onChange={e=>toggleMap(pass,e.target.checked)}/>
              {mapNames[pass]}<small className="faint">{['depthExr','uv','position'].includes(pass)?'EXR':pass==='depth'?'PNG 16':'PNG'}</small></label>)}
        </div>
        {maps.passes.length>0&&<p className="faint">{t('加算合成のモデルはマップから除外します。','Maps exclude additive surfaces.')}</p>}
        {(maps.passes.includes('depth')||maps.passes.includes('depthExr'))&&<>
          <div className="strip"><span>{t('近点（白）','Near · white')}</span>
            <NumberBox label={t('近点','Near')} min={0} max={maps.far-0.01} precision={2} v={maps.near} onSet={near=>update({maps:{...maps,near}})}/>
            <span className="spring"/><span>{t('遠点（黒）','Far · black')}</span>
            <NumberBox label={t('遠点','Far')} min={maps.near+0.01} max={10000} precision={2} v={maps.far} onSet={far=>update({maps:{...maps,far}})}/></div>
          <p className="faint">{t('近点と遠点は、白黒のPNGとプレビューの明るさを決めます。EXRにはカメラからの奥行きをそのまま記録します。','The near and far limits control the grayscale PNG and preview. EXR stores the original depth from the camera.')}</p>
        </>}
      </details>
      {(JSON.stringify(maps)!==JSON.stringify(o.maps)||JSON.stringify(sh)!==JSON.stringify(o.shadowMattes)||JSON.stringify(mattes)!==JSON.stringify(o.mattes))&&
        <div className="strip"><span className="spring"/>
          <Btn tip={t('マットとマップの設定を作品に保存','Keep matte and map settings in this scene')}
            onClick={()=>send('mattes',{items:mattes,shadows:sh,maps})}>{t('出力設定を適用','Apply pass settings')}</Btn></div>}
      </section>}
    </div>}
  </Dialog>
}
