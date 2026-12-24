import {commandKey} from './platform'
import {selectRow,rowTip} from './ClipTracks'
import {pose} from './Handles'
import type {MenuItem} from './widgets'
import {send,t,equal} from './store'
import type {Workspace,EventTrack} from './store'
import {Btn,Icon,Menu,NumberBox,Switch} from './widgets'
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

export function RecordButton({s}:{s:Workspace}){
  const {armed,choices,active}=s.events
  const picked=!active&&typeof s.target==='object'&&'Bone' in s.target?s.handles.picked.length:0
  const label=armed>1?t(armed+' 行を登録','Key '+armed+' rows'):picked>1?t(picked+' 本を登録','Key '+picked+' bones'):t('キー登録','Set key')
  const target=armed>1?choices.filter(c=>c.active||c.owner).map(c=>c.label).join(' / '):
    active?s.events.rows.find(r=>equal(r.target,active))?.name:picked>1?t('選択ボーン','Selected bones'):s.title
  return <Btn tip={label+'　'+(target??'')+'  Enter'} icon="key" className="key-action record-now" onClick={()=>send('recordRow',{},s.tab)}>{label}</Btn>
}

export function RecordTools({s}:{s:Workspace}){
  const {choices,armed}=s.events
  const pending=s.flags.pending
  const multiple=typeof s.target==='object'&&'Bone' in s.target&&s.handles.picked.length>1&&!s.events.active

  const items:MenuItem[]=[]
  if(pending){
    items.push(t('未登録の編集','Pending changes')+'　'+pending,
      {label:t('すべて登録','Set all keys'),shortcut:'Ctrl+Enter',run:()=>send('recordAll')},
      {label:t('変更を取り消す','Discard changes'),run:()=>send('discard')})
  }
  if(multiple){
    if(items.length)items.push('')
    items.push({label:t('選択したボーンを登録','Key selected bones')+'　'+s.handles.picked.length,run:()=>pose('record')})
  }
  if(choices.length){
    if(items.length)items.push('')
    items.push(t('同時に登録','Record together'),
      ...choices.map(o=>({label:o.label,checked:o.active,disabled:o.owner,run:()=>send('arm',{target:o.id})})),
      '',{label:t('追加選択を解除','Clear additional tracks'),disabled:armed<=1,run:()=>send('arm',{target:null})})
  }
  const tip=pending?t('未登録の編集','Pending changes')+' '+pending:
    multiple?t('選択したボーンを登録','Key selected bones'):
    choices.length?t('同時にキーを登録するトラック','Key additional tracks together'):t('登録する行は選択中の1行のみ','Only the active track is available')
  return <>
    <RecordButton s={s}/>
    <Menu className={'record-options'+(pending?' key-action':'')} tip={tip} disabled={!items.length}
      arrow={pending<10} items={items}>{pending>0?<span>{pending>99?'99+':pending}</span>:null}</Menu>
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
