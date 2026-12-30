import {commandKey} from './platform'
import {listen} from '@tauri-apps/api/event'
import {composing,editingText} from './typing'
import {useState,useEffect,useRef,useMemo,useLayoutEffect} from 'react'
import {Grip} from './Dock'
import {shared,clamp,clock,navigate,doc,send,t,error,panelLabel} from './store'
import type {Workspace,Args} from './store'
import {Btn,Menu,NumberBox} from './widgets'
import type {Entry,MenuItem} from './widgets'
import './dialogue.css'

export type Range={start:number,end:number}
export type Part={name:string,percent:number}
export type Pair=[number,number]
export type Note={text:string,lo:number,hi:number,vowel:number|null,level:number,parts:Part[],lock:boolean,pause:boolean,close:number|null,ease:Pair,
  junction:number,join:'Legacy'|'Auto'|{Fixed:number},peak:number,editable:boolean}
export type Blend={note:number,weight:number,extra:Pair,limits:Pair,times:[number,number,number,number]}
export type Phrase=Range&{slot:number,text:string,notes:Note[],gain:number,active:boolean,mapping:string[],blends:Part[][],parts:[string,Blend[]][],envelope:Pair[]}
export type DialogueData={tracks:Phrase[],defaults:string[],blends:Part[][],stars:string[]|null,scoreVersion:number,scoreFile:string|null,scores:{name:string,count:number,origin:number,end:number,talk:number|null}[]}
type Focus={slot:number|null,note:number,edges:number[],range:Range|null,split:boolean,ripple:boolean}
const start:Focus={slot:null,note:0,edges:[],range:null,split:false,ripple:false}
const choices=shared<Record<string,Focus>>('phrases',{})
if(panelLabel==='main')void listen<[string,number,number]>('voicevox-placed',({payload:[tab,actor,slot]})=>{
  choices.set({...choices.get(),[tab+'/'+actor]:{...start,slot}})
})
export const readFocus=shared('readFocus',0)
export const vowels=['あ','い','う','え','お']
export const pct=(n:number)=>Math.round(n*100)
export function firstSpace(phrases:Phrase[],frame:number,length=60){
  let start=Math.floor(frame)
  for(const q of phrases){
    if(q.end<=start)continue
    if(q.start>start)return {start,end:Math.min(q.start,start+length)}
    start=q.end
  }
  start=Math.min(start,999999)
  return {start,end:Math.min(start+length,1000000)}
}
export function usePhrases(s:Workspace){
  const entries=choices.use(),key=s.tab+'/'+s.actor
  const data=s.dialogue!
  const phrases=useMemo(()=>data.tracks.slice().sort((a,b)=>a.start-b.start),[data])
  const focus=entries[key]??start
  const gap=focus.range
  const q=phrases.find(p=>p.slot===focus.slot)??(gap
    ?phrases.find(p=>p.start<gap.end&&p.end>gap.start)
    :phrases.find(p=>s.tick.at>=p.start&&s.tick.at<p.end)??phrases[0])
  const note=Math.min(focus.note,(q?.notes.length??1)-1)
  const region=q??focus.range??firstSpace(phrases,s.tick.at)
  function update(p:Partial<Focus>){
    const all=choices.get()
    const next={...(all[key]??{...start,slot:q?.slot??null}),...p}
    if(next.slot!==null)next.range=null
    const tabs=doc.get()?.tabs??[]
    const live=Object.fromEntries(Object.entries(all).filter(([k])=>tabs.some(a=>k.startsWith(a.id+'/'))))
    choices.set({...live,[key]:next})
  }
  function select(track:Phrase,i=0,seek=false){
    update({slot:track.slot,note:i,edges:[]})
    if(seek){
      const sound=track.notes[i]
      navigate('phrase',[sound?.lo??track.start,(sound?.hi??track.end)-1])
      void send('seek',{frame:sound?.peak??track.start},s.tab)
    }
  }
  function create(range=firstSpace(phrases,clock.get().at),activate=true){
    update({slot:null,note:0,edges:[],range})
    if(activate)readFocus.set(readFocus.get()+1)
  }
  function action(command:Args,slot:number|null=q?.slot??null){
    return send('dialogue',{slot,actor:s.actor,revision:s.revision,command},s.tab)
  }
  function resize(region:Range){
    if(q)void action({kind:'range',...region})
    else create(region,false)
  }
  function listen(r:Range){
    if(clock.get().playing)void send('play')
    else void send('listen',{start:r.start,end:r.end})
  }
  return {data,phrases,q,region,focus,n:q?.notes[note],note,update,select,create,action,resize,listen}
}

