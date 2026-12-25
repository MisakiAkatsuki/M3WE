import {composing} from './typing'
import {useEffect,useState,useMemo,useRef} from 'react'
import {Grip} from './Dock'
import {invoke} from '@tauri-apps/api/core'
import {listen} from '@tauri-apps/api/event'
import {burst,send,t,countLabel} from './store'
import type {Workspace,Args} from './store'
import {SearchBox,Btn,NumberBox,Icon,Menu,Switch,ScrubField} from './widgets'
import './library.css'

type Item={index:number,name:string,model:string,summary:string,duration:number,anchor:number,gain:number,source:string|null,
  kind:'Pose'|'Face'|'Eyes',match:number,count:number,missing:string[],face:boolean,blink:boolean,editable:boolean,favorite:boolean,tags:string}
type Lane={name:string,id:number,count:number,face:boolean,points:[number,number][]}
export type Catalog={linked:number,keySpan:[number,number]|null,items:Item[],pending:boolean,warning:string|null,lanes:Lane[]|null,selected:number|null,eyes:string[],
  generation:number,blink:string|null,preview:number|null,playing:boolean}
export const catalog=(kind:string,params:Args={})=>send('library',{command:{...params,kind}})
const kindName=(a:Item)=>a.kind==='Eyes'?t('目・眉','Eyes & brows'):a.kind==='Face'?t('表情','Expression'):a.duration?t('モーション','Motion'):t('ポーズ','Pose')

