import {useLayoutEffect,useRef,useState} from 'react'
import {send,t} from './store'
import './save.css'

type Row={id:string,name:string,source:string|null,time:number,frame:number|null,auto:boolean,recover:boolean}
export type RecoveryState={startup:boolean,rows:Row[]}

export function Recovery({data}:{data:RecoveryState}){
  const {startup,rows}=data
  const dialog=useRef<HTMLDialogElement>(null)
  const [source,filter]=useState('')
  const [id,select]=useState(rows[0]?.id)
  const [busy,setBusy]=useState(false)
  const group=(r:Row)=>r.source||r.name
  const paths=[...new Set(rows.map(group))]
  const visible=rows.filter(r=>!source||group(r)===source)
  const chosen=visible.find(r=>r.id===id)??visible[0]
  const format=new Intl.DateTimeFormat(document.documentElement.lang||undefined,{dateStyle:'medium',timeStyle:'medium'})
  const act=async(command:string,target?:string)=>{
    if(busy)return
    setBusy(true)
    try{await send('recovery',{command,id:target??null},null)}finally{setBusy(false)}
  }
  useLayoutEffect(()=>{
    const el=dialog.current!
    el.showModal()
    el.querySelector<HTMLButtonElement>('.entry, [data-close]')?.focus()
    return ()=>el.close()
  },[])
  return <dialog ref={dialog} className="save-decision recovery" aria-labelledby="history-title"
    onKeyDown={e=>e.stopPropagation()} onCancel={e=>{e.preventDefault();void act('close')}}>
    <h2 id="history-title">{startup?t('前回の編集を復旧できます','Recover unsaved changes'):t('保存履歴と復旧','Save history and recovery')}</h2>
    {!rows.length?<p>{t('まだ保存履歴がありません。','No saved versions yet.')}</p>:<>
      <p>{t('選んだ時点のコピーを開きます。元の作品はそのまま残ります。','Open a separate copy of the selected version. The original stays unchanged.')}</p>
      {paths.length>1&&<label>{t('作品','Project')}<select value={source} onChange={e=>filter(e.target.value)}>
        <option value="">{t('すべて','All projects')}</option>
        {paths.map(p=><option key={p} value={p}>{p}</option>)}
      </select></label>}
      <div className="save-items">
        {visible.map(r=><button type="button" className="entry" key={r.id} aria-pressed={r.id===chosen?.id}
          title={group(r)} onClick={()=>select(r.id)} onDoubleClick={()=>act('open',r.id)}>
          <strong>{r.name}</strong><b>{r.recover?t('未保存','Unsaved'):r.auto?t('自動保存','Autosave'):t('手動保存','Manual save')}</b>
          <span>{format.format(r.time)}</span><span>{r.frame!=null?r.frame+' F':''}</span>
        </button>)}
      </div>
      {startup&&<p>{t('後から「ファイル」→「保存履歴と復旧」でも開けます。','You can also reopen these versions from File → Save history and recovery.')}</p>}
    </>}
    <div className="save-actions">
      <button data-close disabled={busy} onClick={()=>act(startup?'dismiss':'close')}>{startup?t('後で','Later'):t('閉じる','Close')}</button>
      {chosen&&<button className="prominent" disabled={busy} onClick={()=>act('open',chosen.id)}>{t('コピーを開く','Open copy')}</button>}
    </div>
  </dialog>
}
