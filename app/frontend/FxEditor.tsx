import {useEffect,useLayoutEffect,useRef,useState} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {listen} from '@tauri-apps/api/event'
import {Dialog} from './Panel'
import {pane,t,type Workspace,type FxLayer} from './store'
import './fx-editor.css'

type Options={file:string,root:string,material:string,native:boolean,scale:string,opacity:string,params:string}
type Field='file'|'material'|'root'
type Mode='preview'|'original'|'export'|'apply'|'remove'
type Output={folder:string,written:number}
type TargetNote={layer:number,name:string,description:string}
type Picture={image:string,key:string,frame:number,targets?:TargetNote[]}
const recent=new Map<string,Options[]>()
const empty=():Options=>({file:'',root:'',material:'',native:false,scale:'1',opacity:'100',params:''})
const encode=(x:Options):FxLayer=>({...x,file:x.file.trim(),root:x.root.trim(),material:x.material.trim(),scale:Number(x.scale),opacity:Number(x.opacity)/100})
function percent(value:number){
  const rounded=Math.round(value*10000)/100
  return Math.fround(rounded/100)===Math.fround(value)?rounded:value*100
}
const representable=(text:string,factor:number)=>text.trim()!==''&&Number.isFinite(Math.fround(Number(text)*factor))
function decode({file,root,material,scale,opacity,params,native}:FxLayer,win:boolean):Options{
  return {file,root,material,scale:String(scale),opacity:String(percent(opacity)),params,native:win&&native}
}

