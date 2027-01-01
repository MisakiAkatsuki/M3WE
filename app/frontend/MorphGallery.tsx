import {useEffect,useMemo,useRef,useState} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {Dialog} from './Panel'
import {Btn,SearchBox,Switch} from './widgets'
import {doc,equal,navigate,pane,send,t} from './store'
import type {Workspace} from './store'
import {objectPanel} from './Objects'
import {easeOpen} from './Curves'
import {physicsSection} from './Physics'
import './morph-gallery.css'

const pageSize=12
type Morph={name:string,label:string,group:number,target:{Face:[number,string]}}
type Request={name:string,lens:string,neutral:boolean}

function morphs(s:Workspace):Morph[]{
  return s.treeRows.flatMap(row=>{
    const target=row.target
    if(typeof target!=='object'||!('Face' in target)||target.Face[0]!==s.actor)return []
    return [{name:target.Face[1],label:row.name,group:row.group,target}]
  })
}

const normalize=(value:string)=>value.normalize('NFKC').toLocaleLowerCase()
const close=()=>pane.set(null)

// Only request the visible page. A page change can cancel the queue between
// any two thumbnails; the native worker reuses one mesh for the whole dialog.
function useImages(s:Workspace,requests:Request[]){
  const [owner]=useState(()=>({tab:s.tab,version:s.version,actor:s.actor,session:crypto.randomUUID()}))
  const cache=useRef(new Map<string,string|null>())
  const pending=useRef(Promise.resolve())
  const [,redraw]=useState(0)
  const [retry,again]=useState(0)
  const key=JSON.stringify(requests)
  useEffect(()=>{
    const images=cache.current
    let cancelled=false
    pending.current=pending.current.then(async()=>{
      for(const sample of requests){
        if(cancelled)break
        const id=JSON.stringify(sample)
        if(images.has(id)){
          const url=images.get(id)!
          images.delete(id);images.set(id,url)
          continue
        }
        const url=await invoke<string>('morph_image',{owner,sample}).catch(()=>null)
        if(cancelled)break
        images.set(id,url)
        if(images.size>64)images.delete(images.keys().next().value!)
        redraw(n=>n+1)
      }
    })
    return ()=>{cancelled=true}
  },[owner,key,retry])
  useEffect(()=>()=>{void invoke('morph_image',{owner,sample:null}).catch(()=>{})},[owner])
  const image=(r:Request)=>cache.current.get(JSON.stringify(r))
  return {image,retry:requests.some(r=>image(r)===null)?()=>{
    for(const r of requests)if(image(r)===null)cache.current.delete(JSON.stringify(r))
    again(n=>n+1)
  }:null}
}

