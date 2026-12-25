import {composing} from './typing'
import {useEffect,useState} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {Btn,NumberBox,Switch,Menu} from './widgets'
import type {MenuItem,Entry} from './widgets'
import {clock,doc,pane,send,t,countLabel,equal} from './store'
import type {Args,Workspace} from './store'
import {Dialog} from './Panel'

export const timeOp=(kind:string,params:Args={})=>send('time',{command:{kind,...params},revision:doc.get()?.revision})
export const openTime=(tab:string)=>pane.set('time-'+tab)
export const frameNow=()=>Math.floor(clock.get().at)
export const addMarker=(s:Workspace,frame=frameNow())=>{
  if(s.markers[frame])openTime('markers')
  else void timeOp('marker',{frame,name:t('マーカー ','Marker ')+frame})
}
export function rangeItems(s:Workspace,bookmarks=true):MenuItem[]{
  return [
    {label:t('開始を現在位置に','Set in at playhead'),shortcut:'B',run:()=>timeOp('edge',{start:true})},
    {label:t('終了を現在位置に','Set out at playhead'),shortcut:'N',run:()=>timeOp('edge',{start:false})},
    ...(s.project.active?[{label:t('選択キーを再生範囲に設定','Set playback range to selected keys'),disabled:!s.time.span||!!s.dialogue,run:()=>timeOp('selectionRange')}]:[]),
    {label:t('全体を再生範囲に設定','Set playback range to full duration'),run:()=>send('range',{start:0,end:s.end})},
    '',{label:t('再生範囲を管理…','Manage playback ranges…'),icon:'list',run:()=>openTime('bookmarks')},
    ...(bookmarks?s.time.marks:[]).map((m,index)=>({label:m.name+'　'+m.start+' – '+m.end+' F',run:()=>timeOp('recall',{index,repeat:false})}))]
}
export function keyCommands(s:Workspace){
  const empty=!s.time.span||!!s.dialogue
  const one=empty||s.time.span![0]===s.time.span![1]
  return {
    select:{label:t('範囲を指定して選択…','Select by range…'),disabled:!!s.dialogue,run:()=>openTime('select')},
    timing:{label:t('移動・伸縮…','Move or stretch…'),disabled:empty,run:()=>openTime('timing')},
    earlier:{label:t('1フレーム前に移動','Move one frame earlier'),shortcut:'Alt+ArrowLeft',disabled:empty,run:()=>timeOp('nudge',{by:-1})},
    later:{label:t('1フレーム後に移動','Move one frame later'),shortcut:'Alt+ArrowRight',disabled:empty,run:()=>timeOp('nudge',{by:1})},
    duplicate:{label:t('複製','Duplicate'),shortcut:'Ctrl+D',disabled:empty,run:()=>timeOp('duplicate')},
    reverse:{label:t('時間を反転','Reverse time'),disabled:one,run:()=>timeOp('reverse')},
    fit:{label:t('再生範囲に伸縮','Stretch to playback range'),disabled:one,run:()=>timeOp('fit')},
    paste:{label:t('貼り付け先・左右反転…','Paste options or mirror…'),icon:'paste',shortcut:'Ctrl+Alt+V',disabled:!s.flags.paste||!!s.dialogue,run:()=>openTime('paste')},
    columns:{label:t('フレーム列の挿入・削除…','Insert or remove frames…'),disabled:!!s.dialogue,run:()=>openTime('columns')},
  } satisfies Record<string,Entry>
}
export function keyItems(s:Workspace):MenuItem[]{
  const k=keyCommands(s)
  return [k.select,k.timing,k.earlier,k.later,k.duplicate,k.reverse,k.fit,'',k.paste,k.columns]
}
export function playItems(s:Workspace){
  const once=(part:string)=>()=>timeOp('audition',{part})
  return {
    cursor:{label:t('現在位置を再生の起点にする','Start at playhead'),checked:s.time.cursor,run:()=>timeOp('mode',{cursor:!s.time.cursor})},
    follow:{label:t('停止した位置を保持','Stay at stop position'),checked:s.time.follow,run:()=>timeOp('mode',{follow:!s.time.follow})},
    selection:{label:t('選択範囲を再生','Play selection'),shortcut:'Shift+Space',disabled:!s.time.span||!!s.dialogue,run:once('selected')},
    interval:{label:t('補間区間を再生','Play active curve'),disabled:!s.time.active||!!s.dialogue,run:once('interval')},
    curves:{label:t('選択した補間区間を再生','Play selected curves'),disabled:!s.time.curves||!!s.dialogue,run:once('curves')},
  } satisfies Record<string,Entry>
}
export function MarkerMenu({s}:{s:Workspace}){
  const markers=Object.keys(s.markers).map(Number)
  const to=(next:boolean)=>{
    const at=frameNow()
    const f=next?markers.find(n=>n>at)??markers[0]:[...markers].reverse().find(n=>n<at)??markers.at(-1)
    if(f!=null)void timeOp('skip',{frame:f})
  }
  return <Menu icon="marker" tip={t('マーカー  M','Marker  M')} items={[
    {label:s.markers[s.tick.at]?t('マーカーを編集…','Edit marker…'):t('現在位置に追加','Add at playhead'),shortcut:'M',run:()=>addMarker(s)},
    {label:t('名前と位置…','Names and positions…'),run:()=>openTime('markers')},
    '',{label:t('前のマーカーへ','Previous marker'),disabled:!markers.length,run:()=>to(false)},
    {label:t('次のマーカーへ','Next marker'),disabled:!markers.length,run:()=>to(true)},
    ...markers.map(frame=>({label:frame+' F　'+s.markers[frame],run:()=>timeOp('skip',{frame})}))
  ]}/>
}

