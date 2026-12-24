import {useLayoutEffect,useRef,useState} from 'react'
import {t,send} from './store'
import './save.css'

type Row={id:string,name:string,position:number,unsaved:boolean,pending:[number,number,number],frame:number,needsPath:boolean}
export type SaveState={rows:Row[],token:string,closing:boolean,quit:boolean,valid:boolean}
export function SaveDecision({decision:d}:{decision:SaveState}){
  const modal=useRef<HTMLDialogElement>(null)
  const [skip,set]=useState<string[]>([])
  const [busy,wait]=useState(false)
  const multi=d.rows.length>1
  const choose=multi&&d.closing
  const saving=d.rows.filter(row=>!skip.includes(row.id))
  const record=saving.some(r=>r.pending.some(Boolean))
  const none=saving.length===0
  const title=d.closing?(d.quit?t('終了する前に保存しますか？','Save before quitting?'):t('タブを閉じる前に保存しますか？','Save before closing?')):
      t('未登録の変更をキーに登録して保存しますか？','Record pending edits as keys and save?')
  const confirm=record?t('キーに登録して保存','Record keys and save'):
    choose?none?t('すべて保存せず終了','Discard all and quit'):skip.length?t('選択した作品を保存','Save selected'):t('すべて保存','Save all'):
    t('保存','Save')
  const act=async(except:string[]|null)=>{
    if(busy)return
    wait(true)
    await send('saveDecision',{token:d.token,except},null)
    wait(false)
  }
  useLayoutEffect(()=>{
    const dialog=modal.current!
    dialog.showModal()
    dialog.querySelector<HTMLButtonElement>('[data-cancel]')?.focus()
    return ()=>dialog.close()
  },[])
  return <dialog className="save-decision" ref={modal} aria-labelledby="save-title"
    onCancel={e=>{e.preventDefault();void act(null)}}
    onKeyDown={e=>e.stopPropagation()}>
    <h2 id="save-title">{title}</h2>
    {choose&&<p>{t('保存する作品にチェックを入れてください。','Select the projects to save.')}</p>}
    <div className="save-items">{d.rows.map(row=>{
      const checked=!skip.includes(row.id)
      const count=row.pending.reduce((a,b)=>a+b,0)
      return <div className="save-item" key={row.id}>
        <label>{choose&&<input type="checkbox" disabled={busy} checked={checked}
          onChange={()=>set(checked?[...skip,row.id]:skip.filter(id=>id!==row.id))}/>}
          <b>{multi?row.position+'. ':''}{row.name}</b>
        </label>
        {!!count&&<span>{row.frame} F　{row.pending.map((v,i)=>v?
          [t('ボーン','Bones'),t('モーフ','Morphs'),t('アクセサリ','Accessories')][i]+' '+v:'').filter(Boolean).join(' · ')}</span>}
        {checked&&!!count&&<span>{t('この変更をキーに登録します。','These changes will be recorded as keys.')}</span>}
        {checked&&row.unsaved&&!!count&&<span>{t('ほかの未保存の変更も一緒に保存します。','Other unsaved changes will be saved too.')}</span>}
        {checked&&row.needsPath&&<span>{t('次にファイル名を指定します。','You will be asked for a file name.')}</span>}
        {!checked&&<span className="warn">{t('保存せずに閉じます。','Changes will be discarded.')}</span>}
      </div>
    })}</div>
    {!d.valid&&<p className="warn">{t('作品が更新されました。キャンセルして変更内容を確認してください。','The project changed. Cancel and review your edits.')}</p>}
    <div className="save-actions">
      <button data-cancel disabled={busy} onClick={()=>act(null)}>{t('キャンセル','Cancel')}</button>
      <span className="spring"/>
      {d.closing&&!multi&&<button className="danger" disabled={!d.valid||busy} onClick={()=>act(d.rows.map(r=>r.id))}>{t('保存せず閉じる','Discard and close')}</button>}
      <button className={none?'danger':'prominent'} disabled={!d.valid||busy} onClick={()=>act(skip)}>{confirm}</button>
    </div>
  </dialog>
}