export function MorphGallery({s}:{s:Workspace}){
  const [origin]=useState(()=>[s.tab,s.actor,s.version] as const)
  const current=origin[0]===s.tab&&origin[1]===s.actor&&origin[2]===s.version&&s.project.active!==0
  useEffect(()=>{if(!current)close()},[current])
  const all=useMemo(()=>morphs(s),[s.treeRows,s.actor])
  const start=Math.max(0,all.findIndex(m=>equal(m.target,s.target)))
  const [page,setPage]=useState(()=>Math.floor(start/pageSize))
  const [picked,pick]=useState(all[start]?.name)
  const [group,filter]=useState('all')
  const [lens,frame]=useState('auto')
  const [query,search]=useState('')
  const [neutral,compare]=useState(false)
  const [busy,setBusy]=useState(false)
  const needle=normalize(query.trim())
  const matches=all.filter(m=>(group==='all'||(group==='other'?![1,2,3].includes(m.group):String(m.group)===group))
    &&(!needle||normalize(m.name).includes(needle)||normalize(m.label).includes(needle)))
  const tiles=matches.slice(page*pageSize,(page+1)*pageSize)
  const active=tiles.find(m=>m.name===picked)??tiles[0]
  const sample=(m:Morph,before=false)=>({name:m.name,lens,neutral:before})
  const requests=active?[sample(active,neutral),...tiles.filter(m=>neutral||m!==active).map(m=>sample(m))]:[]
  const {image,retry}=useImages(s,current?requests:[])
  const picture=(m:Morph,before=false)=>{
    const src=image(sample(m,before))
    return src?<img alt="" draggable={false} src={src}/>:<span className="faint">{src===null?t('画像なし','Unavailable'):'…'}</span>
  }
  const choose=async(m:Morph)=>{
    if(!current||busy||!m)return
    setBusy(true)
    const same=()=>{const d=doc.get();return d?.tab===s.tab&&d.actor===s.actor&&d.version===s.version}
    try{
      if(!same())return
      if(s.display.index&&!await send('displayFrame',{index:0,actor:s.actor,select:false},s.tab))return
      if(!same()||!await send('choose',{target:m.target},s.tab))return
      if(doc.get()?.tab!==s.tab||pane.get()!=='morph-gallery')return
      objectPanel.set(false);easeOpen.set(false);physicsSection.set(null)
      close();navigate('morphs')
    }finally{setBusy(false)}
  }
  const move=(page:number)=>{setPage(page);compare(false)}
  const pages=Math.max(1,Math.ceil(matches.length/pageSize))
  return <Dialog title={t('モーフのサムネイル','Morph thumbnails')+'　'+(s.actors[s.actor]?.name??'')}
    width={864} className="morph-gallery" close={close}
    footer={<>
      {retry&&<button onClick={retry}>{t('画像を再読み込み','Retry images')}</button>}
      <span className="spring"/>
      <button onClick={close}>{t('キャンセル','Cancel')}</button>
      <button className="prominent" disabled={!active||!current||busy} onClick={()=>choose(active)}>{t('モーフを選択','Select morph')}</button>
    </>}>
    <div className="strip">
      <SearchBox label={t('モーフを検索','Find a morph')} value={query} change={v=>{search(v);move(0)}}
        onEmptyEscape={close} onEnter={active?()=>choose(active):undefined}/>
      <Switch label={t('種類','Category')} options={[[ 'all',t('すべて','All')],['1',t('眉','Brows')],['2',t('目','Eyes')],['3',t('口','Mouth')],['other',t('その他','Other')]]}
        value={group} change={g=>{filter(g);move(0)}}/>
      <label>{t('表示','View')}
        <select value={lens} onChange={e=>{frame(e.target.value);compare(false)}}>
          <option value="auto">{t('自動','Auto')}</option>
          <option value="face">{t('顔','Face')}</option>
          <option value="whole">{t('全体','Whole model')}</option>
          <option value="view">{t('現在の視点','Current camera')}</option>
        </select>
      </label>
    </div>
    <div className="morph-layout">
      <div className="morph-cards">
        <div className="morph-grid" role="group" aria-label={t('モーフ一覧','Morphs')}>
          {tiles.map(m=><button key={m.name} title={m.label} aria-pressed={m===active}
            onClick={()=>{pick(m.name);compare(false)}} onDoubleClick={()=>choose(m)}>
            <span className="morph-picture">{picture(m)}</span>
            <span className="text">{m.label}</span>
          </button>)}
          {!active&&<p className="empty" role="status">{t('該当するモーフなし','No matching morphs')}</p>}
        </div>
        <div className="morph-pages">
          <span className="faint">{t(matches.length+'件',matches.length+' morphs')}</span>
          <span className="spring"/>
          <Btn icon="left" disabled={!page} tip={t('前のページ','Previous page')} onClick={()=>move(page-1)}/>
          <span aria-live="polite">{page+1} / {pages}</span>
          <Btn icon="right" disabled={page+1>=pages} tip={t('次のページ','Next page')} onClick={()=>move(page+1)}/>
        </div>
      </div>
      {active&&<div className="morph-detail">
        <span className="morph-picture">{picture(active,neutral)}</span>
        <strong title={active.label} className="text">{active.label}</strong>
        <Switch label={t('変化を比較','Compare morph')} value={neutral?'before':'after'}
          change={v=>compare(v==='before')} options={[[ 'before',t('変化前','Original')],['after',t('強さ 100%','Strength 100%')]]}/>
      </div>}
    </div>
  </Dialog>
}