async function complete(action:Promise<boolean>){
  const original=pane.get()
  if(await action&&pane.get()===original)pane.set(null)
}
function Selection({s}:{s:Workspace}){
  const [start,from]=useState(s.range[0]),[end,to]=useState(s.range[1])
  const [scope,area]=useState('same')
  const active=s.events.active??s.target
  const rows=[...s.rows,...s.events.rows].filter(r=>scope==='all'||scope==='same'&&equal(r.target,active)||scope===r.kind||
    scope==='rows'&&r.selected.length>0)
  const items=rows.map(r=>({target:r.target,frames:r.frames.filter(f=>f>=start&&f<=end)})).filter(r=>r.frames.length)
  return <>
    <select aria-label={t('対象','Tracks')} value={scope} onChange={e=>area(e.target.value)}>
      <option value="same">{s.events.rows.find(r=>equal(r.target,active))?.name??s.title}</option>
      <option value="rows">{t('選択した行','Selected tracks')}</option>
      <option value="all">{t('すべての行','All tracks')}</option>
      <option value="bone">{t('モデルのボーン','Model bones')}</option>
      <option value="morph">{t('モデルのモーフ','Model morphs')}</option>
      <option value="camera">{t('カメラ','Camera')}</option>
      <option value="light">{t('ライト','Light')}</option>
      <option value="wind">{t('風','Wind')}</option>
      <option value="event">{t('制御キー','Control keys')}</option>
      {s.rows.some(r=>r.kind==='accessory')&&<option value="accessory">{t('アクセサリ','Accessory')}</option>}
    </select>
    <div className="strip">
      <Btn tip={t('現在のフレームだけ','Playhead only')} onClick={()=>{from(frameNow());to(frameNow())}}>{t('現在位置','Playhead')}</Btn>
      <button onClick={()=>{from(s.range[0]);to(s.range[1])}}>{t('再生範囲','Range')}</button>
      <button onClick={()=>{from(0);to(s.end)}}>{t('全体','All')}</button>
    </div>
    <Endpoints start={start} end={end} from={from} to={to} max={s.end}/>
    <div className="strip">
      <span>{countLabel(items.length,'行','track')}　{countLabel(items.reduce((n,i)=>n+i.frames.length,0),'キー','key')}</span>
      <span className="spring"/>
      <button onClick={()=>pane.set(null)}>{t('キャンセル','Cancel')}</button>
      <button disabled={!items.length} onClick={()=>complete(send('pick',{items,add:true}))}>{t('追加選択','Add')}</button>
      <button disabled={!items.length} className="prominent" onClick={()=>complete(send('pick',{items,add:false}))}>{t('選択','Select')}</button>
    </div>
  </>
}

function Endpoints({start,end,from,to,max}:{start:number,end:number,from:(f:number)=>void,to:(f:number)=>void,max:number}){
  return <div className="pair">
    <label>{t('開始','In')}<NumberBox label={t('開始','In')} v={start} min={0} max={end} onSet={from}/> F</label>
    <label>{t('終了','Out')}<NumberBox label={t('終了','Out')} v={end} min={start} max={max} onSet={to}/> F</label>
  </div>
}

