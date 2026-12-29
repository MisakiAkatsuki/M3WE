import {useEffect,useState} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {Dialog} from './Panel'
import {versionLabel} from './version'
import {pane,t} from './store'
import './link-diagnostics.css'

type Component={path:string,state:'present'|'missing'|'invalid'|'unreadable',version:string|null}
type Installation={mmd:boolean,importer:Component,effect:Component,engines:Component[]}
type Location={path:string,installations:Installation[],unreadable:boolean}
type Host={program:Component,plugins:Location}
type Report={running:Component,editors:Component[],hosts:Host[],shared:Location[]}
const present=(c:Component)=>c.state==='present'
const version=(c:Component)=>c.version??''
function stateText(c:Component){
  if(c.state==='missing')return t('見つかりません','Missing')
  if(c.state==='invalid')return t('構成を確認してください','Check installation')
  if(c.state==='unreadable')return t('読み取れません','Unreadable')
  return versionLabel(version(c))||t('ファイルあり','Found')
}
function FileInfo({item,label}:{item:Component,label:string}){
  return <div className="link-file">
    <span>{label}</span><span className={present(item)?'':'accent'}>{stateText(item)}</span>
    <div className="link-path" dir="auto">{item.path}</div>
  </div>
}
function hostName(h:Host){
  const v=h.program.version??''
  const major=Number(v.split('.')[0])
  const year=major>=25&&major<100?String(2000+major):''
  return ['After Effects',year,v].filter(Boolean).join('　')
}

function Plugin({mmd,locations,running}:{mmd:boolean,locations:Location[],running:Component}){
  const copies=locations.flatMap(root=>root.installations.filter(x=>x.mmd===mmd))
  const pieces=copies.flatMap(x=>[x.importer,x.effect])
  const engines=copies.flatMap(x=>x.engines)
  const duplicate=(['importer','effect'] as const).some(key=>copies.filter(x=>x[key].state!=='missing').length>1)
  const missing=pieces.some(x=>!present(x))
  const noEngine=copies.some(x=>!x.engines.length||x.engines.some(c=>!present(c)))
  const versions=new Set(pieces.filter(present).map(version).filter(Boolean))
  const engineVersions=new Set(engines.filter(present).map(version).filter(Boolean))
  const mismatch=versions.size>1||[...engineVersions].some(v=>versions.size&&!versions.has(v))
  const other=!mmd&&engines.some(x=>present(x)&&x.path!==running.path)
  const status=!copies.length?t('未検出','Not found'):duplicate?t('重複あり','Duplicates'):
    missing?t('構成を確認','Check files'):noEngine?(mmd?t('描画プログラムを確認','Check renderer'):t('本体を確認','Check editor')):
    t('必要なファイルあり','Files present')
  return <section className="link-product">
    <div className="link-summary"><strong>{mmd?'MMD Link':'M3WE Link'}</strong>
      {versions.size===1&&<span>{versionLabel([...versions][0])}</span>}
      <span className={copies.length&&(missing||duplicate||noEngine)?'accent':''}>{status}</span>
    </div>
    <p>{mmd?t('PMMの読み込みとVMDの読み書きに使います。M3WE本体は不要です。','Imports PMM and reads and writes VMD. Runs without the editor.'):
      t('M3WEの作品を読み込み、インストールした本体で描画します。','Opens M3WE projects and renders them with the installed editor.')}</p>
    {duplicate&&<p>{t('同じプラグインが複数あります。下の一覧で配置先を確認してください。','More than one copy was found. Check the locations below.')}</p>}
    {(missing||noEngine)&&<p>{noEngine&&!mmd?t('参照先のM3WE本体が見つかりません。統合版で本体をインストールしてください。','The linked editor is missing. Install M3WE with the combined installer.'):
      t('必要なファイルを確認できません。配置先を確認し、必要に応じてプラグインを再インストールしてください。','Check the file locations and reinstall this plug-in if needed.')}</p>}
    {other&&<p>{t('参照先は起動中のM3WEとは別の場所にあります。','The linked editor is in a different location from this running copy.')}</p>}
    {mismatch&&<p>{t('ファイルごとにバージョンが異なります。','These files have different versions.')}</p>}
    {copies.length>0&&<details>
      <summary tabIndex={0}>{t('ファイルと参照先','Files and linked applications')}</summary>
      {copies.map(c=><div className="link-set" key={c.importer.path}>
        <FileInfo item={c.importer} label={mmd?t('読み込み・書き出し','Import and export'):t('読み込み','Import')}/>
        <FileInfo item={c.effect} label={t('エフェクト','Effect')}/>
        {c.engines.map((engine,i)=><FileInfo item={engine} key={engine.path}
          label={!mmd?t('参照先のM3WE','Linked editor'):c.engines.length===1?t('描画プログラム','Renderer'):
            i===0?t('読み書き用の描画プログラム','Import and export renderer'):t('エフェクト用の描画プログラム','Effect renderer')}/>)}
      </div>)}
    </details>}
  </section>
}