type Adjustment={duration:number,anchor:number,gain:number}
function presetDefaults(item:Item):Adjustment{
  return {duration:item.duration,anchor:item.anchor,gain:Math.round(item.gain*100)}
}
function PresetForm({s,item,edit,adjusted,done,onRegistered}:{s:Workspace,item?:Item,edit:boolean,adjusted?:Adjustment,done:()=>void,onRegistered:()=>void}){
  const selected=s.clips.entries.find(c=>c.index===s.clips.index&&c.actor===s.actor)
  const span=s.library!.keySpan
  const [source,pick]=useState(selected?'clip':span?'selection':'pose')
  const [typed,put]=useState<string|null>(edit?item!.name:null)
  const [tags,tag]=useState(item?.tags??'')
  const [length,size]=useState(edit?item!.duration:9),[anchor,align]=useState(edit?item!.anchor:3)
  const [strength,gain]=useState(edit?Math.round(item!.gain*100):100)
  const [warn,setWarn]=useState(false)
  const adjustable=!edit||!!item?.source
  const differs=(d:number,a:number,g:number)=>!!item&&(d!==item.duration||a!==item.anchor||g!==Math.round(item.gain*100))
  const trial=edit&&adjustable&&adjusted&&differs(adjusted.duration,adjusted.anchor,adjusted.gain)?adjusted:null
  const linked=edit&&adjustable&&!!s.library!.linked&&(typed?.trim()!==item?.name||differs(length,anchor,strength))
  const blink=!edit&&source==='blink'
  const base={index:item?.index,generation:s.library!.generation}
  const choices=[
    ['pose',t('全身ポーズ','Full pose')],['current',t('現在のポーズ','Current pose')],
    ['expression',t('現在の表情','Facial expression')],['eyes',t('目と眉','Eyes and brows')],
    ['blink',t('目ぱち','Blink')],['selection',t('選択したキー','Selected keys')],['clip',t('選択したクリップ','Selected clip')]]
  const label=choices.find(([key])=>source===key)![1]
  const disabled=(k:string)=>k==='clip'&&!selected||k==='selection'&&!span
  const at=source==='eyes'?s.range.join('–'):source==='selection'&&span?
    span[0]===span[1]?span[0]:span.join('–'):Math.floor(s.tick.at)
  const suggested=source==='clip'&&selected?selected.name:source==='blink'?
    label+' '+length+' F':label+' '+at+' F'
  const name=typed??suggested
  const incomplete=!name.trim()||!edit&&disabled(source)
  async function apply(){
    if(incomplete)return
    const ok=edit?await catalog('edit',{...base,linked:s.library!.linked,name,tags,favorite:item?.favorite,anchor,gain:strength/100,duration:length}):
      blink?await catalog('createBlink',{name,length,closed:anchor,gain:strength/100}):await catalog('register',{source,name,actor:s.actor,clip:source==='clip'?selected?.id:null})
    if(ok){if(!edit)onRegistered();done()}
  }
  return <div className="preset-form">
    <h3>{edit?t('プリセットの編集','Edit preset'):t('プリセットの登録','New preset')}</h3>
    {!edit&&<div className="preset-source">{t('内容','Source')}
      <Menu tip={t('登録する内容','Choose source')} items={choices.map(([key,text])=>({
        label:text,checked:source===key,disabled:disabled(key),run:()=>pick(key)
      }))}>{label}</Menu>
    </div>}
    {!edit&&source==='clip'&&selected&&<small className="faint text">
      {countLabel(selected.lanes.length,'トラック','track')}　{selected.start} – {selected.end} F
    </small>}
    <label>{t('名前','Name')}<input value={name} onChange={e=>put(e.target.value)} maxLength={100} autoFocus onFocus={e=>e.currentTarget.select()} onKeyDown={e=>{
      if(!composing(e)&&e.key==='Enter')void apply()
    }}/></label>
    {edit&&<label>{t('タグ','Tags')}<input value={tags} onChange={e=>tag(e.target.value)}/></label>}
    {(blink||edit&&adjustable)&&<>
      {trial&&<div className="preset-adopt">
        <span>{t('調整値','Preview')}　{trial.duration>0&&trial.duration+' F  ·  '+t('基準 ','Anchor ')+trial.anchor+' F  ·  '}{trial.gain}%</span>
        <Btn disabled={length===trial.duration&&anchor===trial.anchor&&strength===trial.gain}
          tip={t('一覧で調整した値を設定欄に入力','Copy adjusted values from the preview into these fields')}
          onClick={()=>{size(trial.duration);align(trial.anchor);gain(trial.gain)}}>{t('調整値を使用','Use preview')}</Btn>
      </div>}
      {length>0&&<>
        <ScrubField label={t('長さ','Duration')} min={blink?2:1} max={blink?10000:1000000} v={length} unit="F"
          onSet={n=>{size(n);align(blink?Math.min(anchor,n-1):Math.round(anchor*n/length))}}/>
        <ScrubField label={blink?t('閉じる位置','Closed at'):t('基準位置','Anchor')} min={+blink} max={length-Number(blink)} v={anchor} onSet={align} unit="F"/>
      </>}
      <ScrubField label={t('強さ','Strength')} v={strength} min={0} max={blink?100:1000} onSet={gain} unit="%"/>
    </>}
    {linked&&!warn&&<small>{t('リンク中の '+s.library!.linked+' 件も更新します。配置した位置・長さ・強さは保ちます。',
        'Update linked clips ('+s.library!.linked+'). Their start, duration and strength stay unchanged.')}</small>}
    {warn?<><p>{t('このプリセットを一覧から削除します。配置済みの動きは作品に残ります。','Delete this preset? Motion already placed stays in your project.')}</p>
      <div className="strip"><button onClick={()=>setWarn(false)}>{t('戻る','Back')}</button>
        <button className="danger" onClick={async()=>{if(await catalog('remove',base))done()}}>{t('削除','Delete')}</button></div></>:
      <div className="strip">{edit&&<Btn tip={t('プリセットを削除','Delete preset')} className="danger" icon="delete" onClick={()=>setWarn(true)}/>}
        <span className="spring"/><button onClick={done}>{t('キャンセル','Cancel')}</button>
        <button className="prominent" onClick={apply} disabled={incomplete}>{linked?t('保存と更新','Save & update'):edit?t('保存','Save'):t('登録','Register')}</button>
      </div>}
  </div>
}

function LaneLine({lane,duration}:{lane:Lane,duration:number}){
  const shape=useMemo(()=>{
    const f=(a:number)=>duration?100*a/duration:50
    if(lane.points.length===1)return 'M0 '+(14-12*lane.points[0][1])+'h100'
    return lane.points.map(([a,v],i)=>(i?'L':'M')+f(a)+' '+(14-12*v)).join(' ')
  },[duration,lane])
  return <svg width="78" height="16" viewBox="-1 0 102 16" preserveAspectRatio="none" aria-hidden>
    <path stroke="currentColor" strokeWidth="1.6" fill="none" d={shape} vectorEffect="non-scaling-stroke"/>
  </svg>
}