function Timing({s}:{s:Workspace}){
  const span=s.time.span
  const [first,move]=useState(span?.[0]??0)
  const [length,scale]=useState(span?span[1]-span[0]:0)
  if(!span)return <p>{t('キーを選択してください。','Select one or more keys.')}</p>
  const duration=span[1]-span[0],end=first+length
  return <>
    <p>{t('選択中','Selected')}　{span[0]} – {span[1]} F　／　{duration} F</p>
    <div className="pair">
      <label>{t('移動先','Start')}<NumberBox v={first} label={t('移動先','Destination')} min={0} max={1000000-length} onSet={move}/> F</label>
      <button onClick={()=>move(Math.min(frameNow(),1000000-length))}>{t('現在位置','Playhead')}</button>
    </div>
    {duration>0&&<div className="pair">
      <label>{t('長さ','Duration')}<NumberBox v={length} label={t('両端の間隔','Distance')} min={1} max={1000000-first} onSet={scale}/> F</label>
      <label>{t('倍率','Scale')}<NumberBox v={100*length/duration} label={t('伸縮率','Ratio')} min={.01} precision={2}
        max={(1000000-first)*100/duration} onSet={p=>scale(Math.max(1,Math.round(duration*p/100)))}/> %</label>
    </div>}
    <div className="strip"><span className="accent">{first} – {end} F</span><span className="spring"/>
      <button onClick={()=>pane.set(null)}>{t('キャンセル','Cancel')}</button>
      <button className="prominent" disabled={first===span[0]&&end===span[1]} onClick={()=>complete(duration===length?timeOp('align',{frame:first}):timeOp('stretch',{start:first,end}))}>{duration===length?t('移動','Move'):t('伸縮','Stretch')}</button>
    </div>
  </>
}
function Transfer({s,paste,variant}:{s:Workspace,paste:boolean,variant?:string}){
  const [at,go]=useState(frameNow)
  const [count,size]=useState(1),[insert,change]=useState(!variant?.endsWith('delete'))
  const [scope,choose]=useState(variant?.split('-')[0]??'default'),[method,set]=useState(paste&&variant?variant:'normal')
  const [replace,overwrite]=useState(true)
  const [response,show]=useState<{id:string,text:string,valid:boolean}|null>(null)
  const primary=scope==='default'?null:scope==='primary'
  const command=paste?{kind:'paste',method,at,replace}:{kind:'columns',at,count,insert,primary}
  const key=JSON.stringify([s.v,command])
  useEffect(()=>{
    let stale=false
    const timer=setTimeout(()=>{
      void invoke<{text?:string,tracks:number,removed:number}>('perform',{tab:s.tab,action:{op:'time',revision:s.revision,command:{...command,preview:true,confirm:false}}})
      .then(r=>{
        const text=r.text??r.tracks+t(' 行が移動',r.tracks===1?' track affected':' tracks affected')+(insert?'':'　'+t('削除 ','Remove ')+countLabel(r.removed,'キー','key'))
        if(!stale)show({id:key,valid:true,text})
      }).catch(err=>{if(!stale)show({id:key,valid:false,text:String(err)})})
    },100)
    return ()=>{stale=true;clearTimeout(timer)}
  },[key])
  return <>
    {paste?<><select aria-label={t('貼り付け方法','Paste method')} value={method} onChange={e=>set(e.target.value)}>
      <option value="normal">{t('元のキーに対応する行','Matching tracks')}</option>
      <option value="active">{t('選択した行','Active channel')}</option>
      <option value="mirror">{t('左右を反転して貼り付け','Mirror left and right')}</option>
    </select>
    <label><input type="checkbox" checked={replace} onChange={e=>overwrite(e.target.checked)}/>{t('重なるキーを上書き','Overwrite overlapping keys')}</label></>:
    <>
      <Switch options={[[ 'insert',t('挿入','Insert')],['delete',t('削除','Remove')]]} value={insert?'insert':'delete'} change={v=>change(v==='insert')}/>
      <select aria-label={t('対象','Tracks')} value={scope} onChange={e=>choose(e.target.value)}>
        <option value="default">{s.time.scope}</option>
        <option value="primary">{s.time.stage?t('カメラのみ','Camera only'):t('ボーンのみ','Bones only')}</option>
        <option value="secondary">{s.time.stage?t('ライトのみ','Light only'):t('モーフのみ','Morphs only')}</option>
      </select>
    </>}
    <div className="pair">
      <label>{t('開始','At')}<NumberBox v={at} label={t('開始フレーム','At frame')} onSet={go} min={0} max={paste?1000000:s.end}/> F</label>
      {paste?<button onClick={()=>go(frameNow())}>{t('現在位置','Playhead')}</button>:
        <label>{t('長さ','Duration')}<NumberBox v={count} min={1} max={1000000} label={t('長さ','Duration')} onSet={size}/> F</label>}
    </div>
    <p aria-live="polite" className={response?.valid?'accent':''}>{response?.id===key?response.text:'…'}</p>
    <div className="strip"><span className="spring"/>
      <button onClick={()=>pane.set(null)}>{t('キャンセル','Cancel')}</button>
      <button disabled={!response?.valid||response.id!==key} className={!insert&&!paste?'danger':'prominent'} onClick={async()=>{
        if(await timeOp(command.kind,{...command,preview:false,confirm:true}))pane.set(null)
      }}>{paste?t('貼り付け','Paste'):insert?t('挿入','Insert'):t('削除','Remove')}</button>
    </div>
  </>
}
function Markers({s}:{s:Workspace}){
  const [source,edit]=useState<number|null>(()=>s.markers[frameNow()]?frameNow():null)
  const [name,change]=useState(s.markers[frameNow()]??'')
  const [frame,at]=useState(frameNow)
  const select=(f?:number)=>{edit(f??null);at(f??frameNow());change(f==null?'':s.markers[f])}
  const save=async()=>{if(await timeOp('marker',{source,frame,name:name.trim()||t('マーカー ','Marker ')+frame}))edit(frame)}
  return <>
    <div className="strip"><NumberBox label={t('位置','Frame')} v={frame} min={0} max={s.end} onSet={at}/> F
      <input className="spring" type="text" placeholder={t('マーカー名','Marker name')} aria-label={t('マーカー名','Marker name')} maxLength={80} value={name} onChange={e=>change(e.target.value)}
        onKeyDown={e=>{if(e.key==='Enter'&&!composing(e))void save()}}/></div>
    <div className="strip"><button onClick={()=>select()}>{t('新規','New')}</button>
      <button onClick={()=>at(frameNow())}>{t('現在位置','Playhead')}</button><span className="spring"/>
      <button className="prominent" onClick={save}>{source==null?t('追加','Add'):t('更新','Update')}</button></div>
    <section>{Object.entries(s.markers).map(([key,label])=><div className="strip" key={key}>
      <Btn tip={t('この位置に移動','Seek to marker')} onClick={()=>timeOp('skip',{frame:+key})}>{key} F</Btn>
      <button className="spring" aria-current={source===+key} onClick={()=>select(+key)} title={label}><span className="text">{label}</span></button>
      <Btn tip={t('マーカーを削除','Delete marker')} icon="delete" onClick={async()=>{
        if(await timeOp('marker',{frame:+key,source:+key,name:null})&&source===+key)select()
      }}/>
    </div>)}</section>
  </>
}