export function LinkDiagnostics(){
  const [report,show]=useState<Report|null>(null)
  const [selection,select]=useState('')
  const [error,failed]=useState(false)
  const [request,refresh]=useState(0)
  useEffect(()=>{
    let current=true
    invoke<Report>('inspect_links').then(result=>{if(current)show(result)}).catch(()=>{if(current)failed(true)})
    return ()=>{current=false}
  },[request])
  const host=report?.hosts.find(h=>h.program.path===selection)??report?.hosts[0]
  const locations=[...(host?[host.plugins]:[]),...(report?.shared??[])]
  const busy=!report&&!error
  return <Dialog title={t('After Effects 連携の確認','Check After Effects integration')} width={544}
    className="link-check" footer={<>
      <button disabled={busy} onClick={()=>{failed(false);show(null);refresh(request+1)}}>{t('再確認','Check again')}</button>
      <span className="spring"/>
      <button className="prominent" data-dialog-default onClick={()=>pane.set(null)}>{t('閉じる','Close')}</button>
    </>}>
    {busy&&<p role="status">{t('インストール先を確認しています…','Checking installation locations…')}</p>}
    {error&&<p role="alert">{t('インストール先を確認できませんでした。もう一度お試しください。','Could not check installation locations. Try again.')}</p>}
    {report&&<div className="link-results" key={host?.program.path}>
      {host?<label className="link-host">{t('確認するバージョン','Version to check')}
        <select value={host.program.path} onChange={e=>select(e.currentTarget.value)}>
          {report.hosts.map(h=><option key={h.program.path} value={h.program.path}>{hostName(h)}</option>)}
        </select>
      </label>:<p>{t('標準の場所にAfter Effects 2025以降が見つかりません。共通のプラグインフォルダーだけを確認しました。','After Effects 2025 or later was not found in the standard locations. Only shared plug-in locations were checked.')}</p>}
      {host&&!present(host.program)&&<p>{t('このバージョンのAfter Effects本体を確認できません。','The application for this version of After Effects could not be verified.')}</p>}
      <details className="link-paths">
        <summary tabIndex={0}>{t('起動中のM3WEと確認先','Running editor and locations checked')}　{versionLabel(version(report.running))}</summary>
        <FileInfo item={report.running} label={t('起動中のM3WE','Running editor')}/>
        {report.editors.map((app,i)=><FileInfo item={app} key={app.path} label={i===report.editors.findIndex(present)?
          t('インストール済みのM3WE','Installed editor'):t('ほかのインストール先','Other installation')}/>)}
        {host&&<FileInfo item={host.program} label="After Effects"/>}
        {locations.map(root=><div className="link-file" key={root.path}>
          <span>{root===host?.plugins?t('このバージョン専用','Version-specific plug-ins'):t('共通プラグイン','Shared plug-ins')}</span>
          {root.unreadable&&<span className="accent">{t('確認できない場所があります','Access incomplete')}</span>}
          <div className="link-path">{root.path}</div>
        </div>)}
      </details>
      {locations.some(root=>root.unreadable)&&<p role="status">{t('一部の場所を確認できません。確認先とアクセス権をご確認ください。','Some locations could not be read. Check the paths and permissions.')}</p>}
      <Plugin mmd={false} locations={locations} running={report.running}/>
      <Plugin mmd locations={locations} running={report.running}/>
      <p className="link-note">{t('ファイルの配置を確認した結果です。After Effectsでの読み込み状況は含みません。','These results show files on disk. They do not indicate which plug-ins After Effects has loaded.')}</p>
    </div>}
  </Dialog>
}
