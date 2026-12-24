import {useState,useEffect} from 'react'
import {Grip} from './Dock'
import type {Workspace} from './store'
import {t,send} from './store'
import {usePhrases,vowels,pct} from './Dialogue'
import type {Pair,Part} from './Dialogue'
import {SearchBox,Btn,NumberBox,Switch,Icon,Menu} from './widgets'
import {Shape,shapes,shapeNames} from './Curves'

function Percent({label,v,set,disabled}:{label:string,v:number,set:(n:number)=>unknown,disabled?:boolean}){
  const [edit,live]=useState<number|null>(null)
  const finish=()=>{if(edit!=null&&edit!==v)set(edit);live(null)}
  return <div className="percent">
    <span>{label}</span><input type="range" min={0} max={100} aria-label={label} value={edit??v} disabled={disabled}
      onPointerDown={e=>e.currentTarget.setPointerCapture(e.pointerId)}
      onChange={e=>live(+e.target.value)} onPointerUp={finish} onKeyUp={finish} onPointerCancel={()=>live(null)}/>
    <NumberBox label={label} v={edit??v} min={0} max={100} onSet={set} disabled={disabled}/><span>%</span>
  </div>
}

export function MouthPanel({s}:{s:Workspace}){
  const {q,n,note,focus,select,action,listen}=usePhrases(s)
  const [kind,mode]=useState('note')
  const [all,allSet]=useState(false)
  useEffect(()=>{mode('note');allSet(false)},[q?.slot])
  useEffect(()=>{if(q)mode('note')},[note])
  const locked=!!n?.lock,closed=!n?.parts.length
  const ease=shapeNames()
  const easing=(pair:Pair,defaults:boolean)=>[t('開く','Open'),t('閉じる','Close')].map((label,side)=>{
    const some=all&&!defaults&&q?.notes.some(n=>!n.lock&&n.ease[side]!==pair[side])
    const name=some?t('複数の値','Mixed'):ease[pair[side]]
    return <div key={label} className="speech-pick"><span>{label}</span>
      <Menu className="mouth-curve" tip={label+' · '+name}
        disabled={!defaults&&(all?q?.notes.every(v=>v.lock):locked)}
        items={ease.map((label,curve)=>({label,checked:!some&&pair[side]===curve,run:()=>{
          if(defaults){
            const next:Pair=[...pair];next[side]=curve
            void send('mouthDefault',{ease:next})
          }else void action({kind:'ease',note,side,curve,all})
        }}))}>
        {!some&&<Shape c={shapes[pair[side]]} fall={side===1}/>}<span className="text">{name}</span>
      </Menu></div>
  })
  return <aside className="panel mouth">
    <div className="heading"><Grip panel="properties"/>{t('表情調整','Expression')}
      <span className="spring"/><span className="faint text">{s.actors[s.actor]?.name}</span></div>
    <Switch value={kind} change={mode} options={[[ 'note',q?t('一音','Sound'):t('初期値','Defaults')],['vowel',t('母音設定','Vowels')],
      ...(s.dialogue?.tracks.length?[[ 'replace',t('一括置換','Replace')] as [string,string]]:[])]}/>
    <div className="ins-content">
      {kind==='note'?q&&n?<div key={q.slot+'-'+note}>
        <div className="note-jog strip">
          <Btn icon="left" tip={t('前の音','Previous sound')} disabled={!note} onClick={()=>select(q,note-1,true)}/>
          <b>{n.pause?t('間','Pause'):n.text}</b><span className="faint">{note+1} / {q.notes.length}</span>
          <Btn icon="right" tip={t('次の音','Next sound')} disabled={note===q.notes.length-1} onClick={()=>select(q,note+1,true)}/>
          <span className="spring"/><Btn icon="play" tip={t('この音を前後の音と聞き比べる','Listen in context')} onClick={()=>listen({start:Math.max(q.start,n.lo-8),end:Math.min(q.end,n.hi+8)})}/>
          <Btn active={locked} icon="pin" tip={t('この音の長さと表情を固定','Lock timing and expression')} onClick={()=>action({kind:'lock',note})}/>
        </div>
        <div className="strip"><span className="faint">{n.lo} – {n.hi-1} F</span><span className="spring"/>{t('長さ','Length')}
          <NumberBox label={t('この音の長さ','Sound duration')} disabled={locked} min={1} max={1000000} v={n.hi-n.lo} onSet={frames=>action({kind:'duration',note,frames,ripple:focus.ripple})}/> F</div>
        <h3>{t('口の形','Mouth shape')}</h3>
        <div className="vowels">
          {[...vowels,t('閉','Shut')].map((v,i)=><Btn tip={i<5?v+'　'+(q.mapping[i]||t('未設定','Unassigned')):t('閉じ口','Closed mouth')}
            key={i} disabled={locked||i<5&&!q.mapping[i]} active={i===n.vowel||i===5&&closed}
            onClick={()=>action({kind:'vowel',note,vowel:i<5?i:null})}>{v}</Btn>)}
        </div>
        <details className="morph-detail"><summary title={n.parts.map(p=>p.name).join(' + ')}>{t('モーフ','Morph')}　{n.parts.map(p=>p.name).join(' + ')||'–'}</summary>
          <Assign s={s} mode="sound" disabled={locked}/>
        </details>
        <Percent label={t('開き','Opening')} disabled={locked||closed} v={pct(n.level)} set={v=>action({kind:'level',note,level:v/100})}/>
        <div className="strip"><label><input type="checkbox" checked={n.close!==null} disabled={locked||closed} onChange={e=>action({kind:'release',note,point:e.target.checked?50:null})}/>
          {t('後半で口を閉じる','Fade after peak')}</label></div>
        {n.close!==null&&<Percent label={t('閉じ始め','Release')} disabled={locked||closed} v={n.close} set={point=>action({kind:'release',note,point})}/>}
        {n.editable&&<>
          <Percent label={t('つなぎ','Join')} disabled={locked} v={n.junction} set={value=>action({kind:'join',note,value})}/>
          {typeof n.join==='object'&&<button onClick={()=>action({kind:'join',note,value:null})}>{t('つなぎを自動に戻す','Reset join')}</button>}
        </>}
        <h3>{t('補間','Interpolation')}<span className="spring"/><label><input type="checkbox" checked={all} onChange={e=>allSet(e.target.checked)}/>{t('区間全体','All sounds')}</label></h3>
        {easing(n.ease,false)}
        <details><summary>{t('新しい音の初期値','Defaults for new sounds')}</summary>{easing(s.prefs.mouthEase,true)}</details>
        <h3>{t('セリフ全体','Phrase')}</h3>
        <Percent label={t('強さ','Strength')} v={pct(q.gain)} set={v=>action({kind:'gain',gain:v/100})}/>
        <div className="strip">{t('1音の間隔','Spacing')}<span className="spring"/>
          <NumberBox label={t('固定していない音の間隔を指定','Set the spacing of unlocked sounds')} min={1} v={Math.round((q.end-q.start)/q.notes.length)}
            onSet={frames=>action({kind:'space',frames})}/> F</div>
      </div>:<>
        <h3>{t('新しい音の補間','New sound interpolation')}</h3>
        {easing(s.prefs.mouthEase,true)}
      </>:
        <Assign s={s} mode={kind} key={kind+'-'+q?.slot}/>}
    </div>
  </aside>
}

