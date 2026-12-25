import {commandKey} from './platform'
import {useRef,useState,useLayoutEffect} from 'react'
import {createPortal} from 'react-dom'
import {composing} from './typing'
import {selectRow,rowTip} from './ClipTracks'
import {pose} from './Handles'
import type {MenuItem} from './widgets'
import {send,t,equal,pane} from './store'
import type {Workspace,EventTrack} from './store'
import {Btn,SearchBox,Icon,Menu,NumberBox,Switch} from './widgets'
import {physicsSection} from './Physics'
import {item,showObject} from './Objects'

export function EventName({r,s}:{r:EventTrack,s:Workspace}){
  const here=!!s.events.active&&equal(r.target,s.events.active)
  const has=r.frames.includes(s.tick.at)
  const icon=r.target==='Gravity'?'down':r.target==='Shadow'?'half':'visible'
  const choose=()=>send('choose',{target:r.target})
  return <div className="track-row" aria-current={here}>
    <button title={r.name+'　'+t('行を選択して設定を表示','Select the row to edit settings')+'\n'+rowTip()}
      onContextMenu={e=>{e.preventDefault();void selectRow(r,e.shiftKey)}} onClick={e=>commandKey(e)?selectRow(r,true):choose()}>
      <Icon name={icon} size={14}/>
      <span className="text">{r.name}</span><span className="spring"/>
      <span className="count">{r.frames.length||''}</span>
    </button>
    <Btn icon="diamond" solid={has} className="reveal-graph" active={has} tip={r.name+'　'+t('現在のフレームにキーを登録','Key this track at the current frame')}
      onClick={()=>send('recordEvent',{target:r.target})}/>
  </div>
}

export function RecordButton({s,close}:{s:Workspace,close?:()=>void}){
  const {armed,choices,active}=s.events
  const picked=!active&&typeof s.target==='object'&&'Bone' in s.target?s.handles.picked.length:0
  const label=armed>1?t(armed+' 行を登録','Key '+armed+' tracks'):picked>1?t(picked+' 本を登録','Key '+picked+' bones'):t('キー登録','Set key')
  const target=armed>1?choices.filter(c=>c.active||c.owner).map(c=>c.label).join(' / '):
    active?s.events.rows.find(r=>equal(r.target,active))?.name:picked>1?t('選択ボーン','Selected bones'):s.title
  return <Btn tip={label+'　'+(target??'')+(close?'':'  Enter')} icon="key" className="key-action record-now" aria-live={close?'polite':undefined} onClick={()=>{close?.();void send('recordRow',{},s.tab)}}>{label}</Btn>
}

