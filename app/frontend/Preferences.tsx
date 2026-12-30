import {useEffect,useState} from 'react'
import {getVersion} from '@tauri-apps/api/app'
import {Dialog} from './Panel'
import {PreferencesArt} from './PreferencesArt'
import {automaticUpdates,setAutomaticUpdates} from './Updates'
import {clock,pane,previewLabel,previewRates,send,t} from './store'
import type {Workspace} from './store'
import {versionLabel} from './version'
import './preferences.css'

type Prefs=Workspace['prefs']
type Thumbnail=Prefs['thumbnail']
type CoverAction='keep'|'pin'|'clear'
type Page='general'|'look'|'input'|'preview'|'save'|'update'

function draft(p:Prefs){
  const {thumbnail,projectFolders,recoverySeconds,language,reopenLast,startupMaximized,
    theme,largeText,scrollMode,trackpad,mmdKeys,defaultPreviewHz,overscan}=p
  return {thumbnail,projectFolders,recoverySeconds,language,reopenLast,startupMaximized,
    theme,largeText,scrollMode,trackpad,mmdKeys,defaultPreviewHz,overscan}
}

function Switch({label,on,change,main=false}:{label:string,on:boolean,change:(on:boolean)=>void,main?:boolean}){
  return <label className={main?'pref-main':'pref-row'}><span>{label}</span>
    <input type="checkbox" role="switch" checked={on} onChange={e=>change(e.target.checked)}/>
  </label>
}

function Select<T extends string|number>({label,value,choices,change}:{
  label:string,value:T,choices:[T,string][],change:(value:T)=>void
}){
  return <label className="pref-row"><span>{label}</span>
    <select value={value} onChange={e=>change(choices[e.target.selectedIndex][0])}>
      {choices.map(([id,name])=><option key={id} value={id}>{name}</option>)}
    </select>
  </label>
}

function Glyph({id}:{id:string}){
  return <svg className="pref-glyph" viewBox="0 0 24 24" aria-hidden="true"><use href={'#prefs-'+id}/></svg>
}

function CoverControls({s,action,change}:{s:Workspace,action:CoverAction,change:(a:CoverAction)=>void}){
  const {at,playing}=clock.use()
  const project=s.project
  const pin=action==='pin'?{scene:project.active,frame:at}:action==='clear'?null:project.cover
  const source=pin?.scene?project.scenes.find(scene=>scene.id===pin.scene)?.name:project.name
  const caption=pin?source+' · '+pin.frame+' F':t('未指定','Not set')
  return <div className="pref-cover">
    <span className="text" title={caption} aria-live="polite">{caption}</span>
    <button type="button" disabled={playing||pin?.scene===project.active&&pin.frame===at}
      onClick={()=>change('pin')}>{t('現在のフレームを指定','Use current frame')}</button>
    <button type="button" disabled={!pin} onClick={()=>change('clear')}>{t('解除','Clear')}</button>
  </div>
}

function Thumbnails({s,value,change,action,cover}:{s:Workspace,value:Thumbnail,change:(v:Thumbnail)=>void,
  action:CoverAction,cover:(a:CoverAction)=>void}){
  const modes:[Thumbnail['mode'],string,string,string][]=[
    ['current','auto',t('保存時のフレーム','Current frame'),
      t('手動で保存するたびに、表示中のフレームに更新します。','Each manual save uses the frame currently on screen.')],
    ['cover','chosen',t('代表フレーム','Cover frame'),
      t('作品ごとに指定した場面を使います。未指定の場合は保存時のフレームを使います。','Use the cover frame chosen for this project. If none is set, use the current frame on save.')],
    ['scenes','grid',t('シーン一覧','Scene grid'),
      t('先頭から最大4シーンの代表フレームを、1枚の画像にまとめます。','Combine up to four scenes in one image, in scene list order.')]
  ]
  return <>
    <Switch main label={t('作品ファイルにサムネイルを保存する','Save a thumbnail in the project file')}
      on={value.enabled} change={enabled=>change({...value,enabled})}/>
    <p>{t('エクスプローラーやFinderで、作品を開かずに内容を確認できます。','See what’s in a project in File Explorer or Finder without opening it.')}</p>
    <div className="pref-examples">
      {value.enabled?<><div className="pref-choices" role="radiogroup" aria-label={t('サムネイルの種類','Thumbnail type')} aria-describedby="thumbnail-help">
        {modes.map(([mode,id,label])=><label key={mode} className="pref-choice">
          <svg className="pref-picture" viewBox="0 0 640 360" aria-hidden="true"><use href={'#prefs-'+id}/></svg>
          <span><input name="thumbnail" type="radio" checked={value.mode===mode} value={mode}
            onChange={()=>change({...value,mode})}/>{label}</span>
        </label>)}
      </div>
      <p id="thumbnail-help" className="pref-help" aria-live="polite"><Glyph id="info"/>{modes.find(([id])=>value.mode===id)?.[3]}</p>
      {value.mode==='cover'&&<CoverControls s={s} action={action} change={cover}/>}</>:
      <div className="pref-none"><span aria-hidden="true"/><div>
        <strong>{t('サムネイルなし','No thumbnail')}</strong>
        <p>{t('次の手動保存から画像を含めません。','Manual saves will no longer include an image.')}<br/>
          {t('保存済みの作品は上書きするまで変わりません。','Existing files keep their thumbnail until you save them again.')}</p>
      </div></div>}
    </div>
  </>
}

