import {useLayoutEffect,useMemo,useRef,useState} from 'react'
import {send,t} from './store'
import './save.css'

type Row={id:string,name:string,source:string|null,time:number,frame:number|null,auto:boolean,recover:boolean}
export type RecoveryState={startup:boolean,rows:Row[]}

const group=(r:Row)=>r.source||r.name

// Only show as much of the parent path as is needed to tell namesakes apart.
function projectLabels(rows:Row[]){
  const unique=[...new Map(rows.map(r=>[group(r),r])).values()]
  const folders=(r:Row)=>r.source?.split(/[\\/]/).slice(0,-1)??[]
  return new Map(unique.map(row=>{
    const peers=unique.filter(r=>r!==row&&r.name===row.name)
    let folder=''
    if(peers.length){
      const parts=folders(row)
      const others=peers.map(folders)
      for(let n=1;n<=parts.length;n++){
        folder=parts.slice(-n).join('/')
        if(others.every(other=>other.slice(-n).join('/')!==folder))break
      }
      if(!row.source)folder=t('保存先なし','Not saved to disk')
      else if(!folder||others.some(other=>other.join('/')===folder))folder=row.source
    }
    return [group(row),{name:row.name,folder}]
  }))
}

export function Recovery({data}:{data:RecoveryState}){
  const {startup,rows}=data
  const dialog=useRef<HTMLDialogElement>(null)
  const [source,filter]=useState('')
  const [id,select]=useState<string|undefined>(rows[0]?.id)
  const [busy,setBusy]=useState(false)
  const projects=useMemo(()=>projectLabels(rows),[rows])
  const list=useRef<HTMLDivElement>(null)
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
  useLayoutEffect(()=>{
    list.current?.querySelector<HTMLElement>('[aria-selected=true]')?.scrollIntoView({block:'nearest'})
  },[source,chosen?.id])
  },[])
  return <dialog ref={dialog} className="save-decision recovery" aria-labelledby="history-title"
    onKeyDown={e=>e.stopPropagation()} onCancel={e=>{e.preventDefault();void act('close')}}>
    <h2 id="history-title">{startup?t('前回の編集を復旧できます','Recover unsaved changes'):t('保存履歴と復旧','Save history and recovery')}</h2>
    {!rows.length?<p>{t('まだ保存履歴がありません。','No saved versions yet.')}</p>:<>
      <p>{t('選んだ時点の作品を別のタブで開きます。元のファイルはそのまま残ります。','The selected version opens in a separate tab. The original file stays unchanged.')}</p>
      {projects.size>1&&<label>{t('作品','Project')}<select value={source} onChange={e=>{
        filter(e.target.value)
        select(rows.find(r=>!e.target.value||group(r)===e.target.value)?.id)
      }}>
        <option value="">{t('すべて','All projects')}</option>
        {Array.from(projects,([path,{name,folder}])=>
          <option key={path} value={path} title={path}>{name}{folder?'  ·  '+folder:''}</option>)}
      </select></label>}
      <div className="save-items" ref={list} role="listbox" aria-label={t('保存履歴','Saved versions')}
        onKeyDown={e=>{
          if(e.altKey||e.ctrlKey||e.metaKey||e.shiftKey||e.nativeEvent.isComposing||busy||!chosen)return
          const i=visible.indexOf(chosen)
          const n=e.key==='Home'?0:e.key==='End'?visible.length-1:e.key==='ArrowDown'?i+1:e.key==='ArrowUp'?i-1:null
          if(n===null&&e.key!=='Enter')return
          e.preventDefault()
          if(n===null){if(!e.repeat)void act('open',chosen.id)}
          else if(visible[n]){
            select(visible[n].id)
            list.current?.querySelectorAll<HTMLButtonElement>('.entry')[n]?.focus({preventScroll:true})
          }
        }}>
        {visible.map(r=>{
          const folder=projects.get(group(r))?.folder
          return <button type="button" className="entry" key={r.id} role="option"
            aria-selected={r===chosen} tabIndex={r===chosen?0:-1}
            title={group(r)} onClick={()=>select(r.id)} onDoubleClick={()=>act('open',r.id)}>
            <span className="version-title"><strong>{r.name}</strong>{folder&&<span>{folder}</span>}</span>
            <span className="version-kind">{r.recover?t('未保存','Unsaved'):r.auto?t('自動保存','Autosave'):t('手動保存','Manual save')}</span>
            <time dateTime={new Date(r.time).toISOString()}>{format.format(r.time)}</time>
            <span>{r.frame!=null?r.frame+' F':''}</span>
          </button>
        })}
      </div>
      {chosen?.source&&<p className="version-source" title={chosen.source}>{chosen.source}</p>}
      {startup&&<p>{t('この画面を閉じた後も、「ファイル」→「保存履歴と復旧」から開けます。','You can also reopen these versions from File → Save history and recovery.')}</p>}
    </>}
    <div className="save-actions">
      <button data-close disabled={busy} onClick={()=>act(startup?'dismiss':'close')}>{startup?t('後で','Later'):t('閉じる','Close')}</button>
      {chosen&&<button className="prominent" disabled={busy} onClick={()=>act('open',chosen.id)}>{t('コピーを開く','Open copy')}</button>}
    </div>
  </dialog>
}