export function singingImport():Entry{
  return {label:t('歌唱データを読み込む…','Import vocal track…'),alternateLabel:t('Import vocal track','歌唱データを読み込む'),icon:'open',
    keywords:'.UST .USTX UTAU OpenUtau .SVP Synthesizer V .MusicXML .XML .MXL .VVPROJ .VSQ .VSQX .VPR .VPRX VOCALOID VOCALOID2 VOCALOID3 VOCALOID4 VOCALOID5 VOCALOID6 VOCALOID7 ボカロ 歌詞 楽譜 口パク 読み込み lyrics import lip sync',
    run:()=>send('pickMotion',{kind:'score'})}
}

export function voicevoxImport(s:Workspace):Entry{
  return {label:t('VOICEVOXデータから口パクを作成…','Create lip sync from VOICEVOX…'),icon:'open',
    alternateLabel:t('LAB Create lip sync from VOICEVOX','LAB VOICEVOXデータから口パクを作成'),
    keywords:'音素 ボイスボックス 音声 字幕 セリフ タイミング トーク ソング WAV VVPROJ audio phoneme subtitle talk song',
    disabled:s.audio.loading,run:()=>send('pickMotion',{kind:'voicevox'})}
}

function SingingTrack({s,data,capable,action,update}:{s:Workspace,capable:boolean}&Pick<ReturnType<typeof usePhrases>,'data'|'action'|'update'>){
  const [song,setSong]=useState(false)
  const [part,set]=useState(0)
  const [offset,shift]=useState(0)
  const selected=clamp(part,0,data.scores.length-1)
  const current=data.scores[selected]
  const speech=current.talk!=null
  const fromStart=!speech&&song
  const label=(item:DialogueData['scores'][number])=>item.talk==null?item.name:
    item.talk===0?t('トーク全体','All talk lines'):t('トーク','Talk ')+item.talk+' · '+item.name
  const anchor=Math.floor(s.tick.at)+offset
  const first=anchor+(fromStart?current.origin:0)
  const end=first+current.end-current.origin
  const valid=first>=0&&end<=1000000&&Math.abs(anchor)<=1000000
  return <div className="speech-score">
    <div className="score-file" title={data.scoreFile??undefined}>{data.scoreFile}</div>
    <div className="strip"><select aria-label={data.scores.some(p=>p.talk!=null)?t('トークと歌唱トラック','Talk and vocal tracks'):t('歌唱トラック','Vocal track')} value={selected} onChange={e=>set(+e.target.value)}>
      {data.scores.map((part,i)=><option key={i} value={i}>{i+1}. {label(part)}{part.talk==null?' · '+part.count+t('音',part.count===1?' note':' notes'):''}</option>)}</select></div>
    <div className="strip">{speech?<span>{t('セリフの先頭','Start of speech')}</span>:<select value={+song} aria-label={t('位置の基準','Place from')} onChange={e=>setSong(!!+e.target.value)}>
      <option value={0}>{t('最初の音','First note')}</option><option value={1}>{t('曲の先頭','Song start')}</option></select>}
      <NumberBox v={offset} label={t('現在位置からのずれ','Offset from playhead')} onSet={shift}/> F</div>
    <div className={valid?'faint':'caution'}>{valid?`${first} – ${end-1} F`:t('開始位置を調整してください','Adjust the start frame')}</div>
    <button disabled={!valid||!capable} onClick={async()=>{
      if(await action({kind:'score',part:selected,start:Math.floor(clock.get().at)+offset,song:fromStart},null))
        update({slot:doc.get()?.dialogue?.tracks.at(-1)?.slot??null,note:0,edges:[]})
    }}>{t('口パクを配置','Insert lip sync')}</button>
  </div>
}