function Theme({value,change}:{value:number,change:(n:number)=>void}){
  const options:[number,string][]=[[0,t('OSに合わせる','System')],[2,t('ライト','Light')],[1,t('ダーク','Dark')]]
  const title=t('配色','Theme')
  return <><h3>{title}</h3><div className="pref-choices pref-themes" role="radiogroup" aria-label={title}>
    {options.map(([mode,label])=><label key={mode} className="pref-choice">
      <i className={'pref-theme theme-'+mode} aria-hidden="true"/>
      <span><input name="theme" type="radio" checked={value===mode} value={mode} onChange={()=>change(mode)}/>{label}</span>
    </label>)}
  </div></>
}

export function Preferences({s}:{s:Workspace}){
  const [page,select]=useState<Page>('save')
  const [p,set]=useState(()=>draft(s.prefs))
  const [automatic,setAutomatic]=useState(automaticUpdates)
  const [action,cover]=useState<CoverAction>('keep')
  const [saving,busy]=useState(false)
  const [version,showVersion]=useState('…')
  useEffect(()=>{void getVersion().then(v=>showVersion(versionLabel(v))).catch(()=>showVersion('—'))},[])
  const pages:[Page,string][]=[
    ['general',t('一般','General')],['look',t('外観','Appearance')],['input',t('操作','Controls')],
    ['preview',t('プレビュー','Preview')],['save',t('ファイルと保存','Files & Saving')],['update',t('アップデート','Updates')]
  ]
  const title=t('環境設定','Preferences')
  const patch=(v:Partial<typeof p>)=>set(old=>({...old,...v}))
  function close(){if(!saving)pane.set(null)}
  async function save(){
    if(saving)return
    busy(true)
    const coverAction=p.thumbnail.enabled&&p.thumbnail.mode==='cover'?action:'keep'
    try{
      if(await send('preferences',{settings:{...p,coverAction}},s.tab)){
        if(automatic!==automaticUpdates())setAutomaticUpdates(automatic)
        if(pane.get()==='preferences')pane.set(null)
      }
    }finally{busy(false)}
  }
  const pad=p.trackpad
  return <Dialog title={title} width={780} className="preferences" close={close}
    footer={<><button disabled={saving} onClick={close}>{t('キャンセル','Cancel')}</button>
      <button disabled={saving} className="prominent" onClick={save}>OK</button></>}>
    <PreferencesArt/>
    <nav role="tablist" aria-label={title} aria-orientation="vertical" onKeyDown={e=>{
      if(e.altKey||e.metaKey||e.shiftKey||e.ctrlKey||e.nativeEvent.isComposing)return
      const i=pages.findIndex(([id])=>page===id),n=pages.length
      const to=e.key==='ArrowUp'?(i+n-1)%n:e.key==='ArrowDown'?(i+1)%n:e.key==='Home'?0:e.key==='End'?n-1:-1
      if(to<0)return
      e.preventDefault()
      select(pages[to][0])
      e.currentTarget.querySelectorAll<HTMLButtonElement>('button')[to].focus()
    }}>
      {pages.map(([id,label])=><button id={'pref-'+id} key={id} aria-selected={page===id}
        tabIndex={page===id?0:-1} data-dialog-default={page===id?'':undefined} role="tab" aria-controls="pref-panel"
        onClick={()=>select(id)}><Glyph id={id}/>{label}</button>)}
    </nav>
    <div className="pref-fields" key={page} id="pref-panel" role="tabpanel" aria-labelledby={'pref-'+page}>
      <h2>{pages.find(([id])=>page===id)?.[1]}</h2>
      {page==='save'&&<>
        <Thumbnails s={s} value={p.thumbnail} change={thumbnail=>patch({thumbnail})} action={action} cover={cover}/>
        <Switch label={t('ファイル選択時に作品のフォルダーを優先','Start in the project folder when choosing files')}
          on={p.projectFolders} change={projectFolders=>patch({projectFolders})}/>
        <Select label={t('復旧用の自動保存','Save recovery data')} value={p.recoverySeconds}
          choices={[30,60,180,300,600,900].map(n=>[n,n===30?t('30秒ごと','Every 30 sec'):t(n/60+'分ごと','Every '+n/60+' min')])}
          change={recoverySeconds=>patch({recoverySeconds})}/>
      </>}
      {page==='general'&&<>
        <Select label={t('表示言語','Language')} value={p.language} change={language=>patch({language})}
          choices={[['system',t('OSに合わせる','System')],['japanese','日本語'],['english','English']]}/>
        <Select label={t('起動時の動作','On startup')} value={Number(p.reopenLast)} change={v=>patch({reopenLast:!!v})}
          choices={[[0,t('新規シーンを開く','Open a new scene')],[1,t('前回の作品を開く','Open last project')]]}/>
        <Switch label={t('起動時にウィンドウを最大化','Maximize the window on startup')}
          on={p.startupMaximized??s.prefs.maximize} change={startupMaximized=>patch({startupMaximized})}/>
      </>}
      {page==='look'&&<>
        <Theme value={p.theme} change={theme=>patch({theme})}/>
        <Select label={t('文字サイズ','Text size')} value={Number(p.largeText)} change={v=>patch({largeText:!!v})}
          choices={[[0,t('標準','Normal')],[1,t('大きめ','Large')]]}/>
      </>}
      {page==='input'&&<>
        <h3>{t('トラックパッド','Trackpad')}</h3>
        <Select label={t('2本指の操作','Two-finger gesture')} value={p.scrollMode==='auto'?pad.twoFinger:p.scrollMode}
          choices={[['pan',t('平行移動','Pan')],['orbit',t('回転','Orbit')],['zoom',t('拡大・縮小','Zoom')]]}
          change={twoFinger=>patch({scrollMode:'auto',trackpad:{...pad,twoFinger}})}/>
        <Switch label={t('ピンチで拡大・縮小','Pinch to zoom')} on={pad.pinch} change={pinch=>patch({trackpad:{...pad,pinch}})}/>
        <Switch label={t('ズームの方向を反転','Reverse zoom direction')} on={pad.reverseZoom} change={reverseZoom=>patch({trackpad:{...pad,reverseZoom}})}/>
        <h3>{t('キーボード','Keyboard')}</h3>
        <Switch label={t('MMDに合わせたキー設定を使う','Use MMD key bindings')} on={p.mmdKeys} change={mmdKeys=>patch({mmdKeys})}/>
      </>}
      {page==='preview'&&<>
        <Select label={t('新規作品のプレビューフレームレート','Preview frame rate for new projects')} value={p.defaultPreviewHz}
          choices={previewRates.map(hz=>[hz,previewLabel(hz)])} change={defaultPreviewHz=>patch({defaultPreviewHz})}/>
        <Switch label={t('出力カメラの枠外も表示する','Show the area outside the camera frame')} on={p.overscan} change={overscan=>patch({overscan})}/>
        <p>{t('保存済みの作品は、作品ごとの設定を使います。動画のフレームレートは「レンダリング」で設定できます。','Saved projects keep their own rate. Set the frame rate for exported videos in Render.')}</p>
      </>}
      {page==='update'&&<>
        <div className="pref-row"><span>{t('現在のバージョン','Current version')}</span><strong>{version}</strong></div>
        <Switch label={t('起動時に更新を確認','Check for updates on startup')} on={automatic} change={setAutomatic}/>
        <p>{t('前回の確認から24時間以上経っている場合に、自動で確認します。','Automatic checks run when at least 24 hours have passed since the last check.')}</p>
      </>}
    </div>
  </Dialog>
}