function RecordingTargets({s,anchor,actions,close}:{
  s:Workspace,anchor:HTMLButtonElement,actions:MenuItem[],close:()=>void
}){
  const {choices,armed}=s.events
  const [query,setQuery]=useState('')
  const dialog=useRef<HTMLDialogElement>(null)
  const input=useRef<HTMLInputElement>(null)
  const needle=query.normalize('NFKC').trim().toLowerCase()
  const owner=choices.find(c=>c.owner)
  const matches=choices.filter(c=>!c.owner&&c.label.normalize('NFKC').toLowerCase().includes(needle))
  useLayoutEffect(()=>{
    const el=dialog.current!
    const place=()=>{
      const box=anchor.getBoundingClientRect()
      const above=Math.min(innerHeight,box.top)-10,below=innerHeight-Math.max(0,box.bottom)-10
      const up=above>below
      el.style.maxHeight=Math.max(0,up?above:below)+'px'
      el.style.left=Math.max(4,Math.min(box.left,innerWidth-el.offsetWidth-4))+'px'
      el.style.top=up?'auto':Math.max(4,box.bottom+4)+'px'
      el.style.bottom=up?Math.max(4,innerHeight-box.top+4)+'px':'auto'
      // The list can shrink without a focus change. Keep the whole label visible.
      el.querySelector('.record-choices label:focus-within')
        ?.scrollIntoView({block:'nearest',inline:'nearest'})
    }
    el.showModal()
    place()
    const initial=input.current??el.querySelector<HTMLInputElement>('.record-choices input')
    initial?.focus({preventScroll:true})
    // Dock layout and command-strip scroll buttons settle after a window resize.
    // Reposition on layout changes, never on every playback tick.
    let frame=0
    const observer=new ResizeObserver(()=>{
      cancelAnimationFrame(frame)
      frame=requestAnimationFrame(place)
    })
    for(const node of [document.documentElement,anchor.closest('.tl-main'),anchor.closest('.command-window')]){
      if(node)observer.observe(node)
    }
    return ()=>{
      observer.disconnect()
      cancelAnimationFrame(frame)
      el.close()
      // A pointer click in WebKit need not focus the opener before showModal().
      if(anchor.isConnected&&!anchor.disabled)anchor.focus({preventScroll:true})
    }
  },[anchor])
  const title=t('同時にキーを登録','Set keys on multiple tracks')
  return createPortal(<dialog ref={dialog} className="record-picker" role="dialog" aria-label={title}
    onClick={e=>{
      if(e.target!==e.currentTarget)return
      const r=e.currentTarget.getBoundingClientRect()
      if(e.clientX<r.left||e.clientX>r.right||e.clientY<r.top||e.clientY>r.bottom)close()
    }}
    onCancel={e=>{e.preventDefault();close()}} onWheel={e=>e.stopPropagation()}
    onKeyDown={e=>{
      e.stopPropagation()
      if(e.defaultPrevented||composing(e)||commandKey(e)||e.altKey||e.shiftKey)return
      if(e.key==='Escape'){e.preventDefault();close();return}
      const field=e.target===input.current
      const checks=Array.from(e.currentTarget.querySelectorAll<HTMLInputElement>('.record-choices input'))
      const index=checks.indexOf(e.target as HTMLInputElement)
      if(!field&&index<0)return
      if(e.key==='Enter'){
        e.preventDefault()
        if(index>=0)checks[index].click()
        else if(checks.length===1)checks[0].click()
        else checks[0]?.focus()
        return
      }
      const next=e.key==='ArrowDown'?index+1:e.key==='ArrowUp'?(field?checks.length-1:index-1):
        !field&&e.key==='Home'?0:!field&&e.key==='End'?checks.length-1:null
      if(next==null)return
      e.preventDefault()
      if(next<0)input.current?.focus()
      else checks[next]?.focus()
    }}>
    <header><strong>{title}</strong><span className="spring"/>
      <Btn icon="close" tip={t('閉じる  Esc','Close  Esc')} onClick={close}/></header>
    {actions.length>0&&<div className="pending-keys">{actions.map((item,i)=>typeof item==='string'?
      item&&<span key={i}>{item}</span>:<Btn key={i} tip={item.label} disabled={item.disabled}
        onClick={()=>{close();item.run()}}>{item.label}</Btn>)}</div>}
    {owner&&<div className="record-owner"><span>{t('現在の行','Current track')}</span>
      <strong className="text" title={owner.label}>{owner.label}</strong></div>}
    {choices.length>9&&<SearchBox label={t('追加する行を検索','Find tracks to add')} value={query}
      field={input} change={setQuery} onEmptyEscape={close}/>}
    <div className="record-choices" role="group" aria-label={t('追加する行','Additional tracks')}>
      {matches.map(c=><label key={JSON.stringify(c.id)}>
        <input type="checkbox" checked={c.active} onChange={()=>send('arm',{target:c.id},s.tab)}/>
        <span className="text" title={c.label}>{c.label}</span>
      </label>)}
      {!matches.length&&<p className="empty" role="status">{t('該当する行がありません','No matching tracks')}</p>}
    </div>
    <footer>
      <Btn tip={t('追加した行の選択を解除','Clear additional tracks')} disabled={armed<=1}
        onClick={()=>send('arm',{target:null},s.tab)}>{t('追加選択を解除','Clear selection')}</Btn>
      <span className="spring"/>
      <RecordButton s={s} close={close}/>
    </footer>
  </dialog>,document.body)
}

