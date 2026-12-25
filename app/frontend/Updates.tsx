import {useEffect,useState} from 'react'
import {getVersion} from '@tauri-apps/api/app'
import {invoke} from '@tauri-apps/api/core'
import {listen} from '@tauri-apps/api/event'
import {Dialog} from './Panel'
import {isMac} from './platform'
import {UpdateTransfer} from './update-transfer'
import {atom,pane,t} from './store'
import './updates.css'

export const updatesSupported=isMac||navigator.userAgent.includes('Windows')

export function versionLabel(v:string,compact=false){
  const found=/^(\d\d)\.(\d{3,4})\.(\d+)$/.exec(v)
  if(!found)return v
  const day='20'+found[1]+found[2].padStart(4,'0')
  return compact?day+'.'+found[3]:t(day+'（ビルド'+found[3]+'）',day+' (build '+found[3]+')')
}
type Candidate={version:string,notes:string}
type Step='idle'|'checking'|'current'|'available'|'download'|'cancelling'|'ready'|'install'|'error'
type View={step:Step,release?:Candidate,error?:string,bytes?:number,total?:number}
type Settings={automatic:boolean,last:number,skip:string}
const key='m3we.updates.v1'
function read():Settings{
  try{
    const saved=JSON.parse(localStorage.getItem(key)||'{}')
    return {automatic:saved.automatic!==false,last:Number(saved.last)||0,skip:String(saved.skip||'')}
  }catch{return {automatic:true,last:0,skip:''}}
}
const preferences=atom(read())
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
    const release=await command<Candidate|null>('check')
    if(automatic&&(!preferences.get().automatic||preferences.get().skip===release?.version)&&pane.get()!=='updates'){
      view.set({step:'idle'})
    }else view.set(release?{step:'available',release}:{step:'current'})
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
    case 'unpublished':return t('現在、ダウンロードできる公開版はありません。','No public release is available yet.')
    case 'unavailable':return t('この環境では更新を確認できません。','Updates are unavailable here.')
    case 'config':return t('更新先の設定を確認できません。','The update service is not configured.')
    case 'source':case 'signature':return t('配信元または署名を確認できないため、更新を中止しました。','The source or signature could not be verified. The update was stopped.')
    case 'location':return t('M3WE.app を書き込み可能なフォルダに移し、そこから起動してください。','Move M3WE.app to a writable folder and launch it from there.')
    case 'size':return t('更新ファイルが大きすぎるため、取得を中止しました。','The update is too large to download.')
    case 'package':return t('更新内容または版番号を確認できません。現在のアプリは変更していません。','The app or version could not be verified. Your current app is unchanged.')
    case 'rollback':return t('新しい版を起動できず、元の版も戻せませんでした。手動で再インストールしてください。','The new app failed to launch and the previous version could not be restored. Please reinstall manually.')
    case 'working':return t('再生やファイル操作、計算、設定の編集、AI連携を終了してからお試しください。','Finish playback, file operations and rendering, close settings, and disconnect any AI session first.')
    case 'unsaved':return t('すべての作品で未登録の変更を確認し、保存してから再起動してください。','Review pending changes and save all projects before restarting.')
    case 'running':return t('ほかの M3WE と、M3WE を使用中の After Effects を閉じてください。','Close other copies of M3WE and any After Effects session using M3WE.')
    case 'cancelled':return t('ダウンロードを中止しました。','Download cancelled.')
    case 'settings':return t('作業画面の設定を保存できません。空き容量と書き込み先をご確認ください。','Could not save your workspace. Check free space and write permissions.')
    case 'install':return isMac
      ?t('アプリを更新できません。空き容量と書き込み権限を確認してください。','Could not update the app. Check free space and write permissions.')
      :t('インストーラーを起動できません。現在のバージョンで作業を続けられます。','The installer could not start. You can keep using this version.')
    case 'changed':return t('更新をもう一度ダウンロードしてください。','Download the update again.')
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
    {state.step==='cancelling'?t('中止中…','Cancelling…'):state.step==='ready'?t('再起動して更新','Restart to update'):state.step==='download'?t('更新を取得中…','Downloading…'):t('更新あり','Update available')}　{versionLabel(state.release.version,true)}
  </button>
}
export function UpdatePanel(){
  const {step,release,error,bytes=0,total}=view.use()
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
  return <Dialog title={t('M3WE の更新','M3WE updates')} width={446} close={close}>
    <div className="update-info">
      <strong>M3WE　{versionLabel(version)}</strong>
      <label><input type="checkbox" checked={prefs.automatic} onChange={e=>remember({automatic:e.target.checked})}/>{t('起動時に更新を確認','Check on startup')}</label>
    </div>
    <p className="update-help">{t('自動確認は1日1回まで。インストールするタイミングは自分で選べます。','Automatic checks run at most once a day. You decide when to install.')}</p>
    {isMac&&<p className="update-help">{t('M3WE.app のみ更新します。AEプラグインは別途更新してください。','This updates M3WE.app. Update After Effects plug-ins separately.')}</p>}
    <section className="update-detail" aria-live="polite">
      {step==='checking'&&<strong>{t('更新を確認中…','Checking for updates…')}</strong>}
      {step==='current'&&<strong>{t('最新のバージョンです。','You’re up to date.')}</strong>}
      {release&&<>
        <strong>{t('新しいバージョン','New version')}　{versionLabel(release.version)}</strong>
        {release.notes&&<div className="update-notes" tabIndex={0}>{release.notes}</div>}
        {step==='download'&&<><progress aria-label={t('ダウンロード','Download')} max={total||1} value={total?bytes:undefined}/>
          <span>{(bytes/1048576).toFixed(1)} MB{total?' / '+(total/1048576).toFixed(1)+' MB':''}</span></>}
        {step==='ready'&&<p>{t('署名を確認しました。作品を保存してから、再起動して更新してください。','Signature verified. Save your work, then restart to install.')}</p>}
        {step==='cancelling'&&<p>{t('ダウンロードを中止しています…','Cancelling download…')}</p>}
        {step==='install'&&<p>{isMac?t('更新して再起動しています…','Updating and restarting…'):t('インストーラーを起動中…','Starting the installer…')}</p>}
      </>}
      {error&&<p role="status">{describe(error)}</p>}
    </section>
    <div className="strip update-actions">
      {step==='available'&&release&&<><button onClick={skip}>{t('この版をスキップ','Skip this version')}</button>
        <button onClick={close}>{t('後で','Later')}</button>
        <button className="primary" onClick={()=>void transfer(release)}>{t('ダウンロード','Download')}</button></>}
      {step==='download'&&<button onClick={()=>void cancel()}>{t('ダウンロードを中止','Cancel download')}</button>}
      {step==='ready'&&release&&<><button onClick={close}>{t('後で','Later')}</button>
        <button className="primary" onClick={()=>void apply(release)}>{t('再起動して更新','Restart and update')}</button></>}
      {!release&&!busy(step)&&<button onClick={()=>void check()}>{t('更新を確認','Check for updates')}</button>}
    </div>
  </Dialog>
}