export function DialogueList({s}:{s:Workspace}){
  const {phrases,data,q,select,action,create,listen,update,focus}=usePhrases(s)
  useEffect(()=>{
    if(q&&focus.range)update({slot:q.slot,edges:[]})
  },[q?.slot,focus.range])
  const capable=!!s.actors[s.actor]?.morphs

  const rows=useRef<HTMLDivElement>(null)
  useEffect(()=>{rows.current?.querySelector('[aria-current=true]')?.scrollIntoView({block:'nearest'})},[q?.slot])
  const remove=async(p:Phrase)=>{
    if(await action({kind:'remove'},p.slot))create({start:p.start,end:p.end},false)
  }
  return <aside className="panel speech">
    <div className="heading"><Grip panel="scene"/>{t('セリフ一覧','Dialogue')}<span className="faint">{phrases.length}</span>
      <span className="spring"/>{phrases.length>0&&<Btn icon="plus" tip={t('現在位置からセリフを追加','New phrase at playhead')} disabled={!capable} onClick={()=>create()}/>}</div>
    <label className="speech-model">{t('モデル','Model')}
      <select aria-label={t('表情を編集するモデル','Character')} value={s.actor} onChange={e=>send('actor',{index:+e.target.value})}>
        {s.actors.filter(a=>!a.accessory).map(a=><option value={a.index} key={a.index}>{a.index+1}　{a.name}</option>)}</select></label>
    <div className="phrases" ref={rows}>
      {phrases.map(p=><div key={p.slot} className="phrase" data-muted={!p.active} aria-current={q===p}>
        <Btn icon={p.active?'visible':'hidden'} tip={p.active?t('セリフを無効にして元の動きを表示','Disable and reveal original motion'):t('セリフを有効化','Enable phrase')}
          onClick={()=>action({kind:'enable',active:!p.active},p.slot)}/>
        <button onClick={()=>select(p,0,true)} title={p.text}><strong className="text">{p.text}</strong>
          <small>{p.start} – {p.end-1} F <span>{((p.end-p.start)/30).toFixed(2)} {t('秒','s')}</span></small></button>
        <Btn icon="play" size={14} tip={t('このセリフを再生・停止','Play or stop phrase')} onClick={()=>listen(p)}/>
        {q===p&&<div className="phrase-quick">
          <label>{t('長さ','Length')}<NumberBox label={t('セリフの長さ','Phrase duration')} min={1} max={1000000-p.start} v={p.end-p.start}
            onSet={n=>action({kind:'range',start:p.start,end:p.start+n},p.slot)}/> F</label><span className="spring"/>
          <Btn icon="delete" tip={t('セリフを削除して元の動きに戻す','Delete phrase and reveal original motion')} onClick={()=>remove(p)}/>
        </div>}
      </div>)}
      {!phrases.length&&<div className="speech-empty">{!capable?t('モーフのあるモデルを選んでください。','Select a model with morphs.'):
        t('セリフを選んで長さを調整できます。','Select a phrase here to edit its duration.')}</div>}
    </div>
    {data.scores.length>0&&<SingingTrack key={data.scoreVersion} s={s} data={data} capable={capable} action={action} update={update}/>}

  </aside>
}

