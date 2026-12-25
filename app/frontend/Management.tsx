import {commandKey} from './platform'
import {useEffect,useState} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {error,pane,t,countLabel,send,textCopy} from './store'
import type {Workspace} from './store'
import {SearchBox,Btn,Switch} from './widgets'
import {Dialog} from './Panel'
import './management.css'

type Row=[number,string,number,number,number]
type Inventory={sources:Row[],targets:string[][]}
type ModelNote={missing:string[],linked:number,name:string,en:string,comment:string,enComment:string,source:string,credit:string,pending:number}
type RecordSet={info:ModelNote|null,public:string,private:string,assets:[string,string][]}
export type Review={missing:string[],available:string[],token:number,from:string,to:string,assigned:number,pending:number,switches:number,released:boolean,tracks:Row[]}
const kind=(n:number)=>[t('ボーン','Bone'),t('モーフ','Morph'),'IK'][n]
const close=()=>pane.set(null)
export function ReviewModel({s,plan:p}:{s:Workspace,plan:Review}){
  const [linkToken,setLinkToken]=useState<number|null>(null)
  const images=linkToken===p.token
  const remaining=p.missing.filter(name=>!images||!p.available.includes(name))
  const decide=(apply:boolean)=>send('confirmModel',{token:p.token,apply,images},s.tab)
  return <Dialog title={t('差し替え内容の確認','Review replacement')} width={440} close={()=>void decide(false)}>
    <strong className="path">{p.from}　→　{p.to}</strong>
    <section>
      <p>{t('引き継ぐキー','Matched keys')}　{p.assigned}</p>
      {!!p.tracks.length&&<>
        <strong>{t('未割り当て','Unassigned')}　{countLabel(p.pending,'キー','key')} / IK {p.switches}</strong>
        <div className="picker">{p.tracks.map(([type,n,count,a,b],i)=>
          <div className="strip" key={i}><span>{kind(type)}</span><span className="text" title={n}>{n}</span>
            <span className="spring"/><span>{a} – {b} F　{count}</span></div>)}</div>
        <p>{t('割り当て先が見つからなかったキーも作品に残ります。「モーション」→「モーションの割り当て」で、後から割り当て先を選べます。','Unmatched keys stay in the project. Choose Motion → Assign motion to assign them later.')}</p>
      </>}
      {!!p.available.length&&<><label className="strip"><input type="checkbox" checked={images} onChange={e=>setLinkToken(e.target.checked?p.token:null)}/>
        {t('元のテクスチャを参照','Link matching textures from original')}　{countLabel(p.available.length,'件','file')}</label>
        <p className="faint">{t('作品には画像の保存場所を記録します。元の画像は移動したり削除したりせずに保管してください。','The project stores the image path. Keep the image file in its current location.')}</p></>}
      {!!remaining.length&&<p className="caution path">{t('見つからないテクスチャ','Missing textures')}　{remaining.length}<br/>{remaining.slice(0,4).join('、')}{remaining.length>4&&'…'}</p>}
      {p.released&&<p className="caution">{t('物理演算の固定が解除されます。','This clears the baked physics for the scene.')}</p>}
      <p>{t('差し替えると、これまでの編集を取り消せなくなります。元の素材ファイルは残ります。','Replacing the asset clears the undo history. The original asset file stays on disk.')}</p>
    </section>
    <div className="strip"><span className="spring"/>
      <button onClick={()=>void decide(false)}>{t('キャンセル','Cancel')}</button>
      <button className="prominent" onClick={()=>void decide(true)}>{t('差し替え','Replace')}</button></div>
  </Dialog>
}

