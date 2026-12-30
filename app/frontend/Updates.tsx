import {useEffect,useState} from 'react'
import {getVersion} from '@tauri-apps/api/app'
import {invoke} from '@tauri-apps/api/core'
import {listen} from '@tauri-apps/api/event'
import {Dialog} from './Panel'
import {Icon} from './widgets'
import {isMac} from './platform'
import {UpdateTransfer} from './update-transfer'
import {versionLabel} from './version'
import {atom,pane,t} from './store'
import './updates.css'

export const updatesSupported=isMac||navigator.userAgent.includes('Windows')

type Changes={version:string,ja:string,en:string}
type Notes={version:string,notes?:string,history?:Changes[]}
type Candidate=Notes&{incomplete?:boolean}
type CheckResult={release:Candidate,recent?:never}|{release?:never,recent:Notes|null}
function legacyNotes(notes:string){
  const sections=notes.trim().match(/^### 日本語\r?\n([\s\S]+?)\r?\n### English\r?\n([\s\S]+)$/)
  return sections?t(sections[1].trim(),sections[2].trim()):notes
}
function UpdateNotes({release,recent=false}:{release:Candidate,recent?:boolean}){
  const title=(recent?'':t('新しいバージョン','New version')+'　')+versionLabel(release.version)
  const label=recent?t('最近の更新','Recent updates'):t('更新内容','Release notes')
  if(!release.history?.length)return <>
    <strong>{title}</strong>
    {release.notes&&<div className="update-notes" role="region" aria-label={label} tabIndex={0}>{legacyNotes(release.notes)}</div>}
  </>
  return <div className="update-notes" role="region" aria-label={label} tabIndex={0}>
    {release.history.map((change,index)=><div className="update-version" key={change.version}>
      <h3>{index===0?title:versionLabel(change.version)}</h3>
      {t(change.ja,change.en)}
    </div>)}
    {release.incomplete&&<p role="status">{t('以前のバージョンの更新内容を一部取得できませんでした。','Some earlier release notes could not be loaded.')}</p>}
  </div>
}
type Step='idle'|'checking'|'current'|'available'|'download'|'cancelling'|'ready'|'install'|'error'
type View={step:Step,release?:Candidate,recent?:Notes|null,error?:string,bytes?:number,total?:number}
type Settings={automatic:boolean,last:number,skip:string}
const key='m3we.updates.v1'
function read():Settings{
  try{
    const saved=JSON.parse(localStorage.getItem(key)||'{}')
    return {automatic:saved.automatic!==false,last:Number(saved.last)||0,skip:String(saved.skip||'')}
  }catch{return {automatic:true,last:0,skip:''}}
}
const preferences=atom(read())
export const automaticUpdates=()=>preferences.get().automatic
export const setAutomaticUpdates=(automatic:boolean)=>remember({automatic})
function remember(change:Partial<Settings>){
  const value={...preferences.get(),...change}
  preferences.set(value)
  try{localStorage.setItem(key,JSON.stringify(value))}catch{ /* In-memory only this session. */ }
}
const view=atom<View>({step:'idle'})
const command=<T,>(op:string,version?:string,id?:number)=>invoke<T>('update_control',{op,version:version??null,id:id??null})
const busy=(step:Step)=>step==='checking'||step==='download'||step==='cancelling'||step==='install'
async function check(automatic=false){
  if(busy(view.get().step)||view.get().release)return
  const settings=read()
  const elapsed=Date.now()-settings.last
  if(automatic&&(!settings.automatic||(elapsed>=0&&elapsed<86400000)))return
  remember({last:Date.now()})
  view.set({step:'checking'})
  try {
    const {release,recent}=await command<CheckResult>('check')
    if(automatic&&(!preferences.get().automatic||preferences.get().skip===release?.version)&&pane.get()!=='updates'){
      view.set({step:'idle'})
    }else view.set(release?{step:'available',release}:{step:'current',recent})
  }catch(error){
    view.set(automatic&&pane.get()!=='updates'?{step:'idle'}:{step:'error',error:String(error)})
  }
}
export function openUpdates(){
  pane.set('updates')
  void check()
}
let active:UpdateTransfer|undefined
async function transfer(release:Candidate){
  if(active||busy(view.get().step))return
  const job=new UpdateTransfer({
    listen:progress=>listen<[number,number,number|null]>('update-bytes',({payload})=>progress(...payload)),
    fetch:id=>command('download',release.version,id),
    cancel:id=>command('cancel',release.version,id)
  })
  active=job
  view.set({step:'download',release,bytes:0})
  const error=await job.run((bytes,total)=>view.set({step:'download',release,bytes,total}))
  active=undefined
  if(error&&['source','signature','size','unpublished'].includes(error))view.set({step:'error',error})
  else view.set(error?{step:'available',release,error}:{step:'ready',release})
}
function cancel(){
  const {step,release}=view.get()
  if(!active||step!=='download'||!release)return
  view.set({step:'cancelling',release})
  active.stop()
}
async function apply(release:Candidate){
  if(view.get().step!=='ready')return
  view.set({step:'install',release})
  try{await command('install',release.version)}
  catch(error){
    const code=String(error)
    if(['package','signature','location','rollback'].includes(code))view.set({step:'error',error:code})
    else view.set({step:code==='changed'?'available':'ready',release,error:code})
  }
}
function describe(code:string){
  switch(code){
    case 'unpublished':return t('現在、この環境向けの更新ファイルは配信されていません。','No update is available for this platform yet.')
    case 'unavailable':return t('この環境では更新を確認できません。','This installation cannot check for updates.')
    case 'config':return t('更新の設定を読み込めません。M3WEを再起動して、もう一度お試しください。','M3WE could not load the update settings. Restart M3WE and try again.')
    case 'source':return t('配信元の情報を確認できなかったため、更新を中止しました。','M3WE stopped the update because it could not verify the source.')
    case 'signature':return t('更新ファイルの署名を確認できなかったため、インストールを中止しました。','M3WE could not verify the update signature. The update was not installed.')
    case 'location':return t('M3WE.appを、書き込み権限のあるフォルダに移してから起動してください。','Move M3WE.app to a folder you can write to and open it from there.')
    case 'size':return t('更新ファイルが容量の上限を超えたため、ダウンロードを中止しました。','The download stopped because the update exceeded the size limit.')
    case 'package':return t('更新ファイルの内容かバージョンに問題があります。現在のM3WEはそのまま使えます。','M3WE could not verify the package or its version. You can keep using the current version.')
    case 'rollback':return t('更新後のM3WEを起動できず、以前のバージョンにも戻せませんでした。M3WEを再インストールしてください。','M3WE could not start or restore the previous version. Reinstall M3WE.')
    case 'working':return t('再生を止めて設定画面を閉じ、読み込みや書き出し、計算が終わってからお試しください。AI連携を使用中の場合は接続を解除してください。','Stop playback, close settings and wait for file operations and calculations to finish. Disconnect any active AI session, then try again.')
    case 'busy':return t('別の処理が終わってから、もう一度お試しください。','Wait for the current task to finish, then try again.')
    case 'unsaved':return t('未登録の変更を登録または破棄して、開いている作品をすべて保存してください。','Record or discard pending changes, then save all open projects.')
    case 'running':return t('ほかに起動しているM3WEを終了してください。After EffectsでM3WEを使用している場合は、After Effectsも終了してください。','Quit other copies of M3WE. If After Effects is using M3WE, quit After Effects as well.')
    case 'cancelled':return t('ダウンロードを中止しました。','Download cancelled.')
    case 'settings':return t('作業画面の設定を保存できません。空き容量と保存先の書き込み権限を確認してください。','Could not save your workspace. Check free space and write permissions.')
    case 'install':return isMac
      ?t('アプリを更新できません。空き容量と書き込み権限を確認してください。','Could not update the app. Check free space and write permissions.')
      :t('インストーラーを起動できません。現在のバージョンで作業を続けられます。','The installer could not start. You can keep using this version.')
    case 'changed':return t('更新ファイルをもう一度ダウンロードしてください。','Download the update again.')
    default:return t('更新を取得できません。インターネット接続を確認し、もう一度お試しください。','Could not retrieve the update. Check your connection and try again.')
  }
}
export function UpdateStatus(){
  const state=view.use()
  useEffect(()=>{
    const timer=setTimeout(()=>void check(true),8000)
    return ()=>clearTimeout(timer)
  },[])
  if(!state.release)return null
  return <button className="update-hint" onClick={openUpdates}>
    {state.step==='cancelling'?t('中止中…','Cancelling…'):state.step==='ready'?t('再起動して更新','Restart and update'):state.step==='download'?t('更新を取得中…','Downloading…'):t('更新あり','Update available')}　{versionLabel(state.release.version)}
  </button>
}
export function UpdatePanel(){
  const {step,release,recent,error,bytes=0,total}=view.use()
  const prefs=preferences.use()
  const [version,setVersion]=useState('')
  useEffect(()=>{void getVersion().then(setVersion).catch(()=>{})},[])
  function close(){if(view.get().step!=='install')pane.set(null)}
  function skip(){
    if(!release)return
    remember({skip:release.version})
    view.set({step:'idle'})
    close()
  }
  return <Dialog title={t('M3WEの更新','M3WE updates')} width={560} close={close}>
    <div className="update-info">
      <strong>M3WE　{versionLabel(version)}</strong>
      <label><input type="checkbox" checked={prefs.automatic} onChange={e=>setAutomaticUpdates(e.target.checked)}/>{t('起動時に更新を確認','Check on startup')}</label>
    </div>
    <p className="update-help">{prefs.automatic
      ?t('前回の確認から24時間以上たっていれば、起動時に新しいバージョンがあるか確認します。','M3WE checks for updates at startup if at least 24 hours have passed since the last check.')
      :t('「ヘルプ」→「更新を確認」で、いつでも新しいバージョンを確認できます。','Startup checks are off. You can still choose Help → Check for updates at any time.')}</p>
    {release&&<p className="update-help">{t('「再起動して更新」を選ぶと、M3WE本体を更新します。After Effects用プラグインは個別に更新してください。','Select Restart and update to install the update. Update After Effects plug-ins separately.')}</p>}
    <section className="update-detail" aria-live="polite">
      {step==='checking'&&<strong>{t('更新を確認中…','Checking for updates…')}</strong>}
      {step==='current'&&<strong className="update-current"><Icon name="check" size={17}/>{t('最新のバージョンです。','You’re up to date.')}</strong>}
      {release&&<>
        <UpdateNotes release={release}/>
        {step==='download'&&<><progress aria-label={t('ダウンロード','Download')} max={total||1} value={total?bytes:undefined}/>
          <span>{(bytes/1048576).toFixed(1)} MB{total?' / '+(total/1048576).toFixed(1)+' MB':''}</span></>}
        {step==='ready'&&<p>{t('更新ファイルを確認しました。再起動する前に作品を保存してください。','The update is ready. Save your work before restarting.')}</p>}
        {step==='cancelling'&&<p>{t('ダウンロードを中止しています…','Cancelling download…')}</p>}
        {step==='install'&&<p>{isMac?t('更新して再起動しています…','Updating and restarting…'):t('インストーラーを起動中…','Starting the installer…')}</p>}
      </>}
      {error&&<p role="status">{describe(error)}</p>}
    </section>
    {step==='current'&&recent&&<section className="update-recent">
      <strong>{t('最近の更新','Recent updates')}</strong>
      <UpdateNotes release={recent} recent/>
    </section>}
    <div className="strip update-actions">
      {step==='available'&&release&&<><button onClick={skip}>{t('このバージョンをスキップ','Skip this version')}</button>
        <button onClick={close}>{t('後で','Later')}</button>
        <button className="primary" onClick={()=>void transfer(release)}>{t('ダウンロード','Download')}</button></>}
      {step==='download'&&<button onClick={()=>void cancel()}>{t('ダウンロードを中止','Cancel download')}</button>}
      {step==='ready'&&release&&<><button onClick={close}>{t('後で','Later')}</button>
        <button className="primary" onClick={()=>void apply(release)}>{t('再起動して更新','Restart and update')}</button></>}
      {!release&&!busy(step)&&<button onClick={()=>void check()}>{t('更新を確認','Check for updates')}</button>}
    </div>
  </Dialog>
}