function Reading({s}:{s:Workspace}){
  const {q,action,region,update,focus}=usePhrases(s)
  const [text,set]=useState(q?.text??'')
  const ref=useRef<HTMLInputElement>(null),working=useRef(false)
  const skip=useRef(false)
  useEffect(()=>set(q?.text??''),[q?.text])
  useEffect(()=>readFocus.listen(()=>requestAnimationFrame(()=>ref.current?.focus())),[])
  async function commit(){
    if(skip.current||working.current||!text.trim()||text.trim()===q?.text)return
    working.current=true
    const ok=await action({kind:'reading',text,start:region.start,end:region.end})
    working.current=false
    if(ok&&doc.get()?.tab===s.tab&&doc.get()?.actor===s.actor){
      const now=doc.get()?.dialogue?.tracks.find(p=>p.start===region.start)
      if(now)update({slot:now.slot,note:0,edges:[]})
    }
  }
  return <div className="reading">
    <label>{t('読み','Reading')}
    <input ref={ref} aria-label={t('セリフの読み','Reading in kana')} placeholder={t('ひらがな・カタカナで入力（「、」は休符、「ー」は長音）','Enter kana. Use 、 for a pause and ー to hold a sound.')}
      disabled={!s.actors[s.actor]?.morphs} value={text} onFocus={()=>{
        skip.current=false
        if(!q&&!focus.range)update({slot:null,range:region})
      }} onChange={e=>set(e.target.value)}
      onBlur={()=>{if(text.trim())void commit();else set(q?.text??'')}} onKeyDown={e=>{
        if(composing(e))return
        if(e.key==='Escape'){skip.current=true;set(q?.text??'');ref.current?.blur()}
        if(e.key==='Enter'||(commandKey(e)&&e.key.toLowerCase()==='s')){
          e.preventDefault()
          void commit().then(()=>{if(commandKey(e))void send('save',{copy:e.shiftKey})})
        }
      }}/></label>
    <Btn className="prominent" tip={t('入力した読みを区間に反映  Enter','Apply reading  Enter')} disabled={!text.trim()||text===q?.text}
      onPointerDown={e=>e.preventDefault()} onClick={commit}>{q?t('更新','Update'):t('作成','Create')}</Btn>
  </div>
}

function Tapping({s}:{s:Workspace}){
  const {q,action}=usePhrases(s)
  const [taps,set]=useState<number[]|null>(null)
  useEffect(()=>{set(null)},[q?.slot,s.revision])
  async function finish(frames:number[]){
    set(null)
    if(clock.get().playing)await send('play')
    if(frames.length)await action({kind:'tap',frames})
  }
  function tap(){
    if(!q)return
    if(!taps){set([]);void send('listen',{start:q.start,end:q.end});return}
    const frame=Math.floor(clock.get().at)
    if(frame<=(taps.at(-1)??q.start)||frame>=q.end){error(t('次の音が始まるタイミングでタップしてください。','Tap when the next sound starts.'));return}
    const frames=[...taps,frame]
    if(frames.length===q.notes.length-1)void finish(frames)
    else set(frames)
  }
  useEffect(()=>{
    if(!taps)return
    function key(e:KeyboardEvent){
      if(composing(e)||editingText(e.target)||document.querySelector('.popup,dialog[open],[role="dialog"]'))return
      if(e.code==='Space'){e.preventDefault();e.stopImmediatePropagation();if(!e.repeat)tap()}
      if(e.key==='Escape'){set(null);if(clock.get().playing)void send('play')}
    }
    window.addEventListener('keydown',key,true)
    return ()=>window.removeEventListener('keydown',key,true)
  })
  return <><Btn active={!!taps} disabled={!q||q.notes.length<2} tip={t('再生しながら次の音の開始でタップ  Space','Tap the next onset while listening  Space')} onClick={tap}>
    {taps&&q?t('次の音 ','Next ')+q.notes[taps.length+1]?.text:t('タップ','Tap')}</Btn>
    {taps&&<Btn tip={t('ここまで適用','Apply taps')} icon="check" onClick={()=>finish(taps)}/>}</>
}