function useData<T>(s:Workspace,op:string){
  const [data,update]=useState<T|null>(null)
  useEffect(()=>{
    let valid=true
    invoke<T>('perform',{tab:s.tab,action:{op}}).then(v=>{if(valid)update(v)},e=>{if(valid)error(e)})
    return ()=>{valid=false}
  },[s.tab,s.actor,s.revision,s.english,op])
  return data
}
export function Assign({s}:{s:Workspace}){
  const data=useData<Inventory>(s,'readAssignment')
  const [selected,choose]=useState(-1),[dest,set]=useState('')
  const [q,search]=useState(''),[r,find]=useState('')
  const actor=s.actors[s.actor]
  const rows=data?.sources??[]
  const from=rows[selected]
  const options=from?data?.targets[from[0]]??[]:[]
  const matches=(s:string,q:string)=>s.toLowerCase().includes(q.trim().toLowerCase())
  async function apply(){
    if(await send('assign',{actor:s.actor,version:s.version,kind:from[0],name:from[1],to:dest},s.tab)){
      choose(-1);set('');search('');find('')
    }
  }
  return <Dialog title={t('モーションの割り当て','Assign motion')} width={480}>
    <strong className="text">{actor?.name}</strong>
    {!rows.length?<p>{t('未割り当てのトラックはありません。','All tracks have been assigned.')}</p>:<>
      <p>{t('モデルに対応する名前がないキーを、同じ種類の空きトラックに移せます。','Move keys with no matching name to an empty track of the same type.')}</p>
      <div className="assignment-cols">
        <section><span>{t('移動元','Source')} · {rows.length}</span>
          <SearchBox label={t('移動元を検索','Filter sources')} value={q} change={v=>{search(v);choose(-1);set('')}}/>
          <div className="picker">{rows.map(([type,name,count,a,b],i)=>!matches(name,q)?null:
            <Btn key={i} active={i===selected} tip={kind(type)+'  '+name+'  '+a+' – '+b+' F'}
              onClick={()=>{choose(i);set('');find('')}}>
              <span className="faint">{kind(type)}</span><span className="text">{name}</span><span className="spring"/>{count}
            </Btn>)}</div></section>
        <section><span>{t('移動先','Destination')} · {options.length}</span>
          <SearchBox label={t('移動先を検索','Filter targets')} value={r} change={v=>{find(v);set('')}}/>
          <div className="picker">{options.filter(x=>matches(x,r)).map(x=><Btn key={x} active={dest===x} onClick={()=>set(x)} tip={x}><span className="text">{x}</span></Btn>)}
            {!from&&<p>{t('移動元を選択','Select a source')}</p>}
            {from&&!options.length&&<p>{t('空きトラックがありません','No empty tracks')}</p>}</div></section>
      </div>
      {from&&<span className="path">{from[1]}　{from[3]} – {from[4]} F　→　{dest||'…'}</span>}
      <div className="strip"><span className="spring"/><button className="prominent" disabled={!from||!dest||!options.includes(dest)} onClick={apply}>{t('割り当て','Assign')}</button></div>
    </>}
  </Dialog>
}

