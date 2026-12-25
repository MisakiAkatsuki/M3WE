import {invoke} from '@tauri-apps/api/core'
import {useEffect,useState} from 'react'
import {Dialog} from './Panel'
import {clock,pane,send,t} from './store'
import type {Target,Workspace} from './store'
import {Btn,SearchBox} from './widgets'

type Sample=string|number|boolean
type Change=[string,Sample,Sample,boolean?]
type Row={target:Exclude<Target,string>,label:string,changes:Change[],replace:boolean}
type Review={frame:number,version:string,rows:Row[]}

const normalize=(v:string)=>v.normalize('NFKC').trim().toLowerCase()
function value(x:Sample,angle=false){
  if(typeof x==='boolean')return x?t('オン','On'):t('オフ','Off')
  return typeof x==='number'?Number(x.toFixed(4))+(angle?'°':''):x
}
function describe([label,a,b,angle]:Change){
  const from=value(a,angle),to=value(b,angle)
  return label+'  '+(from===to?a+' → '+b:from+' → '+to)
}

export function PendingKeys({s}:{s:Workspace}){
  const [data,load]=useState<Review>()
  const [error,fail]=useState('')
  const [query,setQuery]=useState('')
  const [selected,select]=useState(new Set<number>())
  const [saving,busy]=useState(false)
  const [discard,confirmDiscard]=useState(false)
  const {tab}=s,at=clock.use().at
  useEffect(()=>{
    let live=true
    invoke<Review>('perform',{tab,action:{op:'readPending'}})
      .then(result=>{if(live)load(result)})
      .catch(e=>{if(live)fail(String(e))})
    return ()=>{live=false}
  },[tab])
  const stale=!!data&&(data.version!==s.version||data.frame!==Math.floor(at)||data.rows.length!==s.flags.pending)
  const rows=data?.rows??[]
  const needle=normalize(query)
  const visible=rows.map(({target,label,changes,replace},index)=>{
    const actor='Bone'in target?target.Bone[0]:'Face'in target?target.Face[0]:target.Accessory
    const kind='Bone'in target?t('ボーン','Bone'):'Face'in target?t('モーフ','Morph'):t('アクセサリ','Accessory')
    const model=(actor+1)+'. '+s.actors[actor]?.name
    const details=changes.map(describe)
    return {index,actor,kind,model,label,details,replace}
  }).filter(r=>!needle||normalize([r.model,r.label,r.kind,...r.details].join(' ')).includes(needle))
    .sort((a,b)=>a.actor-b.actor)
  const count=selected.size
  const shown=visible.filter(r=>selected.has(r.index)).length
  const locked=saving||stale||!data
  function group(on:boolean){
    const next=new Set(selected)
    for(const {index} of visible)on?next.add(index):next.delete(index)
    select(next)
  }
  function close(){if(!saving)pane.set(null)}
  async function apply(record:boolean,all=false){
    if(!data||locked||(!count&&!all))return
    const {frame,version}=data
    const targets=rows.filter((_,index)=>all||selected.has(index)).map(r=>r.target)
    busy(true)
    try{
      if(await send('reviewPending',{frame,version,targets,record},tab)&&pane.get()==='pending-keys')pane.set(null)
    }finally{busy(false)}
  }
  return <Dialog title={t('未登録の変更','Pending changes')+(data?'　'+data.frame+' F':'')}
    width={530} className="pending-review" close={close} returnFocus=".record-group .record-options:enabled"
    escape={()=>discard?confirmDiscard(false):close()}
    footer={discard?<><strong role="alert">{t('選択した'+count+'件の変更を破棄しますか？','Discard selected changes ('+count+')?')}</strong>
      <span className="spring"/>
      <button disabled={saving} onClick={()=>confirmDiscard(false)}>{t('戻る','Back')}</button>
      <button className="danger" disabled={locked} onClick={()=>apply(false)}>{t('破棄','Discard')}</button></>:<>
      <button disabled={locked||!count} onClick={()=>confirmDiscard(true)}>{t('選択分を破棄…','Discard selected…')}</button>
      <span className="spring"/>
      <button disabled={saving} onClick={close}>{t('キャンセル','Cancel')}</button>
      <button disabled={locked||!rows.length||!!needle} title={t('すべてのモデルとアクセサリの未登録の変更を登録','Record all pending changes on models and accessories')}
        onClick={()=>apply(true,true)}>{t('すべて登録','Key all')} ({rows.length})</button>
      <button className="prominent" disabled={locked||!count}
        onClick={()=>apply(true)}>{t('選択分を登録','Key selected')} ({count})</button></>}>
    {error?<p role="alert">{error}</p>:!data?<p role="status">{t('読み込み中…','Loading…')}</p>:stale?
      <p role="alert">{t('一覧を開いた後にフレームや編集内容が変わりました。一覧を開き直してください。','The frame or edits changed while the list was open. Reopen it to review the latest changes.')}</p>:<>
      <div className="strip" inert={discard||saving}>
        <SearchBox label={t('モデル名・項目名で検索','Find a model or track')} value={query} change={setQuery} onEmptyEscape={close}/>
        <Btn tip={t('表示中の項目をすべて選択','Select all visible changes')} disabled={shown===visible.length}
          onClick={()=>group(true)}>{needle?t('検索結果を選択','Select matches'):t('すべて選択','Select all')}</Btn>
        <Btn tip={t('表示中の項目の選択を解除','Clear visible checks')} disabled={!shown}
          onClick={()=>group(false)}>{needle?t('検索結果を解除','Clear matches'):t('すべて解除','Clear all')}</Btn>
      </div>
      <div className="picker pending-list" inert={discard||saving}>
        {visible.map(({index,actor,model,label,kind,details,replace},i)=><div key={index}>
          {visible[i-1]?.actor!==actor&&<strong className="pending-model">{model}</strong>}
          <label>
            <input type="checkbox" checked={selected.has(index)} onChange={e=>{
              const next=new Set(selected)
              e.target.checked?next.add(index):next.delete(index)
              select(next)
            }}/>
            <span className="pending-kind">{kind}</span>
            <span className="pending-source">{label}</span>
            {replace&&<span className="pending-replace">{t('既存キーを更新','Replaces key')}</span>}
            <span className="pending-fields">{details.length?details.map((d,i)=><span key={i}>{d}</span>):t('値の変更なし','Value unchanged')}</span>
          </label>
        </div>)}
        {!visible.length&&<p className="empty">{t('該当する変更がありません','No matching changes')}</p>}
      </div>
      {shown<count&&<p role="status">{t('検索結果に表示されていない選択済みの項目','Selected items outside these results')}　{count-shown}</p>}
    </>}
  </Dialog>
}
