import {useState} from 'react'
import {pane,send,t,vmdReview} from './store'
import type {Workspace} from './store'
import {Dialog} from './Panel'
import {SearchBox,Btn} from './widgets'
import './management.css'

export type VmdOptions={
  tab:string,actor:number,version:string,name:string,assigned:number,layers:boolean,
  rows:{name:string,kind:string,amount:number,switch:boolean,count:string,detail:string,eligible:boolean}[]
}

export function VmdExport({s}:{s:Workspace}){
  const data=vmdReview.use()
  if(!data)return null
  return <Review s={s} data={data} key={JSON.stringify([data.tab,data.version,data.actor])}/>
}
function Review({s,data}:{s:Workspace,data:VmdOptions}){
  const {rows,actor,tab,version}=data
  const [selected,change]=useState(()=>rows.map(row=>row.eligible))
  const [query,filter]=useState(''),[saving,busy]=useState(false)
  const outdated=s.tab!==tab||s.actor!==actor||s.version!==version
  const find=query.trim().toLowerCase()
  const visible=rows.map((row,i)=>({row,i})).filter(({row})=>row.name.toLowerCase().includes(find))
  const checked=rows.filter((_,i)=>selected[i])
  const total=checked.reduce((n,r)=>r.switch?n:n+r.amount,data.assigned)
  const unavailable=rows.filter(row=>!row.eligible).length
  const allow=visible.filter(({row})=>row.eligible)
  function group(on:boolean){
    const next=[...selected]
    for(const {i} of allow)next[i]=on
    change(next)
  }
  async function save(){
    busy(true)
    try{await send('saveAsset',{kind:'vmd',review:{actor,version,selected}},tab)}
    finally{busy(false)}
  }
  return <Dialog title={t('モーションの書き出し　VMD','Export motion · VMD')} width={478}>
    <strong className="text" title={data.name}>{data.name}</strong>
    <p>{t('モデルに割り当てていないトラックも選んで書き出せます。作品のキーは変更されません。',
      'Choose which unmatched tracks to include. Keys in the project stay unchanged.')}</p>
    <div className="strip">
      <SearchBox label={t('トラックを検索','Find tracks')} placeholder={t('名前で検索','Filter by name')} value={query} change={filter}/>
      <Btn tip={t('表示中のトラックをすべて含める','Include all visible tracks')} disabled={!allow.some(({i})=>!selected[i])} onClick={()=>group(true)}>{find?t('検索結果を選択','Select matches'):t('すべて選択','Select all')}</Btn>
      <Btn tip={t('表示中のトラックを除外する','Exclude all visible tracks')} disabled={!allow.some(({i})=>selected[i])} onClick={()=>group(false)}>{find?t('検索結果を解除','Clear matches'):t('すべて解除','Clear all')}</Btn>
    </div>
    <div className="picker vmd-tracks">
      {visible.map(({row,i})=><label key={i} className={row.eligible?'':'blocked'} title={row.name+'  '+row.detail}>
        <input type="checkbox" disabled={!row.eligible} checked={selected[i]} onChange={()=>change(selected.map((v,k)=>i===k?!v:v))}/>
        <span className="faint">{row.kind}</span><span className="text">{row.name}</span>
        <span>{row.count}</span>
        {row.eligible?<span className="faint">{row.detail}</span>:<small>{row.detail}</small>}
      </label>)}
      {!visible.length&&<p>{t('該当するトラックがありません','No matching tracks')}</p>}
    </div>
    <div className="strip"><span>{t('未割り当て','Unmatched')}　{checked.length} / {rows.length}</span>
      <span className="spring"/><span>{t('元のキー','Source keys')}　{total.toLocaleString()}</span></div>
    {unavailable>0&&<p className="caution">{t('VMD形式で保存できない名前のトラックは、書き出し対象から外しました。','Tracks whose names cannot be stored in VMD were excluded.')} ({unavailable})</p>}
    {data.layers&&<p>{t('クリップ、セリフ、補正を反映した動きをキーに変換して書き出します。','The exported keys include motion from clips, dialogue and corrections.')}</p>}
    {outdated&&<p className="caution">{t('対象の作品かキーが変わりました。VMDの書き出し画面を開き直してください。','The project or its keys changed. Reopen the VMD export dialog.')}</p>}
    <div className="strip"><span className="spring"/>
      <Btn tip={t('書き出さずに閉じる','Close without exporting')} onClick={()=>pane.set(null)}>{t('キャンセル','Cancel')}</Btn>
      <button className="prominent" disabled={saving||!!s.output.active||outdated||(!total&&!data.layers)} onClick={save}>{t('保存先を指定…','Save as…')}</button>
    </div>
  </Dialog>
}
