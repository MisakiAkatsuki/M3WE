import {useEffect,useLayoutEffect,useRef,useState} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {send,t} from './store'
import {Btn,Icon} from './widgets'
import './model-add.css'

export type Candidates={
  id:number,token:number,index:number,project:string|null,files:string[],
  ready:boolean,done:number|null,failed:boolean,solo:boolean,blocked:string|null
}
type Card={
  image?:string,name?:string,thumbs?:(string|null)[],bones?:number,morphs?:number,
  vertices?:number,comment?:string,notice?:string,warning?:string,error?:string,
  done?:number|null,total?:number
}

export function ModelAdd({data,tab}:{data:Candidates,tab:string}){
  const el=useRef<HTMLDialogElement>(null)
  const [solo,setSolo]=useState(true)
  const [response,receive]=useState<{token:number,card:Card}>()
  const [pending,wait]=useState(false)
  const {token,ready,files,index}=data
  const card=response?.token===token?response.card:undefined
  const file=files[index]
  const title=t('モデルを追加','Add model')
  useLayoutEffect(()=>{
    const dialog=el.current!
    dialog.showModal()
    dialog.focus()
    return ()=>dialog.close()
  },[])
  useEffect(()=>{
    if(!ready)return
    let active=true
    invoke<Card>('perform',{tab,action:{op:'modelCard',token},basis:null}).then(
      card=>{if(active)receive({token,card})},
      e=>{if(active)receive({token,card:{error:String(e)}})})
    return ()=>{active=false}
  },[tab,token,ready,data.done,data.failed])
  const canAdd=!!card&&!card.error&&!data.blocked&&!pending
  const loading=!card?.error&&!card?.warning&&(card?.done==null||card.done!==card.total)
  const phase=card?.done===card?.total?'complete':card?.done?'textures':'geometry'
  const stage=!card?t('モデルを読み込み中…','Loading model…'):
    card.done==null?t('形状を描画中…','Drawing geometry…'):t('テクスチャ','Textures')
  async function finish(apply:boolean){
    if(pending||apply&&!canAdd)return
    wait(true)
    await send('addModel',{token,apply,solo:data.solo&&solo},tab)
    wait(false)
  }
  async function choose(index?:number){
    if(pending)return
    wait(true)
    await send('modelChoice',{token,index},tab)
    wait(false)
  }
  function focus(i:number){
    const button=el.current?.querySelectorAll<HTMLButtonElement>('.candidate')[i]
    if(button){button.focus();void choose(i)}
  }
  return <dialog ref={el} className="model-add" role="dialog" aria-label={title} tabIndex={-1}
    onCancel={e=>{e.preventDefault();void finish(false)}}
    onKeyDown={e=>{
      if(e.nativeEvent.isComposing||e.repeat)return
      if(e.key==='Enter'&&(!(e.target instanceof HTMLButtonElement)||e.target.matches('.candidate'))){
        e.preventDefault();void finish(true)
      }
      if(e.target instanceof HTMLElement&&e.target.closest('.candidate')){
        if(e.key==='ArrowDown'){e.preventDefault();focus(index+1)}
        if(e.key==='ArrowUp'){e.preventDefault();focus(index-1)}
      }
    }}>
    <div className="workflow-title">
      <Icon name="model"/><strong>{title}</strong><span className="text">{t('追加先','Destination')}　{data.project}</span>
      <span className="spring"/><Btn icon="close" disabled={pending} tip={t('閉じる　Esc','Close  Esc')} onClick={()=>finish(false)}/>
    </div>
    <div className="model-add-main">
      <section className="model-files">
        <div className="model-files-head"><Icon name="open"/><b>{t('モデルファイル','Model files')}</b><span className="spring"/>PMX / PMD</div>
        <div className="model-files-list" role="group" aria-label={t('追加するモデル','Choose a model')}>
          {files.map((name,i)=>{
            const thumbnail=card?.thumbs?.[i]
            return <button key={i+name} className="candidate" title={name} aria-pressed={i===index} onClick={()=>{if(i!==index)void choose(i)}}>
              <span className="model-thumb">{thumbnail?<img alt="" src={thumbnail}/>:<Icon name="model" size={23}/>}</span>
              <span className="model-filename"><strong className="text">{name.replace(/\.(pmx|pmd)$/i,'')}</strong>
                <span>{name.split('.').at(-1)?.toUpperCase()} {t('モデル','model')}</span></span>
              {i===index&&<Icon name="check"/>}
            </button>
          })}
        </div>
        <Btn icon="open" tip={t('別のPMX・PMDファイルを選択','Choose other PMX or PMD files')} disabled={pending}
          onClick={()=>choose()}>{t('ファイルを選択…','Choose files…')}</Btn>
      </section>
      <section className="model-overview">
        <div className="model-preview" aria-busy={loading}>
          {card?.image?<img alt={card.name||file} src={card.image} data-phase={phase}/>:
            loading?<span>{stage}</span>:
            <span className="model-error">{card?.error||t('プレビューを表示できません','Preview unavailable')} {card?.warning}</span>}
        </div>
        <div className="model-info-head">
          <strong className="text" title={card?.name}>{card?.name||file}</strong><span className="spring"/>
          {loading?<div className="model-load" role="status">
            {card?.done!=null&&<span>{stage}　{card.done} / {card.total}</span>}
            <progress aria-label={stage} value={card?.done??undefined} max={card?.total||undefined}/>
          </div>:<span className="text" title={file}>{file}</span>}
        </div>
        <div className="model-comment" tabIndex={0} key={token}>
          {card?.image&&card.warning&&<div role="alert">{card.warning}</div>}
          {card?.notice&&<div role="alert">{card.notice}</div>}
          <b>{t('モデルのコメント','Model comments')}</b>
          <p>{card?.comment||(card&&!card.error?t('コメントはありません','No comments'):'')}</p>
        </div>
      </section>
    </div>
    <div className="model-add-actions">
      {data.blocked?<span className="danger" role="alert">{data.blocked}</span>:data.solo?
        <label title={t('操作ビューだけでモデルを単独表示します。書き出す映像には影響しません。','This isolates the model in the work view. Exports are unchanged.')}>
          <input type="checkbox" checked={solo} onChange={e=>setSolo(e.target.checked)}/>{t('追加したモデルを単独で表示','Show the new model alone in the work view')}
        </label>:card&&!card.error&&<span className="text">{t('ボーン','Bones')}　{card.bones}　　 {t('モーフ','Morphs')}　{card.morphs}</span>}
      <span className="spring"/>
      <Btn tip={t('キャンセル　Esc','Cancel  Esc')} disabled={pending} onClick={()=>finish(false)}>{t('キャンセル','Cancel')}</Btn>
      <Btn tip={t('この作品に追加　Enter','Add to this project  Enter')} disabled={!canAdd} icon="plus" className="workflow-primary" onClick={()=>finish(true)}>{t('追加','Add')}</Btn>
    </div>
  </dialog>
}