function NoteField({s,slot,content,labels}:{s:Workspace,slot:number,content:string,labels:string[]}){
  const [value,write]=useState(content)
  const apply=()=>send('writeNotes',{actor:s.actor,slot,value,previous:content},s.tab)
  const changed=value!==content
  const add=()=>{
    const unique=new Set(value.split(/\r?\n/))
    const more=Array.from(new Set(labels)).filter(x=>!unique.has(x))
    if(more.length)write((value&&!value.endsWith('\n')?value+'\n':value)+more.join('\n'))
  }
  const label=[t('クレジットの表記','Credit text'),t('シーンの作業メモ','Scene notes'),t('素材のメモ','Asset note')][slot]
  return <section>
    <div className="strip">
      <strong>{label}</strong>
      <span className="spring"/>
      {slot===0&&<Btn disabled={!labels.length} tip={t('素材名だけを末尾に追加','Append asset names only')} onClick={add}>{t('素材名を挿入','Insert names')}</Btn>}
      <Btn tip={t('内容をコピー','Copy text')} disabled={!value} icon="copy" onClick={()=>textCopy(value)}/>
    </div>
    {slot===0&&<p>{t('動画の説明欄やエンドロールに載せる素材名と作者名を入力します。「素材名を挿入」で、このシーンの素材名をまとめて追加できます。','List the assets and creators for the video description or end credits. Insert names adds the asset names from this scene.')}</p>}
    <textarea aria-label={label} placeholder={slot===0?t('例　モデル名（作者名）','Model name by Creator'):undefined} maxLength={32000} className="credit-body" value={value} onChange={e=>write(e.target.value)}
      onKeyDown={e=>{if(commandKey(e)&&e.key==='Enter'&&!e.nativeEvent.isComposing){e.preventDefault();void apply()}}}/>
    <div className="strip">
      {slot===0?<Btn disabled={changed||!value.trim()} tip={changed?t('先に「反映」を押してください。','Click Apply first.'):t('クレジットだけをテキストファイルに保存','Save only the credits to a text file')} onClick={()=>send('saveAsset',{kind:'credits'})}>{t('テキストで保存…','Save as text…')}</Btn>
        :<span className="faint">{t('クレジットには含まれません','Not included in credits')}</span>}
      <span className="spring"/>
      <button disabled={!changed} onClick={()=>write(content)}>{t('取り消す','Revert')}</button>
      <Btn tip={t('作品に反映  Ctrl＋Enter','Apply to project  Ctrl+Enter')} disabled={!changed||value.length>32000} className="prominent" onClick={apply}>{t('反映','Apply')}</Btn>
    </div>
    {slot===0&&changed&&value.trim()&&<p>{t('テキストファイルに保存するには、先に「反映」を押してください。','Click Apply to enable Save as text.')}</p>}
  </section>
}
export function Notes({s,initial}:{s:Workspace,initial:string}){
  const data=useData<RecordSet>(s,'readNotes')
  const [section,select]=useState(initial),[english,lang]=useState(false)
  useEffect(()=>select(initial),[initial])
  useEffect(()=>{
    const show=()=>select('public')
    window.addEventListener('m3we-edit-credits',show)
    return ()=>window.removeEventListener('m3we-edit-credits',show)
  },[])
  const [q,search]=useState(''),[pos,asset]=useState(0)
  const info=data?.info
  const labels=data?.assets.map(row=>row[0])??[]
  const query=q.normalize('NFKC').trim().toLowerCase()
  const results=section==='inventory'?labels.map((name,i)=>({name,i})).filter(({name})=>name.normalize('NFKC').toLowerCase().includes(query)):[]
  const active=info&&(english&&info.en||info.name)
  const objectLabel=s.actors[s.actor]?.accessory?t('アクセサリ','Accessory'):t('モデル','Model')
  const key=s.tab+'-'+s.actor
  return <Dialog title={t('シーン情報','Scene information')} width={450} footer={<button onClick={()=>pane.set(null)}>{t('閉じる','Close')}</button>}>
    <Switch label={t('シーン情報','Scene information')} value={section} options={[[ 'info',objectLabel],['inventory',t('使用素材','Assets')],['public',t('クレジット','Credits')],['notes',t('作業メモ','Notes')]]}
      change={select}/>
    {data&&<>
      {section==='info'&&(!info?<p>{t('モデルを選択してください。','Select a model.')}</p>:<>
        <div className="strip">
          <strong className="text" title={active??''}>{s.actor+1} · {active}</strong><span className="spring"/>
          {!!(info.en||info.enComment)&&<Switch options={[[ 'ja',t('原文','Original')],['en',t('英語欄','English')]]} value={english?'en':'ja'} change={v=>lang(v==='en')}/>}</div>
        <div className="path">{info.source.replace(/^\\\\\?\\/,'')}</div>
        {!!info.linked&&<p>{t('元のテクスチャを参照中','Linked textures')}　{info.linked}</p>}
        {!!info.missing.length&&<details><summary className="caution">{t('見つからないテクスチャ','Missing textures')}　{info.missing.length}</summary>
          <pre className="asset-comment">{info.missing.join('\n')}</pre></details>}
        <pre className="asset-comment">{english?info.enComment:info.comment}</pre>
        <div className="strip">
          {info.pending>0&&<button onClick={()=>pane.set('assign')}>{t('未割り当て','Unassigned')} {info.pending}…</button>}
          <span className="spring"/>
          <button disabled={!!s.dialogue||!!s.library} onClick={()=>{close();void send('changeModel')}}>{t('差し替え…','Replace…')}</button>
        </div>
      </>)}
      {section==='inventory'&&<>
        <SearchBox label={t('素材名で検索','Find asset')} value={q} change={v=>{search(v);asset(-1)}}/>
        <div className="picker inventory">
          {results.map(({name,i})=><Btn key={i} tip={name} active={i===pos} onClick={()=>asset(i)}>
            <span className="faint">{i+1} ·</span><span className="text">{name}</span></Btn>)}
          {!results.length&&<p>{labels.length?t('一致する素材がありません。','No matching assets.'):
            t('このシーンにはまだ素材がありません。','This scene has no assets yet.')}</p>}
        </div>
        {data.assets[pos]&&<pre>{data.assets[pos][1]}</pre>}
      </>}
      {([['public',data.public],['notes',data.private],['info',info?.credit??'']] as const).map(([id,content],slot)=>
        <div key={id} hidden={section!==id||id==='info'&&!info}>
          <NoteField s={s} slot={slot} key={(slot===2?key:s.tab)+content} content={content} labels={labels}/>
        </div>)}
    </>}
  </Dialog>
}