type Trace={name:string,axis:number|null,points:[number,number][]}

// Read from the resolved preset, not the model's authored tracks. Playback
// only advances the marker. A lane, length or gain change requests new samples.
function PresetChart({s,item,lane,duration,gain,position,anchor,disabled,scrub}:{
  s:Workspace,item:Item,lane:Lane,duration:number,gain:number,position:number,anchor:number,disabled:boolean,scrub:(n:number)=>void
}){
  const {generation,pending}=s.library!
  const [trace,display]=useState<Trace|null>(null)
  const [error,warn]=useState('')
  useEffect(()=>{
    let current=true
    display(null);warn('')
    if(!pending)void invoke<Trace|null>('perform',{tab:s.tab,action:{op:'presetTrace',
      generation,index:item.index,lane:lane.id,actor:s.actor,duration,gain:gain/100}})
      .then(data=>{if(current&&data?.name===lane.name)display(data)})
      .catch(e=>{if(current)warn(String(e))})
    return ()=>{current=false}
  },[s.tab,s.actor,item.index,generation,pending,lane.id,lane.name,duration,gain])
  const shape=useMemo(()=>{
    if(!trace?.points.length)return null
    const xs=trace.points
    let lo=0,hi=trace.axis==null?1:0
    for(const [,v] of xs){lo=Math.min(lo,v);hi=Math.max(hi,v)}
    const y=(v:number)=>42-(v-lo)/Math.max(hi-lo,.001)*38
    return {path:xs.map(([x,v],i)=>(i?'L':'M')+x+' '+y(v)).join(' '),zero:y(0)}
  },[trace])
  if(error)return <div className="preset-missing" role="status">{error}</div>
  if(!trace||!shape)return <div className="preset-chart-space" aria-busy="true"/>
  const {axis,points}=trace
  const i=points.findIndex(([x])=>x>=position)
  const [r,b]=points[i<0?points.length-1:i],[l,a]=points[Math.max(0,i-1)]
  const value=r===position||r===l?b:a+(b-a)*(position-l)/(r-l)
  const axisName=axis==null?t('強さ','Weight'):(axis<3?t('移動 ','Position '):t('回転 ','Rotation '))+'XYZ'[axis%3]
  const reading=(r===position?'':'≈ ')+(axis==null?(100*value).toFixed(1)+'%':value.toFixed(2)+(axis>=3?'°':''))
  const hint=t('ドラッグすると、モデルの動きを確認できます。点線は配置の基準位置です。','Drag to preview the motion on the model. The dashed line marks the placement anchor.')
  return <div className="preset-chart-block">
    <div className="chart-readout">
      <span title={lane.name} className="text">{lane.name}</span>
      <span>{axisName}</span><strong>{reading}</strong>
    </div>
    <div className="preset-chart" title={hint}>
      <svg aria-hidden viewBox={`0 0 ${duration} 46`} preserveAspectRatio="none">
        <path d={`M0 ${shape.zero}H${duration}`} stroke="var(--line)"/>
        <path d={shape.path} fill="none" stroke="var(--accent)" strokeWidth={1.7}/>
      </svg>
      <i className="preset-anchor" style={{left:100*anchor/duration+'%'}}/>
      <i className="preset-cursor" style={{left:100*position/duration+'%'}}/>
      <input type="range" min={0} max={duration} disabled={disabled} value={position}
        aria-label={lane.name+' '+axisName+t(' 確認位置',' preview frame')} aria-valuetext={position+' F '+reading}
        onChange={e=>scrub(+e.target.value)}/>
    </div>
  </div>
}