type FrameView=(from:number,to:number)=>void
export function DialogueToolbar({s,fit,reveal}:{s:Workspace,fit:FrameView,reveal:FrameView}){
  const {q,focus,update,action,region,note,n,create,resize,listen}=usePhrases(s)
  const score=singingImport()
  const len=region.end-region.start
  // Switching tabs and playing through phrases must keep a manual pan.
  // Reveal only a newly requested phrase or an explicit range selection.
  const selection=focus.range??focus.slot
  const previous=useRef(selection)
  useLayoutEffect(()=>{
    if(selection!==null&&selection!==previous.current)reveal(region.start,region.end-1)
    previous.current=selection
  },[selection])
  const timing=(change:Range)=>{
    resize(change)
    if(q)reveal(change.start,change.end-1)
  }
  const ripple=focus.ripple
  const items:MenuItem[]=[
    {label:t('先頭に間','Pause at start'),disabled:!q,run:()=>action({kind:'insert',at:0,pause:true,ripple})},
    {label:t('この音の前に間','Pause before sound'),disabled:!n,run:()=>action({kind:'insert',at:note,pause:true,ripple})},
    {label:t('この音の前に1音','Sound before selection'),disabled:!n,run:()=>action({kind:'insert',at:note,pause:false,ripple})},
    {label:t('間を削除','Delete pause'),disabled:!n?.pause||n.lock,run:()=>action({kind:'removePause',note,ripple})},
    '',{label:t('間の後ろも移動','Ripple pauses'),checked:ripple,run:()=>update({ripple:!ripple})},
    {label:t('均等に配置','Even spacing'),disabled:!q,run:()=>action({kind:'even'})},
    '',score,voicevoxImport(s)
  ]
  return <>
    <div className="tl-group phrase-timing" role="group" aria-label={t('セリフの区間','Phrase range')}>
      {q?<Btn tip={t('現在位置から空き区間にセリフを追加','New phrase in a gap at the playhead')} icon="plus" onClick={()=>create()}>{t('セリフ','Phrase')}</Btn>:
        <strong>{t('新規セリフ','New phrase')}</strong>}
      <label>{t('開始','Start')}<NumberBox label={t('長さを保って移動','Move without resizing')} min={0} max={1000000-len} v={region.start} onSet={start=>timing({start,end:start+len})}/></label>
      <label>{t('終了','End')}<NumberBox label={t('最後のフレーム','Last frame')} min={region.start} max={999999} v={region.end-1} onSet={n=>timing({start:region.start,end:n+1})}/></label>
      <label>{t('長さ','Length')}<NumberBox label={t('セリフの長さ','Phrase duration')} min={1} max={1000000-region.start} v={len} onSet={n=>timing({start:region.start,end:region.start+n})}/> F</label>
      <span className="phrase-seconds">{(len/30).toFixed(2)} {t('秒','s')}</span>
    </div>
    <Reading s={s} key={s.tab+'/'+s.actor+'/'+(q?.slot??'new')}/>
    <div className="tl-group" role="group" aria-label={t('区間の確認','Review phrase')}>
      <Btn icon="play" tip={t('この区間だけ再生・停止','Play or stop this range')} disabled={region.end-1>s.end} onClick={()=>listen(region)}>{t('区間再生','Play range')}</Btn>
      <Btn icon="fit" tip={t('この区間を拡大表示','Fit phrase')} onClick={()=>fit(region.start-4,region.end+4)}/>
    </div>
    {q?<div className="tl-group" role="group" aria-label={t('音の編集','Edit sounds')}>
      <Menu items={items} tip={t('音の挿入と配置','Insert sounds and pauses')}>{t('挿入','Insert')}</Menu>
      <Tapping s={s}/>
      <Btn active={focus.split} tip={t('モーフ別に重なりを編集','Edit overlaps by morph')} onClick={()=>update({split:!focus.split})}>{t('モーフ別','Morph tracks')}</Btn>
      {focus.split&&<>
        <Btn tip={t('隣り合う音を最大2 Fずつ重ねる','Overlap adjacent sounds by up to 2 frames')} onClick={()=>action({kind:'blend',clear:false})}>{t('自動で重ねる','Auto blend')}</Btn>
        <Btn tip={t('重なりを解除','Clear overlaps')} onClick={()=>action({kind:'blend',clear:true})}>{t('解除','Clear')}</Btn>
      </>}
    </div>:<Btn icon="open" tip={score.label+'  VSQ / VSQX / VPR / VPRX / UST / USTX / SVP / VVPROJ / MusicXML'} onClick={score.run}>{t('歌唱データ…','Vocal track…')}</Btn>}
  </>
}