export function FxEditor({s,adding}:{s:Workspace,adding:boolean}){
  const id=s.tab+':'+s.project.active
  const win=s.fxEngine==='windows'
  const saved=s.sceneFx
  const savedCount=saved?1+(saved.after?.length??0):0
  const [layers,update]=useState<Options[]>(()=>saved?[saved,...(saved.after??[])].map(v=>decode(v,win)):(!adding&&recent.get(id))||[empty()])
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
  const [trusted,trust]=useState(false)
  const [link,setLink]=useState(false)
  const touched=useRef(false)
  function linkToAE(value:boolean){touched.current=true;setLink(value)}
  const [frame,seek]=useState(Math.max(0,Math.min(s.end,Math.round(s.tick.at))))
  const [range,setRange]=useState<[number,number]>(s.range)
  const [busy,pending]=useState<Mode|'pick'|'stop'>()
  const [progress,current]=useState<number>()
  const [result,done]=useState<Output>()
  const [err,fail]=useState('')
  const [after,setAfter]=useState<Picture>(),[before,setBefore]=useState<Picture>()
  const [showBase,base]=useState(false)
  const mounted=useRef(true)
  const submit=<T,>(op:string,settings?:unknown)=>invoke<T>('edit_fx',{tab:s.tab,request:{op,settings,revision:s.revision}})
  const key=JSON.stringify([s.revision,frame,layers])
  const clean=after?.key===key
  const targets=clean?after?.targets?.filter(v=>v.layer===active):undefined
  const hasBase=before?.key===s.revision&&before.frame===frame
  const picture=showBase&&hasBase?before:after
  const valid=trusted&&layers.every(o=>!!o.file.trim()&&representable(o.scale,10)&&representable(o.opacity,.01))
  const ready=valid&&!busy
  const [first,last]=range
  const validRange=first>=0&&last>=first&&last<=s.end
  useEffect(()=>{
    mounted.current=true
    if(chooseOnOpen.current){
      chooseOnOpen.current=false
      void browse('file',true)
    }
    if(saved&&s.fxSaved&&!adding)void submit<boolean>('link-status').then(value=>{
      if(mounted.current&&!touched.current)setLink(value)
    }).catch(e=>{if(mounted.current)fail(String(e))})
    const off=listen<number>('fx-frame',e=>{if(mounted.current)current(e.payload)})
    return ()=>{mounted.current=false;void off.then(f=>f())}
  },[])
  function edit(next:Options[],index:number,review=true){
    if(review){trust(false);linkToAE(false)}
    if(next.length>1&&next.some(o=>o.native))next=next.map(o=>o.native?{...o,native:false}:o)
    recent.set(id,next)
    for(const oldId of recent.keys())if(!s.tabs.some(tab=>oldId.startsWith(tab.id+':')))recent.delete(oldId)
    update(next);pick(index);fail('');done(undefined);base(false)
  }
  function change(p:Partial<Options>){
    const next=layers.map((v,i)=>active===i?{...v,...p}:v)
    edit(next,active,p.file!=null||p.root!=null||p.material!=null||p.native!=null)
  }
  function move(by:number){
    const next=layers.slice(),at=active+by
    next.splice(at,0,...next.splice(active,1))
    edit(next,at)
  }
  async function browse(field:Field,append=false){
    pending('pick')
    try{
      const value=await submit<string|null>(field)
      if(!mounted.current)return
      if(append){
        if(!value){pane.set(null);return}
        const existing=saved?layers:[]
        edit([...existing,{...empty(),file:value}],existing.length)
      }else if(value)change(field==='file'?{file:value,root:'',material:'',params:''}:{[field]:value})
    }catch(e){fail(String(e))}
    finally{pending(undefined)}
  }
  async function run(mode:Mode){
    if(busy)return
    if(mode==='original'&&hasBase){base(!showBase);return}
    pending(mode);current(undefined);fail('');done(undefined)
    const sequence=mode==='export'
    try{
      if(mode==='remove'){
        await submit('remove')
        recent.delete(id);pane.set(null);return
      }
      const [head,...afterLayers]=layers.map(encode)
      const r=await submit<Output&Picture|null>(mode,{...head,after:afterLayers,
        revision:s.revision,trusted,link:link&&s.fxSaved,first:sequence?first:frame,last:sequence?last:frame})
      if(!r||!mounted.current)return
      if(mode==='apply'){recent.delete(id);pane.set(null);return}
      if(sequence)done(r)
      else if(mode==='original'){setBefore({image:r.image,key:s.revision,frame});base(true)}
      else{setAfter({image:r.image,key,frame,targets:r.targets});base(false)}
    }catch(e){fail(String(e))}
    finally{pending(undefined)}
  }
  function close(){
    if(!busy)pane.set(null)
    else if(busy!=='pick'&&busy!=='stop'){pending('stop');void submit('stop').catch(e=>fail(String(e)))}
  }
  const path=(field:Field,label:string,hint:string)=><div className="fx-path">
    <label htmlFor={'fx-'+field}>{label}</label>
    <div><input id={'fx-'+field} type="text" value={opts[field]} title={opts[field]} placeholder={hint}
      onChange={e=>change(field==='file'?{file:e.target.value,material:'',root:'',params:''}:{[field]:e.target.value})}/>
      <button type="button" onClick={()=>void browse(field)} aria-label={label+' '+t('を選択','Browse')}>{t('参照…','Browse…')}</button></div>
  </div>
  const selectFrame=(v:number)=>{seek(Math.round(Math.max(0,Math.min(s.end,v))));base(false);fail('')}
  return <Dialog title={t('MMEエフェクト','MME effects')} id="fx-editor" width={954} close={close}
    footer={<>
      <span className="fx-status" role="status">{busy==='export'?(progress==null?t('出力先を選んで描画','Choose a destination to render'):progress+' / '+last+' F'):
        busy==='stop'?t('停止中…','Stopping…'):busy==='apply'?t('FXを準備中…','Preparing FX…'):busy&&busy!=='pick'?t('描画中…','Rendering…'):s.size.join(' × ')+' · PNG'}</span>
      <button onClick={close} disabled={busy==='pick'||busy==='stop'}>{busy?t('停止','Stop'):t('閉じる','Close')}</button>
      <button id="fx-preview" type="button" disabled={!ready} onClick={()=>void run('preview')}>{t('プレビュー','Preview')}</button>
      <button id="fx-export" type="button" disabled={!ready||!validRange} onClick={()=>void run('export')}>{t('PNG連番を書き出し…','Export PNG sequence…')}</button>
      <button id="fx-apply" type="button" disabled={!ready} className="prominent" onClick={()=>void run('apply')}>{t('シーンに適用','Apply to scene')}</button>
    </>}>
    <div className="fx-grid">
      <section className="fx-left">
        <div className="fx-display" aria-busy={!!busy}>
          {picture?<img src={picture.image} alt={showBase?t('適用前','Before'):t('適用後','After')}/>:
            <span>{t('FXまたはXファイルを選んでプレビュー','Choose an FX or X file to preview')}</span>}
        </div>
        <div className="fx-strip">
          <button disabled={!!busy} onClick={()=>void run('original')} aria-pressed={showBase&&hasBase} id="fx-before">{t('適用前','Before')}</button>
          <button disabled={!clean||!!busy} onClick={()=>base(false)} aria-pressed={!showBase&&clean} id="fx-after">{t('適用後','After')}</button>
          <input type="range" aria-label={t('表示フレーム','Preview frame')} min={0} max={s.end} value={frame} disabled={!!busy} onChange={e=>selectFrame(Number(e.target.value))}/>
          <input id="fx-frame" type="number" aria-label={t('フレーム','Frame')} min={0} max={s.end} value={frame} disabled={!!busy} onChange={e=>selectFrame(Number(e.target.value))}/>F
        </div>
        {picture&&!showBase&&!clean&&<span className="fx-note">{t('前回の結果です。プレビューで更新できます。','Previous result. Select Preview to refresh.')}</span>}
        <section className="fx-order" aria-label={t('エフェクトの適用順','Effect order')}>
          <div className="fx-order-head">
            <span>{t('適用順','Effect order')}{multi&&t('（'+layers.length+'件）',' ('+layers.length+')')}</span>
            <button type="button" id="fx-add" disabled={!!busy||!layers.every(v=>v.file.trim())}
              onClick={()=>edit([...layers,empty()],layers.length)}>{t('＋ 追加','+ Add')}</button>
            <button type="button" id="fx-up" disabled={!!busy||!active} onClick={()=>move(-1)}>{t('上へ','Up')}</button>
            <button type="button" id="fx-down" disabled={!!busy||active+1>=layers.length} onClick={()=>move(1)}>{t('下へ','Down')}</button>
            <button type="button" id="fx-delete" disabled={!!busy||!multi} onClick={()=>edit(layers.filter((_,i)=>i!==active),Math.min(active,layers.length-2))}>{t('削除','Delete')}</button>
          </div>
          <div className="fx-layers" ref={list}>
          {layers.map((v,i)=><button className="fx-layer" type="button" key={i} aria-pressed={i===active} title={v.file} disabled={!!busy} onClick={()=>pick(i)}>
            <span>{i+1}</span><span>{v.file.split(/[\\/]/).pop()||t('ファイルを選択','Select a file')}</span>
            <small>{v.scale}× · {v.opacity}%</small>
          </button>)}
          </div>
        </section>
        {targets?.length?<section className="fx-targets" aria-label={t('オフスクリーンの説明','Offscreen target descriptions')} aria-live="polite">
          {targets.map(({name,description},i)=><div key={i}><strong>{name}</strong> {description}</div>)}
        </section>:null}
        <div className="fx-session">
          <span className="fx-note">{saved?(s.fxLive?t('シーンには現在'+savedCount+'件を適用中','Active in the scene ('+savedCount+')'):t('保存済みのFXは停止中です','Saved effects are inactive')):t('「シーンに適用」で動画にも反映','Apply to include in video exports')}
          {win&&<><br/>{t('編集画面ではMac共通の描画方式を使います。','The viewer uses the cross-platform renderer.')}</>}</span>
          {saved&&<button id="fx-remove" disabled={!!busy} type="button" onClick={()=>void run('remove')}>{t('シーンから外す','Remove from scene')}</button>}
        </div>
        {err&&<div className="fx-error" role="alert">{err}</div>}
        {result&&<div className="fx-result">{t('保存しました','Saved')} · {result.written} PNG<br/>{result.folder}</div>}
      </section>
      <fieldset disabled={!!busy} className="fx-controls">
        {path('file',t('エフェクト','Effect')+(multi?' '+(active+1):''),'.fx / .x')}
        {win&&<label>{t('確認・書き出し','Preview / export')}<select id="fx-engine" disabled={multi} value={!multi&&opts.native?'native':'portable'} onChange={e=>change({native:e.target.value==='native'})}>
          <option value="portable">{t('Mac共通','Cross-platform')} · Slang</option><option value="native">Direct3D 9</option>
        </select></label>}
        <label>{t('倍率','Scale')}<span><input type="number" id="fx-scale" step="any" value={opts.scale} onChange={e=>change({scale:e.target.value})}/> ×</span></label>
        <label>{t('不透明度','Opacity')}<input type="range" min={0} max={100} value={opts.opacity} onChange={e=>change({opacity:e.target.value})}/>
          <span><input type="number" step="any" value={opts.opacity} onChange={e=>change({opacity:e.target.value})}/> %</span></label>
        <details><summary>{t('参照先とパラメーター','Resources and parameters')}</summary>
          {path('root',t('配布フォルダー','Effect folder'),t('FXと同じ場所','Same folder as FX'))}
          {path('material',t('材質用FX','Material FX'),t('任意','Optional'))}
          <label>{t('数値の指定','Parameters')}<input type="text" id="fx-params" placeholder="Mix=0.5" value={opts.params} onChange={e=>change({params:e.target.value})}/></label>
        </details>
        <div className="fx-frames">
          <strong>{t('書き出し範囲','Export range')}</strong>
          <input id="fx-first" aria-label={t('開始','Start')} type="number" min={0} max={s.end} value={first} onChange={e=>setRange([Math.trunc(Number(e.target.value)),last])}/>–
          <input id="fx-last" aria-label={t('終了','End')} type="number" min={0} max={s.end} value={last} onChange={e=>setRange([first,Math.trunc(Number(e.target.value))])}/>F
        </div>
        {!validRange&&<span className="fx-error">{t('開始と終了を確認してください。','Check the export range.')}</span>}
        <label className="fx-trust"><input id="fx-trust" type="checkbox" checked={trusted} onChange={e=>trust(e.target.checked)}/>
          {multi?t('すべてのFXと参照ファイルを信頼して実行する','I trust all listed effects and their referenced files'):t('選択したFXと参照ファイルを信頼して実行する','I trust this effect and its referenced files')}</label>
        <label className="fx-trust"><input id="fx-link" type="checkbox" checked={link&&s.fxSaved} disabled={!s.fxSaved} onChange={e=>linkToAE(e.target.checked)}/>
          {t('このPCでAE連携にも適用','Allow in After Effects on this computer')}</label>
        <span className="fx-note">{!s.fxSaved?t('AE連携を使うには、先に作品を保存してください。','Save the project before enabling After Effects.')
          :link?t('適用後に作品を保存し、AEで再読み込みしてください。','Save after applying, then reload in AE.')
          :t('チェックを外して適用するとAE連携を解除します。','Apply with this option off to revoke AE access.')}</span>
        <span className="fx-note">{t('開き直したらFXを確認し、再適用してください。','Review and reapply the effects after reopening.')}</span>
      </fieldset>
    </div>
  </Dialog>
}
