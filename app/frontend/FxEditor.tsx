import {useEffect,useLayoutEffect,useRef,useState} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {listen} from '@tauri-apps/api/event'
import {Dialog} from './Panel'
import {pane,t,type Workspace,type FxAssignment,type FxLayer} from './store'
import './fx-editor.css'

type Options=Omit<FxLayer,'scale'|'opacity'>&{scale:string,opacity:string}
type Field='file'|'material'|'root'
const fileLabel=(path:string)=>path.replace(/[\\/]+$/,'').split(/[\\/]/).pop()||undefined
type Mode='preview'|'original'|'export'|'apply'|'remove'
type Diagnostic={layer:number,file:string,name:string,stage:string,reason:string}
type Output={folder:string,written:number,warnings?:Diagnostic[]}
type TargetNote={layer:number,name:string,description:string}
type Picture={image:string,key:string,frame:number,targets?:TargetNote[],missingControllers?:[number,string][]}
const recent=new Map<string,Options[]>()
const empty=():Options=>({file:'',root:'',material:'',scale:'1',opacity:'100',params:''})
const encode=(x:Options):FxLayer=>({...x,file:x.file.trim(),root:x.root.trim(),material:x.material.trim(),scale:Number(x.scale),opacity:Number(x.opacity)/100})
function percent(value:number){
  const rounded=Math.round(value*10000)/100
  return Math.fround(rounded/100)===Math.fround(value)?rounded:value*100
}
const representable=(text:string,factor:number)=>text.trim()!==''&&Number.isFinite(Math.fround(Number(text)*factor))
function decode({file,root,material,scale,opacity,params,native,assignments,controllers}:FxLayer):Options{
  return {file,root,material,scale:String(scale),opacity:String(percent(opacity)),params,native,assignments,controllers}
}

// A missing reference may be optional. Offer explicit in-scene substitution,
// never infer a model from its name, position in the list or available morphs.
function ControllerNames({missing,actors,values,update}:{
  missing:string[],actors:Workspace['actors'],values:FxLayer['controllers'],update:(next:FxLayer['controllers'])=>void
}){
  const [selected,select]=useState('')
  const chosen=new Map(Object.entries(values??{}))
  const files=[...new Set(actors.map(a=>a.fileName).filter((f):f is string=>!!f))]
  const mapped=new Set(chosen.values())
  const references=[...new Set([...chosen.keys(),...missing.filter(n=>!mapped.has(n))])]
  const source=references.includes(selected)?selected:references[0]
  if(!source||(!files.length&&!chosen.size))return null
  const target=chosen.get(source)??''
  function bind(next:string){
    if(next)chosen.set(source,next)
    else chosen.delete(source)
    select(source)
    update(chosen.size?Object.fromEntries(chosen):undefined)
  }
  return <div className="fx-reference">
    <label className="fx-row">{t('FXの参照名','FX reference')}
      <select id="fx-ref-name" value={source} title={source} onChange={e=>select(e.target.value)}>
        {references.map(name=><option key={name} value={name}>{name}</option>)}
      </select>
    </label>
    <label className="fx-row">{t('作品内の対象','Scene file')}
      <select id="fx-ref-target" value={target} title={target} onChange={e=>bind(e.target.value)}>
        <option value="">{t('同名を検索','Match by name')}</option>
        {target&&!files.includes(target)&&<option value={target}>{target} {t('（不明）','(missing)')}</option>}
        {files.map(name=><option key={name} value={name}>{name}</option>)}
      </select>
    </label>
  </div>
}

