import {invoke} from '@tauri-apps/api/core'
import {useEffect,useRef,useState} from 'react'
import {Dialog} from './Panel'
import {SpaceLine,type Space} from './SpaceLine'
import {pane,t,type Workspace} from './store'
import './collect.css'

type Selection={parent:string|null,name:string,summary:{models:number,scenes:number,images:number,media:number,missing:number}}
type Status={running?:boolean,cancelled?:boolean,copied:number,total:number,path?:string}
type Command='show'|'choose'|'copy'|'poll'|'stop'|'open'|'space'

export function CollectAssets({s}:{s:Workspace}){
  const [selection,select]=useState<Selection>()
  const [space,setSpace]=useState<Space|null>()
  const [result,report]=useState<Status>()
  const [include,includePending]=useState(false)
  const [error,fail]=useState('')
  const [busy,lock]=useState(false)
  const stop=useRef(false)
  const [stopping,setStopping]=useState(false)
  const {tab}=s
  const request=<T,>(command:Command)=>invoke<T>('perform',{tab,action:{op:'collectAssets',command,include}})
  const close=()=>{
    if(result?.running){stop.current=true;setStopping(true)}
    else if(!busy)pane.set(null)
  }
  function update(data:Selection|Status){
    if('summary' in data){select(data);setSpace(undefined)}
    else report(data)
  }
  useEffect(()=>{
    let live=true
    request<Selection|Status>('show').then(data=>{if(live)update(data)}).catch(e=>{if(live)fail(String(e))})
    return ()=>{live=false}
  },[tab])
  useEffect(()=>{
    if(!selection)return
    let live=true
    let timer:ReturnType<typeof setTimeout>
    async function poll(){
      try{
        const data=await request<{measuring?:boolean,space?:Space}>('space')
        if(!live)return
        if(data.measuring)timer=setTimeout(poll,130)
        else setSpace(data.space??null)
      }catch{if(live)setSpace(null)}
    }
    void poll()
    return ()=>{live=false;clearTimeout(timer)}
  },[selection,tab])
  useEffect(()=>{
    if(!result?.running)return
    let live=true
    const timer=setTimeout(()=>{
      request<Status>(stop.current?'stop':'poll')
        .then(data=>{if(live)report(data)})
        .catch(e=>{if(live){fail(String(e));report(undefined)}})
    },200)
    return ()=>{live=false;clearTimeout(timer)}
  },[result,tab])
  async function perform(command:'choose'|'copy'|'open'){
    if(busy||result?.running)return
    lock(true);fail('');stop.current=false;setStopping(false)
    try{
      const data=await request<Selection|Status>(command)
      if(command==='open')pane.set(null)
      else update(data)
    }catch(e){fail(String(e))}finally{lock(false)}
  }
  const info=selection?.summary
  const running=result?.running
  return <Dialog title={t('素材をまとめて複製','Collect project files')} width={462} close={close} className="collect-assets"
    footer={<>
      <button disabled={busy||(running&&stopping)} onClick={close}>
        {running?t('中止','Stop'):result?.path?t('閉じる','Close'):t('キャンセル','Cancel')}
      </button><span className="spring"/>
      {result?.path?<button className="prominent" disabled={busy} onClick={()=>perform('open')}>{t('複製を開く','Open copy')}</button>:
        !running&&<button className="prominent" disabled={busy||!selection?.parent||space?.short} onClick={()=>perform('copy')}>
          {t('複製','Collect')}
        </button>}
    </>}>
    {result?.path?<div className="collect-detail" role="status">
      <strong>{t('作品を複製しました。','Project copied.')}</strong>
      <span className="collect-path">{result.path}</span>
      <span>{t('別のPCで使うときは、作品フォルダーごと移動してください。','Move the entire project folder to use it on another computer.')}</span>
    </div>:running?<div className="collect-detail" role="status">
      <strong>{stopping?t('中止しています…','Stopping…'):!result.total?t('素材を確認しています…','Checking files…'):
        t('素材を複製しています…','Copying files…')+'　'+result.copied+' / '+result.total}</strong>
      <progress max={result.total||1} value={result.total?result.copied:undefined}/>
    </div>:selection&&info?<div className="collect-detail">
      <strong>{t('使用素材（全'+info.scenes+'シーン）',info.scenes===1?'Assets in 1 scene':'Assets across '+info.scenes+' scenes')}</strong>
      <dl>{[
        [t('モデルとアクセサリ','Models and accessories'),info.models],
        [t('テクスチャ','Textures'),info.images],
        [t('音声・背景・トレース資料','Audio, backgrounds and tracing references'),info.media],
      ].map(([name,n])=><div key={name}><dt>{name}</dt><dd>{n}</dd></div>)}</dl>
      {!!info.missing&&<span className="warn">{t('読み込めていないテクスチャは複製できません。','Unresolved textures cannot be copied.')+' ('+info.missing+')'}</span>}
      {!!s.flags.pending&&<label><input type="checkbox" checked={include} onChange={e=>includePending(e.target.checked)}/>
        {t('未登録の変更を複製先だけでキーに登録','Key pending changes in the copy only')+' ('+s.flags.pending+')'}</label>}
      <section>
        <div className="strip"><strong>{t('保存先','Destination')}</strong><span className="spring"/>
          <button disabled={busy} onClick={()=>perform('choose')}>{t('フォルダーを選択…','Choose folder…')}</button></div>
        <span className="collect-path">{selection.parent||t('保存先を選択してください。','Choose a destination.')}</span>
        <SpaceLine space={space} assets/>
        <span>{t('「'+selection.name+'」フォルダーを新しく作り、作品と素材を複製します。同名のフォルダーがある場合は連番を付けます。',
          'A new “'+selection.name+'” folder will contain the project and its files. If the name is taken, a number is added.')}</span>
      </section>
    </div>:!error&&<span role="status">{t('素材を確認しています…','Checking files…')}</span>}
    {result?.cancelled&&<span role="status">{t('複製を中止しました。','Copy cancelled.')}</span>}
    {error&&<span className="warn" role="alert">{error}</span>}
  </Dialog>
}