function Assign({s,mode,disabled}:{s:Workspace,mode:string,disabled?:boolean}){
  const {data,q,n,note,action}=usePhrases(s)
  const morphs=s.rows.filter(r=>r.kind==='morph').map(r=>typeof r.target==='object'&&'Face' in r.target?r.target.Face[1]:r.name)
  const [scope,setScope]=useState(mode==='replace'?'all':q?'current':'future')
  const [vowel,vowelSet]=useState(n?.vowel??0)
  const [manual,include]=useState(false)
  const [source,setSource]=useState(n?.parts[0]?.name??morphs[0]??'')
  const [query,search]=useState('')
  const [fav,favorites]=useState(false)
  const [draft,edit]=useState<Part[]|null>(null)
  const mapping=scope==='future'||!q?data.defaults:q.mapping
  const mix=scope==='future'||!q?data.blends:q.blends
  const assigned=(i:number)=>mix[i]?.length?mix[i]:(mapping[i]?[{name:mapping[i],percent:100}]:[])
  const target=draft??(mode==='sound'?n?.parts??[]:mode==='vowel'?assigned(vowel):[])
  const params={kind:'assign',note,mode,vowel,scope,target,manual,source}
  const stars=data.stars??[]
  const visible=morphs.map((name,i)=>({i,name})).filter(({name})=>(!fav||stars.includes(name))&&name.toLowerCase().includes(query.trim().toLowerCase()))
  return <div className="mouth-map">
    {mode!=='sound'&&<label className="speech-pick">{t('対象','Scope')}
      <select value={scope} onChange={e=>{setScope(e.target.value);edit(null)}}>
        {q&&<option value="current">{t('このセリフ','Current phrase')}</option>}
        <option value="all">{t('このモデルの全セリフ','All phrases on model')}</option>
        {mode==='vowel'&&<option value="future">{t('新規セリフの初期値','Future phrases')}</option>}
      </select>
    </label>}
    {mode==='vowel'&&<div className="vowel-map">{vowels.map((name,i)=>
      <button key={name} aria-pressed={i===vowel} onClick={()=>{vowelSet(i);edit(null)}}>
        <b>{name}</b><span className="text">{assigned(i).map(p=>p.name).join(' + ')||t('未設定','Unassigned')}</span>
      </button>)}</div>}
    {mode==='replace'&&<label className="speech-pick">{t('置換元','Find')}
      <select value={source} onChange={e=>setSource(e.target.value)}>{morphs.map((name,i)=><option key={i}>{name}</option>)}</select></label>}
    <h3>{mode==='replace'?t('置換先','Replace with'):t('モーフの組み合わせ','Morph weights')}</h3>
    {target.map((p,i)=><div className="strip" key={p.name}>
      <span className="text">{p.name}</span><span className="spring"/>
      <NumberBox label={p.name} min={1} max={100} disabled={disabled} v={p.percent}
        onSet={percent=>edit(target.map((v,j)=>j===i?{...v,percent}:v))}/>%<Btn icon="close" size={14} tip={t('除外','Remove')} disabled={disabled} onClick={()=>edit(target.filter((_,j)=>i!==j))}/>
    </div>)}
    <div className="strip">
      <SearchBox label={t('モーフの検索','Search morphs')} placeholder={t('全モーフから検索','Search all morphs')} value={query} change={search}/>
      <Btn tip={t('お気に入りだけ表示','Only favorites')} active={fav} icon="pin" onClick={()=>favorites(!fav)}/>
    </div>
    <div className="morph-palette">{visible.map(({name,i})=><div className="strip" key={i}>
      <button title={name} aria-pressed={target.some(p=>p.name===name)} disabled={disabled} onClick={()=>{
        edit(target.some(p=>p.name===name)?target.filter(p=>p.name!==name):[...target,{name,percent:100}])
      }}><span className="text">{name}</span></button>
      <Btn icon="pin" size={13} active={stars.includes(name)} tip={t('お気に入り','Favorite')} onClick={()=>action({kind:'star',index:i})}/>
    </div>)}</div>
    {mode!=='sound'&&scope!=='future'&&<label><input type="checkbox" checked={manual} onChange={e=>include(e.target.checked)}/>{t('個別に変更した音も含める','Include manual overrides')}</label>}
    <div className="strip">
      <Btn tip={t('編集前に戻す','Reset changes')} disabled={!draft} onClick={()=>edit(null)}>{t('リセット','Reset')}</Btn>
      <span className="spring"/>
      <Btn className="prominent" disabled={disabled||!target.length||!draft}
        tip={t('モーフを割り当てる','Apply morph selection')}
        onClick={async()=>{if(await action(params))edit(null)}}>{mode==='replace'?t('置換','Replace'):t('適用','Apply')}</Btn>
    </div>
    {scope==='all'&&<small className="faint">{t('固定した音を除く','Locked sounds are preserved')}</small>}
  </div>
}