const mainTarget='@main'
const targetLabel=(name:string)=>name===mainTarget?t('メイン画面（このFX）','Main scene (this FX)'):name
function Assignments({rows,targets,actors,update,browse}:{
  rows:FxAssignment[],targets:TargetNote[],actors:Workspace['actors'],
  update:(next:FxAssignment[])=>void,browse:(index:number)=>void
}){
  const names=[...new Set(actors.map(a=>a.fileName).filter((v):v is string=>!!v))]
  const change=(index:number,patch:Partial<FxAssignment>)=>update(rows.map((r,i)=>i===index?{...r,...patch}:r))
  function choose(index:number,target:string){
    const row=rows[index]
    if(target===row.target)return
    const effect=target===mainTarget?'self':row.target===mainTarget?'':row.effect
    change(index,{target,effect})
  }
  const choices=targets.slice()
  if(rows.some(r=>r.target===mainTarget)&&!choices.some(t=>t.name===mainTarget))
    choices.push({layer:0,name:mainTarget,description:''})
  function add(){
    const target=choices.find(v=>!rows.some(r=>r.target===v.name))||choices[0]
    update([...rows,{target:target?.name??'',object:'',effect:target?.name===mainTarget?'self':''}])
  }
  return <details className="fx-assignments">
    <summary>{t('エフェクト割り当て','Effect assignments')}{rows.length?' ('+rows.length+')':''}</summary>
    {!targets.length&&!rows.length&&<p className="fx-note">{t('プレビューすると描画先を選べます。','Preview to list available targets.')}</p>}
    <datalist id="fx-object-list">
      {names.map(name=><option key={name} value={name}/>)}
      {['*.pmx','*.pmd','*.x','*'].map(mask=><option key={mask} value={mask}/>)}
    </datalist>
    {rows.map((row,index)=><div className="fx-assignment" key={index}>
      <div className="fx-assignment-head"><strong>{t('割り当て','Assignment')} {index+1}</strong>
        <button type="button" onClick={()=>update(rows.filter((_,i)=>i!==index))}>{t('削除','Remove')}</button></div>
      <label className="fx-row">{t('描画先','Target')}
        {targets.length||row.target===mainTarget?<select value={row.target} title={targetLabel(row.target)} onChange={e=>choose(index,e.target.value)}>
          {!choices.some(v=>v.name===row.target)&&<option value={row.target}>{row.target||t('選択…','Choose…')}</option>}
          {choices.map(v=><option key={v.name} value={v.name} title={v.description}>{targetLabel(v.name)}</option>)}
        </select>:<input type="text" value={row.target} placeholder={t('描画先の名前','Target name')} onChange={e=>choose(index,e.target.value)}/>}
      </label>
      <label className="fx-row">{t('モデル・X','Model / X')}<input type="text" list="fx-object-list" placeholder={t('ファイル名または *.pmx','Filename or *.pmx')} value={row.object} onChange={e=>change(index,{object:e.target.value})}/></label>
      <label className="fx-row">{t('材質番号','Subsets')}<input type="text" placeholder={t('空欄で全材質　例 0,2-4','All if empty, e.g. 0,2-4')} value={row.subset??''} onChange={e=>change(index,{subset:e.target.value})}/></label>
      {row.target===mainTarget&&['hide','none'].includes(row.effect.toLowerCase())&&
        <label className="fx-row">{t('処理','Action')}<select value={row.effect.toLowerCase()} onChange={e=>change(index,{effect:e.target.value})}>
          <option value="self">{t('このFX','This FX')}</option>
          <option value="none">{t('標準描画','Default material')}</option>
          <option value="hide">{t('非表示','Hide')}</option>
        </select></label>}
      {row.target!==mainTarget&&<label className="fx-row">{t('処理','Action')}<select value={['hide','none'].includes(row.effect.toLowerCase())?row.effect.toLowerCase():'file'}
        onChange={e=>change(index,{effect:e.target.value==='file'?'':e.target.value})}>
        <option value="file">{t('FXを指定','Use FX')}</option>
        <option value="none">{t('標準描画','Default material')}</option>
        <option value="hide">{t('非表示','Hide')}</option>
      </select></label>}
      {row.target!==mainTarget&&!['hide','none'].includes(row.effect.toLowerCase())&&<div className="fx-row">
        <label htmlFor={'fx-assigned-'+index}>{t('材質用FX','Material FX')}</label>
        <div className="fx-pick" data-name={fileLabel(row.effect)}><input id={'fx-assigned-'+index} type="text" value={row.effect} title={row.effect} aria-label={t('割り当てるFX','Assigned FX')} placeholder={t('配布フォルダー内のFX','FX in effect folder')} onChange={e=>change(index,{effect:e.target.value})}/>
        <button type="button" onClick={()=>browse(index)}>{t('参照…','Browse…')}</button></div>
      </div>}
    </div>)}
    <button type="button" id="fx-add-assignment" onClick={add}>{t('＋ 割り当てを追加','+ Add assignment')}</button>
  </details>
}