function Details({s,item,settingsIn,adjust}:{s:Workspace,item:Item,settingsIn:Adjustment,adjust:(changes:Adjustment)=>void}){
  const lib=s.library!
  const {duration,gain,anchor}=settingsIn
  const [position,seek]=useState(anchor)
  const [lens,setLens]=useState(item.kind==='Pose'?1:0)
  const [placement,set]=useState('clip')
  const [off,omit]=useState<number[]>([])
  const lanes=lib.lanes??[]
  const [channel,setChannel]=useState(0)
  const active=lanes.find(l=>l.id===channel&&!off.includes(l.id))??lanes.find(l=>!off.includes(l.id))
  const partial=!!(off.length||item.missing.length)
  const keep=lanes.filter(l=>!off.includes(l.id)).map(l=>l.id)
  const on=lib.preview!=null,empty=!keep.length
  const start=Math.floor(s.tick.at)-anchor
  const end=start+duration
  const linkable=!partial&&!!item.source&&item.editable
  const settings={index:item.index,generation:lib.generation,actor:s.actor,gain:gain/100,
    duration,anchor,lens,keep:off.length?keep:null,sample:position,link:placement==='link'&&linkable,keys:placement==='keys',partial}
  const trial=(params:Args={})=>catalog('preview',{settings:{...settings,...params}})
  const change=useMemo(()=>burst((settings:Args)=>send('library',{command:{kind:'preview',settings}},s.tab)),[s.tab])
  useEffect(()=>{
    const stop=listen<number>('library-clock',e=>seek(e.payload))
    return ()=>{void stop.then(f=>f())}
  },[])
  function retime(value:number){
    const ratio=value/Math.max(duration,1)
    const a=Math.round(anchor*ratio),sample=Math.round(position*ratio)
    adjust({duration:value,anchor:a,gain});seek(sample)
    if(on)void trial({duration:value,anchor:a,sample})
  }
  const savedGain=Math.round(item.gain*100)
  function restore(){
    const sample=item.anchor
    adjust(presetDefaults(item));seek(sample)
    if(on)void trial({sample,duration:item.duration,anchor:sample,gain:item.gain})
  }
  function toggle(next:number[]){
    omit(next)
    if(on)void catalog('stop')
  }
  const align=(v:number)=>{adjust({...settingsIn,anchor:v});seek(v);if(on)void trial({sample:v,anchor:v})}
  return <>
    <div className="preset-title">
      <strong className="text" title={item.name}>{item.name}</strong><span className="spring"/>
      <small>{keep.length} / {countLabel(item.count,'トラック','track')}</small>
    </div>
    {item.blink&&<label className="preset-target">{t('目のモーフ','Blink target')}
      <select value={lib.blink??''} onChange={e=>catalog('blinkTarget',{name:e.target.value})}>
        {!lib.blink&&<option value="">{t('選択してください','Choose morph')}</option>}
        {lib.eyes.map((v,i)=><option key={i}>{v}</option>)}
      </select></label>}
    {item.missing.length>0&&<div className="preset-missing" title={item.missing.join(' / ')}>
      {t('一致したトラックだけに適用します。対象外の項目','Only matching tracks will be used. Unavailable')}　{item.missing.join('、')}</div>}
    {lanes.length>1&&<div className="strip subset">
      <Btn tip={t('すべて選択','Select all')} onClick={()=>toggle([])}>{t('すべて','All')}</Btn>
      <Btn tip={t('選択を解除','Deselect all')} onClick={()=>toggle(lanes.map(l=>l.id))}>{t('選択解除','None')}</Btn>
      <Btn tip={t('ボーンのみ','Bones only')} disabled={!lanes.some(l=>!l.face)} onClick={()=>toggle(lanes.filter(l=>l.face).map(l=>l.id))}>{t('ボーン','Bones')}</Btn>
      <Btn tip={t('モーフのみ','Morphs only')} disabled={!lanes.some(l=>l.face)} onClick={()=>toggle(lanes.filter(l=>!l.face).map(l=>l.id))}>{t('モーフ','Morphs')}</Btn>
    </div>}
    <div className="preset-lanes">{lanes.map(l=><div key={l.id} aria-current={!!duration&&l===active}>
      <label title={t('適用するトラック','Apply track')+' · '+l.name}>
        <input type="checkbox" aria-label={t('適用','Apply')+' '+l.name} checked={!off.includes(l.id)}
          onChange={()=>{if(off.includes(l.id))setChannel(l.id);toggle(off.includes(l.id)?off.filter(v=>v!==l.id):[...off,l.id])}}/>
        <Icon name={l.face?'morph':'bone'} size={14}/><span className="text">{l.name}</span>
      </label>
      {!!duration&&<button className="lane-curve" title={l.name+t(' のカーブを表示',' · Show curve')} disabled={off.includes(l.id)}
          aria-pressed={l===active} onClick={()=>setChannel(l.id)}>
        <LaneLine lane={l} duration={item.duration}/><small>{l.count}</small>
      </button>}
    </div>)}</div>
    <div className="preset-fields">
      {duration>0&&<ScrubField label={t('長さ','Duration')} v={duration} min={1} max={1000000} onSet={retime} unit="F"/>}
      <ScrubField label={t('強さ','Strength')} v={gain} min={0} max={1000} onSet={v=>{adjust({...settingsIn,gain:v});if(on)void trial({gain:v/100})}} unit="%"/>
      <Menu icon="restore" arrow={false} tip={t('登録時の設定に戻す','Restore preset settings')} disabled={duration===item.duration&&anchor===item.anchor&&savedGain===gain}
        items={[
          {label:t('長さのみ戻す','Restore duration only')+' ('+item.duration+' F)',disabled:item.duration===duration,run:()=>retime(item.duration)},
          {label:t('すべて戻す','Restore all settings'),run:restore}
        ]}/>
    </div>
    <div className="preset-preview">
      <div className="strip">
        <Switch options={[[ '0',t('顔','Face')],['1',t('全身','Body')],['2',t('シーン','Scene')]]} value={''+lens}
          change={v=>{setLens(+v);if(on)void trial({lens:+v})}}/>
        <span className="spring"/>
        <Btn tip={on?t('元の表示に戻る','Exit preview'):t('作品を変えずに確認','Preview on model')} active={on} icon={on?'hidden':'visible'} disabled={!on&&empty}
          onClick={()=>on?catalog('stop'):trial()}>{on?t('確認を終了','End preview'):t('確認','Preview')}</Btn>
      </div>
      {duration>0&&<div className="strip">
        <Btn tip={lib.playing?t('一時停止','Pause'):t('プリセットだけを再生','Play preset')} icon={lib.playing?'stop':'play'} disabled={empty}
          onClick={()=>trial({animate:!lib.playing,sample:on?position:0})}/>
        <span>{position} / {duration} F</span><span className="spring"/>
        {active&&<span className="faint">{t('カーブをドラッグして確認','Drag curve to preview')}</span>}
      </div>}
      {active&&duration>0&&<PresetChart s={s} item={item} lane={active} duration={duration} gain={gain} anchor={anchor} position={position}
        disabled={empty} scrub={sample=>{seek(sample);void change({...settings,sample})}}/>}
    </div>
    {duration>0&&<>
      <div className="strip preset-snap">{t('基準','Align')}
        <Btn active={!anchor} tip={t('開始を現在位置に合わせる','Align start')} onClick={()=>align(0)}>{t('開始','Start')}</Btn>
        <Btn active={anchor===Math.round(duration*item.anchor/item.duration)} tip={t('登録時の基準を現在位置に合わせる','Align saved anchor')} onClick={()=>align(Math.round(duration*item.anchor/item.duration))}>
          {item.blink?t('閉じる','Closed'):t('登録位置','Anchor')}</Btn>
        <Btn active={anchor===duration} tip={t('終了を現在位置に合わせる','Align end')} onClick={()=>align(duration)}>{t('終了','End')}</Btn>
        <span className="spring"/>
        <NumberBox label={t('基準位置','Anchor offset')} min={0} max={duration} v={anchor} onSet={align}/> F
      </div>
      {on&&<button className="align-view" onClick={()=>align(position)}>{t('表示中のコマを基準に設定','Use preview frame as anchor')}</button>}
    </>}
    <div className="strip preset-place">
      <Menu tip={t('配置方法','Place as')} items={[
        {label:t('クリップ','Clip'),checked:!settings.link&&!settings.keys,run:()=>set('clip')},
        {label:t('リンク','Linked clip'),checked:settings.link,disabled:!linkable,run:()=>set('link')},
        {label:t('キーのみ','Keys only'),checked:settings.keys,run:()=>set('keys')}]}>
        {settings.link?t('リンク','Linked clip'):settings.keys?t('キーのみ','Keys only'):t('クリップ','Clip')}
      </Menu><span className="spring"/>
      <Btn className="prominent" tip={t('現在位置に基準を合わせて配置','Place at playhead')} disabled={empty||start<0||end>1000000||lib.pending} onClick={()=>catalog('place',{settings})}>
        {duration?start+' – '+end+' F':start+' F'} {t('に配置','Place')}
      </Btn>
    </div>
    {start<0&&<p className="danger">{t('開始位置が0 Fより前になります。基準を「開始」に変えるか、現在位置を後ろに移動してください。','The clip would start before frame 0. Choose Start as the anchor or move the playhead later.')}</p>}
  </>
}