function Bookmarks({s}:{s:Workspace}){
  const [name,change]=useState('')
  const [start,end]=s.range
  const initial=start+' – '+end+' F'
  const save=async()=>{if(await timeOp('bookmark',{name:name.trim()||initial}))change('')}
  return <>
    <Endpoints start={start} end={end} from={v=>send('range',{start:v,end})} to={v=>send('range',{start,end:v})} max={s.end}/>
    <div className="strip">
      <input placeholder={initial} className="spring" type="text" value={name} maxLength={80} onChange={e=>change(e.target.value)}
        aria-label={t('区間名','Range name')} onKeyDown={e=>{if(e.key==='Enter'&&!composing(e))void save()}}/>
      <button className="prominent" onClick={save}>{t('範囲を保存','Save range')}</button>
    </div>
    <section>{s.time.marks.map((m,index)=><div className="strip" key={index}>
      <button title={m.name} className="spring" aria-current={m.start===start&&m.end===end} onClick={()=>timeOp('recall',{index,repeat:false})}>
        <span className="text">{m.name}</span><span className="spring"/>{m.name!==(m.start+' – '+m.end+' F')&&<small>{m.start} – {m.end} F</small>}</button>
      <Btn icon="loop" tip={t('この範囲をループに設定','Recall and enable loop')} onClick={()=>timeOp('recall',{index,repeat:true})}/>
      <Btn icon="delete" tip={t('保存した範囲を削除','Remove stored range')} onClick={()=>timeOp('forget',{index})}/>
    </div>)}</section>
  </>
}
export function TimePanel({s,page:code}:{s:Workspace,page:string}){
  const [page,variant]=code.split(':')
  const title:Record<string,string>={select:t('範囲選択','Select keys'),timing:t('移動・伸縮','Move and scale'),paste:t('貼り付け','Paste'),
    columns:t('フレーム列','Frame columns'),bookmarks:t('再生範囲','Playback range'),markers:t('マーカー','Markers')}
  return <Dialog title={title[page]} width={388} footer={(page==='markers'||page==='bookmarks')&&<button onClick={()=>pane.set(null)}>{t('閉じる','Close')}</button>}>
    {page==='select'?<Selection s={s}/>:page==='timing'?<Timing s={s} key={JSON.stringify(s.time.span)}/>:
      page==='paste'||page==='columns'?<Transfer s={s} variant={variant} paste={page==='paste'}/>:page==='markers'?<Markers s={s}/>:<Bookmarks s={s}/>}
  </Dialog>
}