export function FxEditor({s,adding}:{s:Workspace,adding:boolean}){
  const id=s.tab+':'+s.project.active
  const saved=s.sceneFx
  const savedCount=saved?1+(saved.after?.length??0):0
  const [layers,update]=useState<Options[]>(()=>saved?[saved,...(saved.after??[])].map(decode):(!adding&&recent.get(id))||[empty()])
  const [active,pick]=useState(0)
  const list=useRef<HTMLDivElement>(null)
  const chooseOnOpen=useRef(adding)
  useLayoutEffect(()=>{
    const area=list.current,row=area?.children[active]
    if(!area||!row)return
    const view=area.getBoundingClientRect(),item=row.getBoundingClientRect()
    if(item.top<view.top)area.scrollTop-=view.top-item.top
    else if(item.bottom>view.bottom)area.scrollTop+=item.bottom-view.bottom
  },[active,layers.length])
  const opts=layers[active]
  const multi=layers.length>1
  const selectedFile=useRef('')
  const [frame,seek]=useState(Math.max(0,Math.min(s.end,Math.round(s.tick.at))))
  const [range,setRange]=useState<[number,number]>(s.range)
  const [startAt,previewFrom]=useState<number>()
  const [first,last]=range
  const fromRange=startAt!=null&&startAt!==frame
  const [busy,pending]=useState<Mode|'pick'|'stop'>()
  const [progress,current]=useState<number>()
  const [result,done]=useState<Output>()
  const [err,fail]=useState('')
  const [warnings,notify]=useState<Diagnostic[]>([])
  const [applied,markApplied]=useState(false)
  const [after,setAfter]=useState<Picture>(),[before,setBefore]=useState<Picture>()
  const [showBase,base]=useState(false)
  const mounted=useRef(true)
  const submit=<T,>(op:string,settings?:unknown)=>invoke<T>('edit_fx',{tab:s.tab,request:{op,settings,revision:s.revision}})
  const key=JSON.stringify([s.revision,frame,layers])
  const clean=after?.key===key
  const knownTargets=useRef(new Map<string,TargetNote[]>())
  const unresolved=useRef(new Map<string,string[]>())
  const targetKey=(o:Options,index=active)=>JSON.stringify([index,o.file,o.root])
  // Frame and parameter edits invalidate the picture, not the FX's list of targets.
  const targets=knownTargets.current.get(targetKey(opts))
  const bindings=opts.assignments??[]
  const hasBase=before?.key===s.revision&&before.frame===frame
  const picture=showBase&&hasBase?before:after
  const valid=layers.every(o=>!!o.file.trim()&&representable(o.scale,10)&&representable(o.opacity,.01)
    &&o.assignments?.every(a=>a.object.trim()&&a.target.trim()&&a.effect.trim())!==false)
  const ready=valid&&!busy
  const validRange=first>=0&&last>=first&&last<=s.end
  useEffect(()=>{
    mounted.current=true
    if(chooseOnOpen.current){
      chooseOnOpen.current=false
      void browse('file','scene')
    }
    const off=listen<number>('fx-frame',e=>{if(mounted.current)current(e.payload)})
    return ()=>{mounted.current=false;void off.then(f=>f())}
  },[])
  useEffect(()=>{
    // A file chosen in this dialog is a preview request. Opening a project
    // or browsing a stack containing other files must not start it.
    if(!busy&&selectedFile.current){
      const chosen=selectedFile.current
      selectedFile.current=''
      if(layers.length===1&&opts.file===chosen&&ready)void run('preview')
    }
  },[busy,layers])
  function edit(next:Options[],index:number){
    recent.set(id,next)
    for(const oldId of recent.keys())if(!s.tabs.some(tab=>oldId.startsWith(tab.id+':')))recent.delete(oldId)
    update(next);pick(index);fail('');notify([]);markApplied(false);done(undefined);base(false)
  }
  function change(p:Partial<Options>){
    const next=layers.map((v,i)=>active===i?{...v,...p}:v)
    edit(next,active)
  }
  function move(by:number){
    const next=layers.slice(),at=active+by
    next.splice(at,0,...next.splice(active,1))
    edit(next,at)
  }
  async function browse(field:Field,append?:'scene'|'list',binding?:number){
    pending('pick')
    try{
      const value=await submit<string|null>(field)
      if(!mounted.current)return
      if(append){
        if(!value){if(append==='scene')pane.set(null);return}
        const existing=append==='list'||saved?layers:[]
        if(!existing.length)selectedFile.current=value
        edit([...existing,{...empty(),file:value}],existing.length)
      }else if(value&&binding!==undefined){
        change({assignments:bindings.map((r,i)=>i===binding?{...r,effect:value}:r)})
      }else if(value){
        if(field==='file'&&layers.length===1)selectedFile.current=value
        change(field==='file'?{file:value,root:'',material:'',params:'',assignments:undefined,controllers:undefined}:{[field]:value})
      }
    }catch(e){fail(String(e))}
    finally{pending(undefined)}
  }
  async function run(mode:Mode,start=frame){
    if(busy)return
    if(mode==='original'&&hasBase){base(!showBase);return}
    pending(mode);current(undefined);fail('');done(undefined)
    if(mode==='preview')previewFrom(start)
    if(mode!=='original'){notify([]);markApplied(false)}
    const sequence=mode==='export'
    try{
      if(mode==='remove'){
        await submit('remove')
        recent.delete(id);pane.set(null);return
      }
      const [head,...afterLayers]=layers.map(encode)
      const r=await submit<Output&Picture|null>(mode,{...head,after:afterLayers,
        revision:s.revision,
        first:sequence?first:mode==='preview'?start:frame,last:sequence?last:frame})
      if(!r||!mounted.current)return
      if(r.warnings?.length)notify(r.warnings)
      if(mode==='apply'){
        recent.delete(id)
        if(r.warnings?.length)markApplied(true)
        else pane.set(null)
        return
      }
      if(sequence)done(r)
      else if(mode==='original'){setBefore({image:r.image,key:s.revision,frame});base(true)}
      else{
        layers.forEach((o,i)=>{
          knownTargets.current.set(targetKey(o,i),r.targets?.filter(v=>v.layer===i)??[])
          unresolved.current.set(targetKey(o,i),r.missingControllers?.filter(([layer])=>layer===i).map(([,name])=>name)??[])
        })
        setAfter({image:r.image,key,frame});base(false)
      }
    }catch(e){fail(String(e))}
    finally{pending(undefined)}
  }
  function close(){
    if(!busy)pane.set(null)
    else if(busy!=='pick'&&busy!=='stop'){pending('stop');void submit('stop').catch(e=>fail(String(e)))}
  }
  const path=(field:Field,label:string,hint:string)=><div className="fx-row">
    <label htmlFor={'fx-'+field}>{label}</label>
    <div className="fx-pick" data-name={fileLabel(opts[field])}><input id={'fx-'+field} type="text" value={opts[field]} title={opts[field]} placeholder={hint}
      onChange={e=>change(field==='file'?{file:e.target.value,material:'',root:'',params:'',assignments:undefined,controllers:undefined}:{[field]:e.target.value})}/>
      <button type="button" onClick={()=>void browse(field)} aria-label={label+' '+t('を選択','Browse')}>{t('参照…','Browse…')}</button></div>
  </div>
  const selectFrame=(v:number)=>{seek(Math.round(Math.max(0,Math.min(s.end,v))));base(false);fail('')}
  const previewNote=!picture||showBase?'':!clean?t('前回の結果です。プレビューで更新できます。','Previous result. Select Preview to refresh.'):
    fromRange?t(startAt+'Fからの連続プレビュー','Sequential preview from frame '+startAt):''
  return <Dialog title={t('MMEエフェクト','MME effects')} id="fx-editor" width={1040} close={close}
    footer={<>
      <span className="fx-status" role="status">{busy==='export'?(progress==null?t('出力先を選んで描画','Choose a destination to render'):progress+' / '+last+' F'):
        busy==='preview'&&fromRange&&progress!=null?progress+' / '+frame+' F':
        busy==='stop'?t('停止中…','Stopping…'):busy==='apply'?t('FXを準備中…','Preparing FX…'):busy&&busy!=='pick'?t('描画中…','Rendering…'):
        <><span>{s.size.join(' × ')}</span>{previewNote&&<span>{previewNote}</span>}</>}</span>
      <button onClick={close} disabled={busy==='pick'||busy==='stop'}>{busy?t('停止','Stop'):t('閉じる','Close')}</button>
      <button id="fx-preview" type="button" disabled={!ready} onClick={()=>void run('preview')}>{t('プレビュー','Preview')}</button>
      <button id="fx-apply" type="button" disabled={!ready} className="prominent" onClick={()=>void run('apply')}>{t('シーンに適用','Apply to scene')}</button>
    </>}>
    <div className="fx-grid">
      <section className="fx-left">
        <div className="fx-display" aria-busy={!!busy}>
          {picture?<img src={picture.image} alt={showBase?t('適用前','Before'):t('適用後','After')}/>:
            <span>{t(opts.file?'プレビューで効果を確認':'FXまたはXファイルを選択',opts.file?'Select Preview to view the effect':'Choose an FX or X file')}</span>}
        </div>
        <div className="fx-strip">
          <button disabled={!!busy} onClick={()=>void run('original')} aria-pressed={showBase&&hasBase} id="fx-before">{t('適用前','Before')}</button>
          <button disabled={!clean||!!busy} onClick={()=>base(false)} aria-pressed={!showBase&&clean} id="fx-after">{t('適用後','After')}</button>
          <input type="range" aria-label={t('表示フレーム','Preview frame')} min={0} max={s.end} value={frame} disabled={!!busy} onChange={e=>selectFrame(Number(e.target.value))}/>
          <input id="fx-frame" type="number" aria-label={t('フレーム','Frame')} min={0} max={s.end} value={frame} disabled={!!busy} onChange={e=>selectFrame(Number(e.target.value))}/>F
        </div>
        <section className="fx-order" aria-label={t('エフェクトの適用順','Effect order')}>
          <div className="fx-order-head">
            <span>{t('適用順','Effect order')}{multi&&t('（'+layers.length+'件）',' ('+layers.length+')')}</span>
            <button type="button" id="fx-add" disabled={!!busy||!layers.every(v=>v.file.trim())}
              onClick={()=>void browse('file','list')}>{t('＋ 追加','+ Add')}</button>
            {multi&&<>
              <button type="button" id="fx-up" disabled={!!busy||!active} onClick={()=>move(-1)}>{t('上へ','Up')}</button>
              <button type="button" id="fx-down" disabled={!!busy||active+1>=layers.length} onClick={()=>move(1)}>{t('下へ','Down')}</button>
              <button type="button" id="fx-delete" disabled={!!busy} onClick={()=>edit(layers.filter((_,i)=>i!==active),Math.min(active,layers.length-2))}>{t('削除','Delete')}</button>
            </>}
          </div>
          <div className="fx-layers" ref={list}>
          {layers.map((v,i)=><button className="fx-layer" type="button" key={i} aria-pressed={i===active} title={v.file} disabled={!!busy} onClick={()=>pick(i)}>
            <span>{i+1}</span><span>{v.file.split(/[\\/]/).pop()||t('ファイルを選択','Select a file')}</span>
            <small>{v.scale}× · {v.opacity}%</small>
          </button>)}
          </div>
        </section>
        {saved&&<div className="fx-session">
          <span className="fx-note">{s.fxLive?t('シーンに'+savedCount+'件を適用中','Active in scene ('+savedCount+')'):t('再開するには「シーンに適用」','Select Apply to scene to reactivate')}</span>
          <button id="fx-remove" disabled={!!busy} type="button" onClick={()=>void run('remove')}>{t('シーンから外す','Remove from scene')}</button>
        </div>}
      </section>
      <div className="fx-side">
      <div className="fx-controls"><fieldset disabled={!!busy}>
        {path('file',t('エフェクト','Effect')+(multi?' '+(active+1):''),'.fx / .x')}
        <label className="fx-row">{t('倍率','Scale')}<span className="fx-value"><input type="number" id="fx-scale" step="any" value={opts.scale} onChange={e=>change({scale:e.target.value})}/><span>×</span></span></label>
        <div className="fx-row"><label htmlFor="fx-opacity">{t('不透明度','Opacity')}</label><div className="fx-value">
          <input type="range" aria-label={t('不透明度','Opacity')} min={0} max={100} value={opts.opacity} onChange={e=>change({opacity:e.target.value})}/>
          <input type="number" id="fx-opacity" step="any" value={opts.opacity} onChange={e=>change({opacity:e.target.value})}/><span>%</span>
        </div></div>
        {(!!bindings.length||targets?.length!==0)&&<Assignments rows={bindings} targets={targets??[]} actors={s.actors}
          update={assignments=>change({assignments:assignments.length?assignments:undefined})}
          browse={i=>void browse('material',undefined,i)}/>}
        <details className="fx-resources"><summary>{t('参照先とパラメーター','Resources and parameters')}</summary>
          <ControllerNames key={targetKey(opts)} missing={unresolved.current.get(targetKey(opts))??[]} actors={s.actors}
            values={opts.controllers} update={controllers=>change({controllers})}/>
          {path('root',t('配布フォルダー','Effect folder'),t('FXと同じ場所','Same folder as FX'))}
          {path('material',t('材質用FX','Material FX'),t('任意','Optional'))}
          <label className="fx-row">{t('数値の指定','Parameters')}<input type="text" id="fx-params" placeholder="Mix=0.5" value={opts.params} onChange={e=>change({params:e.target.value})}/></label>
          {targets?.some(v=>v.description)&&<div className="fx-targets" aria-label={t('描画先の説明','Target descriptions')}>
            {targets.filter(v=>v.description).map(({name,description},i)=><div key={i}><strong>{name}</strong> {description}</div>)}
          </div>}
        </details>
        <details className="fx-range"><summary>{t('連続プレビューと書き出し','Sequence preview and export')}</summary>
          <div className="fx-row"><label htmlFor="fx-first">{t('範囲','Range')}</label>
            <div className="fx-value">
              <input id="fx-first" aria-label={t('開始','Start')} type="number" min={0} max={s.end} value={first} onChange={e=>setRange([Math.trunc(Number(e.target.value)),last])}/>–
              <input id="fx-last" aria-label={t('終了','End')} type="number" min={0} max={s.end} value={last} onChange={e=>setRange([first,Math.trunc(Number(e.target.value))])}/><span>F</span>
            </div>
          </div>
          <button id="fx-history" type="button" disabled={!ready||first<0||first>frame} onClick={()=>{void run('preview',first)}} title={t('炎や残像など、前のフレームを使うFXを順番に計算します。','Compute effects that use earlier frames, such as flames or trails.')}>
            {t(first+'Fから'+frame+'Fまでプレビュー','Preview frames '+first+'–'+frame)}
          </button>
          <button id="fx-export" type="button" disabled={!ready||!validRange} onClick={()=>void run('export')}>{t('PNG連番を書き出し…','Export PNG sequence…')}</button>
          {!validRange&&<div className="fx-error" role="alert">{t('開始と終了を確認してください。','Check the export range.')}</div>}
          {first>frame&&<div className="fx-error" role="alert">{t('開始を表示フレーム以前にしてください。','Start at or before the preview frame.')}</div>}
        </details>
      </fieldset></div>
      {err&&<div className="fx-error" role="alert">{err}</div>}
      {!!warnings.length&&<div className="fx-error" role="alert">
        <div>{applied?t('シーンに適用しました。一部の処理を実行できませんでした。','Applied to the scene. Some operations could not run.'):t('一部の描画処理を実行できませんでした。','Some rendering operations could not run.')}</div>
        {warnings.map((d,i)=><details key={i} open={i===0}>
          <summary>{d.layer} · {d.file} · {d.name} ({d.stage})</summary>
          <div>{d.reason}</div>
        </details>)}
      </div>}
      {result&&<div className="fx-result" role="status">{t('保存しました','Saved')} · {result.written} PNG<br/>{result.folder}</div>}
      </div>
    </div>
  </Dialog>
}