export function RecordTools({s}:{s:Workspace}){
  const {choices}=s.events
  const [anchor,setAnchor]=useState<HTMLButtonElement|null>(null)
  const pending=s.flags.pending
  const multiple=typeof s.target==='object'&&'Bone' in s.target&&s.handles.picked.length>1&&!s.events.active

  const items:MenuItem[]=[]
  const review=t('未登録の変更を確認','Review pending changes')+' ('+pending+')'
  if(pending){
    items.push({label:review+'…',run:()=>pane.set('pending-keys')},
      {label:t('未登録のボーンを選択','Select pending bones'),shortcut:s.prefs.mmdKeys?'S':undefined,
        disabled:!s.handles.drafts,run:()=>pose('select',{mode:'draft'},s.tab)},
      {label:t('すべて登録','Set all keys'),shortcut:'Ctrl+Enter',run:()=>send('recordAll',{},s.tab)})
  }
  if(multiple){
    if(items.length)items.push('')
    items.push({label:t('選択したボーンを登録','Key selected bones')+'　'+s.handles.picked.length,run:()=>pose('record')})
  }
  const tip=pending?t('キー登録のオプション','Keying options'):
    multiple?t('選択したボーンを登録','Key selected bones'):
    choices.length?t('同時にキーを登録する行を選択','Choose additional tracks to key'):t('現在は選択中の行だけにキーを登録できます。','You can set a key only on the selected track.')
  return <>
    <RecordButton s={s}/>
    {pending>0&&<Btn className="review-count key-action" tip={review} aria-haspopup="dialog"
      onClick={()=>pane.set('pending-keys')}>{pending}</Btn>}
    {choices.length?<Btn tip={tip} className="record-options" aria-haspopup="dialog"
      aria-expanded={!!anchor} onClick={e=>setAnchor(e.currentTarget)}>
      <Icon name="down" size={12}/>
    </Btn>:
    <Menu className="record-options" tip={tip} disabled={!items.length} items={items}/>}
    {!!choices.length&&anchor&&<RecordingTargets s={s} anchor={anchor} actions={items} close={()=>setAnchor(null)}/>}
  </>
}

export function EventTools({s}:{s:Workspace}){
  const {active,shadow}=s.events
  if(active==='Shadow')return <>
    <strong>{t('セルフ影','Self shadow')}</strong>
    <Switch value={String(shadow.mode)} change={mode=>send('shadowKey',{mode:Number(mode)})} options={[
      ['0',t('なし','None')],['1',t('モード1','Mode 1')],['2',t('モード2','Mode 2')]
    ]}/>
    <span>{t('範囲','Range')}</span>
    <NumberBox label={t('セルフ影の範囲をキーに登録','Key the shadow range')} min={0} max={10000} v={shadow.range}
      onSet={range=>send('shadowKey',{range})}/>
    {s.shadows!=='scene'&&<Btn tip={t('シーン設定でセルフ影を確認','Preview scene shadows')} onClick={()=>send('shadows',{style:'scene'})}>
      {t('シーンの影を表示','Use scene shadows')}</Btn>}
  </>
  if(active==='Gravity')return <>
    <strong>{t('重力','Gravity')}</strong>
    <span>{t('加速度','Acceleration')}　{s.forces.gravity.power.toFixed(2)}</span>
    <Btn icon="settings" tip={t('重力の向きと強さ、適用モデルを変更','Gravity direction, strength and model exclusions')}
      onClick={()=>physicsSection.set('gravity')}>{t('重力設定','Gravity settings')}</Btn>
  </>
  const obj=s.object
  if(!active||!obj)return null
  return <>
    <Btn tip={t('モデルの表示状態を現在のフレームに登録','Key model visibility at this frame')} active={obj.visible}
      icon={obj.visible?'visible':'hidden'} onClick={()=>item(s,'visible')}>{t('モデル表示','Visible')}</Btn>
    {obj.ik.length>0&&<Menu tip={t('IKの有効・無効をキーに登録','Key IK switches')} items={[
      {label:t('すべて有効','Enable all'),run:()=>item(s,'ik',{on:true})},
      {label:t('すべて無効','Disable all'),run:()=>item(s,'ik',{on:false})},'',
      ...obj.ik.map(([index,name,on])=>({label:name,checked:on,run:()=>item(s,'ik',{index,on:!on})}))
    ]}>IK　{obj.ik.filter(k=>k[2]).length} / {obj.ik.length}</Menu>}
    <Btn icon="settings" tip={t('表示とIKを詳しく編集','Edit visibility and IK')} onClick={showObject}>{t('表示とIK','Visibility and IK')}</Btn>
  </>
}