export function Library({s}:{s:Workspace}){
  const lib=s.library!
  const [query,search]=useState(''),[filter,tab]=useState('all')
  const [form,open]=useState(''),[stars,show]=useState(false)
  const types=[[ 'all',t('すべて','All')],['pose',t('ポーズ','Pose')],['face',t('表情','Face')],['eyes',t('目・眉','Eyes')],['moving',t('動き','Motion')]]
  const available=lib.items.filter(item=>(!stars||item.favorite)&&(filter==='all'||filter==='pose'&&item.duration===0||filter==='moving'&&item.duration||filter==='face'&&item.face||filter==='eyes'&&item.kind==='Eyes')&&
    [item.name,item.summary,item.model,item.tags].join(' ').toLowerCase().includes(query.trim().toLowerCase()))
  const item=available.find(i=>i.index===lib.selected)
  // Keep adjustments while switching to the form. Never transfer a trial
  // across a tab, actor, item or on-disk library generation.
  const owner=[s.tick.tab,s.actor,item?.index,lib.generation].join(':')
  const [trial,remember]=useState<{owner:string,values:Adjustment}|null>(null)
  if(trial&&trial.owner!==owner)remember(null)
  const adjusted=trial?.owner===owner?trial.values:undefined
  const editing=form==='edit'&&!!item?.editable
  // A filtered-out preset must not keep driving the viewer without any
  // controls to exit or adjust its preview.
  useEffect(()=>{
    if((!item||form)&&lib.preview!=null&&!lib.warning&&!lib.pending)void catalog('stop')
  },[item?.index,form,lib.preview,lib.warning,lib.pending])
  const listing=useRef<HTMLDivElement>(null)
  useEffect(()=>{
    listing.current?.querySelector('[aria-current=true]')?.scrollIntoView({block:'nearest'})
  },[lib.selected,lib.generation,lib.pending,form])
  const clearFilters=()=>{search('');show(false);tab('all')}
  const close=()=>open('')
  const ref={index:item?.index,generation:lib.generation}
  const [review,setReview]=useState<{clip:string,actor:number,linked:number,tab:string,index:number,generation:number}|null>(null)
  const chosen=s.clips.entries.find(c=>c.index===s.clips.index&&c.actor===s.actor)
  const current=review&&review.clip===chosen?.id&&review.actor===s.actor&&review.tab===s.tick.tab&&review.linked===lib.linked&&review.generation===lib.generation&&review.index===item?.index
  const count=(n:number)=>n+t(' トラック',n===1?' track':' tracks')
  return <aside className="panel library">
    <div className="heading"><Grip panel="properties"/>{t('プリセット','Presets')}
      <span className="faint text">{s.actors[s.actor]?.name}</span>
      <span className="spring"/><Btn tip={t('新しく登録','New preset')} icon="plus" disabled={lib.pending||!s.actors.length} onClick={()=>open('new')}/>
      <Menu tip={t('プリセットの管理','Manage presets')} icon="more" arrow={false} items={[
        {label:t('ファイルから読み込む…','Import from file…'),disabled:lib.pending,run:async()=>{if(await catalog('import')){clearFilters();close()}}},
        {label:t('再読み込み','Refresh'),disabled:lib.pending,run:()=>catalog('reload')},
        '',{label:t('名前と設定を編集…','Edit name and settings…'),disabled:!item?.editable,run:()=>open('edit')},
        {label:t('選択クリップで更新…','Update from selected clip…'),disabled:!item?.editable||!chosen,run:()=>{if(!chosen||!item)return;setReview({clip:chosen.id,actor:s.actor,linked:lib.linked,tab:s.tick.tab,index:item.index,generation:lib.generation});open('revise')}}]}/>
      <Btn tip={t('閉じる','Close')} icon="close" onClick={()=>catalog('close')}/>
    </div>
    <div className="ins-content" data-detail={!!item&&!form&&!lib.warning&&!!item.duration}>
      {lib.warning?<div className="preset-form"><strong>{lib.warning}</strong><div className="strip"><button onClick={()=>catalog('cancel')}>{t('キャンセル','Cancel')}</button>
        <button className="prominent" onClick={()=>catalog('confirm')}>{t('置き換え','Replace')}</button></div></div>:
       lib.pending?<div className="speech-empty">{t('読み書き中…','Updating…')}</div>:
       form==='revise'?<div className="preset-form">
          <h3>{t('プリセットの更新','Update preset')}</h3>
          {current&&chosen&&item?<>
            <div className="preset-revision">
              <span>{t('更新元のクリップ','Selected clip')}</span>
              <strong>{chosen.name}</strong>
              <span>{count(chosen.lanes.length)}　{chosen.start===chosen.end?chosen.start:chosen.start+' – '+chosen.end} F</span>
            </div>
            <div className="preset-revision">
              <span>{t('更新するプリセット','Saved preset')}</span>
              <strong>{item.name}</strong>
              <span>{count(item.count)}　{item.duration?item.duration+' F':t('静止','Still')}</span>
            </div>
            <p>{lib.linked?t('この作品でリンク中のクリップ '+lib.linked+' 件にも反映します。','Also updates linked clips in this project ('+lib.linked+').'):
              t('このプリセットにリンクしているクリップは、現在の作品にはありません。','No clips in this project are linked to this preset.')}</p>
          </>:<p>{t('対象が変わりました。選び直してください。','Selection changed. Choose again.')}</p>}
          <div className="strip"><span className="spring"/><button onClick={close}>{t('キャンセル','Cancel')}</button>
          <button className="prominent" disabled={!current} onClick={async()=>{if(current&&await catalog('revise',{...ref,clip:review.clip,actor:review.actor,linked:review.linked}))close()}}>{t('更新','Update')}</button></div></div>:
       editing||form==='new'?<PresetForm key={form+owner} adjusted={adjusted} s={s} item={item} edit={form==='edit'} done={close} onRegistered={clearFilters}/>:<>
        <div className="strip preset-find">
          <SearchBox label={t('プリセット検索','Search presets')} placeholder={t('名前・モデル・タグ','Name, model or tag')} value={query} change={search}/>
          <Btn tip={t('お気に入り','Favorites')} icon="pin" active={stars} onClick={()=>show(!stars)}/>
          <Menu tip={t('種類で絞り込み','Filter by type')} items={types.map(([k,label])=>({label,checked:k===filter,run:()=>tab(k)}))}>
            {types.find(([k])=>k===filter)?.[1]}
          </Menu>
          {(query||stars||filter!=='all')&&<Btn tip={t('絞り込みを解除','Clear filters')} icon="close" onClick={clearFilters}/>}
        </div>
        <div className="preset-list" ref={listing}>{available.map(i=><div key={i.index} aria-current={i===item}>
          <button onClick={()=>catalog('select',{index:i.index,generation:lib.generation})} title={i.summary+' · '+i.model} data-length={i.duration?i.duration+' F':t('静止','Still')}>
            <span className="text">{i.name}</span>
            <small className="text">{kindName(i)}　{i.model}　{i.duration?i.duration+' F':t('静止','Still')}</small>
          </button>
          <Btn tip={t('お気に入りに追加・解除','Toggle favorite')} active={i.favorite} icon="pin" onClick={()=>catalog('edit',{index:i.index,name:i.name,tags:i.tags,anchor:i.anchor,gain:i.gain,duration:i.duration,generation:lib.generation,favorite:!i.favorite})}/>
        </div>)}
        {!available.length&&<p className="speech-empty">{t('一致するプリセットがありません。','No matches.')}</p>}</div>
        {item&&<Details key={owner} s={s} item={item} settingsIn={adjusted??presetDefaults(item)} adjust={values=>remember({owner,values})}/>}
      </>}
    </div>
  </aside>
}
