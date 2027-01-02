import {commandKey} from './platform'
import {navigation} from './store'
import {useState,useMemo,useEffect,useRef,useId,useLayoutEffect} from 'react'
import {Grip} from './Dock'
import {pane,clock,t,send,equal,fxDisabled,openFxEditor} from './store'
import type {Workspace} from './store'
import {SearchBox,Btn,NumberBox,Icon,Menu,Switch,divider} from './widgets'
import type {SymbolName} from './widgets'
import {RigDetails,createItems} from './Rig'
import {AimControl} from './TargetCamera'
import {CameraRigControl} from './CameraRig'
import {GazeControl} from './Gaze'
import {Parent} from './Attachment'
import {EasePanel,easeOpen} from './Curves'
import {BoneControls,editValue,pose} from './Handles'
import {ObjectPanel,Models,objectPanel,addAssetItems,importMotion} from './Objects'
import {Physics,Compass,physicsSection} from './Physics'
import {RecordButton} from './SceneTracks'
export function Scene({s}:{s:Workspace}){
  const [q,setQuery]=useState('')
  const [cursor,point]=useState<number|null>(null)
  const search=(value:string)=>{setQuery(value);point(null)}
  const listId=useId()
  const [filter,set]=useState('all')
  const {labels,index}=s.display
  const display=(i:number,select=false)=>send('displayFrame',{index:i,actor:s.actor,select},s.tab)
  const chooseFrame=(i:number)=>{
    if(i!==index)void display(i)
    search('');set('all')
    if(part.current)part.current.scrollTop=0
  }
  const memberCount=s.display.rows.filter(i=>s.treeRows[i]?.kind==='bone').length
  useEffect(()=>{search('');set('all')},[s.tab,s.actor,index])
  const [expanded,toggle]=useState(true)
  const [modelOpen,toggleModels]=useState(true)
  const part=useRef<HTMLDivElement>(null)
  const rows=useMemo(()=>{
    const normal=(v:string)=>v.normalize('NFKC').toLocaleLowerCase()
    const text=normal(q.trim())
    const list=index?s.display.rows.map(i=>s.treeRows[i]).filter(Boolean):s.treeRows.slice(3)
    return list.filter(r=>(filter==='all'||filter===r.kind||filter==='keyed'&&r.frames.length>0)
      &&(!text||normal(r.name).includes(text)||typeof r.target==='object'&&
        normal('Bone' in r.target?r.target.Bone[1]:'Face' in r.target?r.target.Face[1]:'').includes(text)))
  },[filter,q,s.treeRows,s.display,index])
  const searchBox=useRef<HTMLInputElement>(null)
  const selected=JSON.stringify(s.target)
  const chosen=useMemo(()=>rows.findIndex(r=>equal(r.target,s.target)),[rows,s.target])
  const typing=!!q.trim()
  const current=Math.min(cursor??(typing?0:Math.max(0,chosen)),rows.length-1)
  const rowId=(i:number)=>listId+'-track-'+i
  const reveal=(i:number)=>document.getElementById(rowId(i))?.scrollIntoView({block:'nearest'})
  const focusRow=(i:number)=>document.getElementById(rowId(i))?.focus()
  useLayoutEffect(()=>{
    if(expanded&&typing&&current>=0)reveal(current)
  },[current,q,filter,expanded])
  useEffect(()=>{
    if(expanded&&chosen>=0&&(!typing||!searchBox.current?.matches(':focus')))reveal(chosen)
  },[selected,chosen,typing,filter,expanded])
  const intent=navigation.use()
  const lastIntent=useRef(intent)
  useEffect(()=>{
    if(!intent||intent===lastIntent.current)return
    lastIntent.current=intent
    if(intent.action==='pickedBone'){
      toggle(true)
      if(chosen<0){search('');set('all')}
      else{point(null);requestAnimationFrame(()=>reveal(chosen))}
      return
    }
    if(intent.action!=='find'&&intent.action!=='morphs')return
    toggle(true)
    if(!s.dialogue){
      if(index)chooseFrame(0)
      else set('all')
      if(intent.action==='morphs'){search('');set('morph')}
    }
    requestAnimationFrame(()=>{searchBox.current?.focus();searchBox.current?.select()})
  },[intent])
  const render=(row:Workspace['treeRows'][number],n:number,track=false)=>{
    const active=!s.events.active&&equal(row.target,s.target)
    const bone=typeof row.target==='object'&&'Bone' in row.target?row.target.Bone[1]:null
    const included=!!bone&&s.handles.picked.includes(bone)
    return <button key={n} className={'scene-row '+row.kind} aria-current={active}
      {...(track?{id:rowId(n),role:'option',tabIndex:current===n?0:-1,'aria-selected':active||included,
        'data-candidate':typing&&current===n||undefined,'data-index':n}:{})}
      data-included={included||undefined}
      title={row.name} onClick={e=>{
        if(bone&&!s.dialogue&&(e.shiftKey||commandKey(e))){
          const list=rows.filter(row=>row.kind==='bone'),a=list.findIndex(r=>equal(r.target,s.target)),b=list.indexOf(row)
          const names=e.shiftKey&&a>=0&&b>=0?list.slice(Math.min(a,b),Math.max(a,b)+1).flatMap(r=>typeof r.target==='object'&&'Bone' in r.target?[r.target.Bone[1]]:[]):[bone]
          void pose('pick',{actor:s.actor,names,extend:e.shiftKey,toggle:commandKey(e)})
        }else void send('choose',{target:row.target})
      }}>
      <Icon name={row.kind} size={15}/><span className="text">{row.name}</span>
      {row.frames.length>0&&<span className="count" title={t('キー数','Keys')}>{row.frames.length}</span>}
    </button>
  }
  // All model rows may stay mounted for scrolling and keyboard search.
  // Selection on a frame, without a track change, leaves their DOM intact.
  const entries=useMemo(()=>rows.map((r,i)=>render(r,i,true)),[rows,current,typing,s.actor,s.target,!!s.events.active,s.handles.picked,!!s.dialogue,s.english])
  const showFx=s.fxAvailable&&s.project.active!==0
  const fxCount=s.sceneFx?1+(s.sceneFx.after?.length??0):0
  const addFx={label:t('MMEエフェクトを追加…','Add MME effect…'),disabled:fxDisabled(s),run:()=>openFxEditor(true)}
  return <section className="tree panel">
    <header className="heading"><Grip panel="scene"/>{t('シーン','Scene')}<span className="spring"/>
      <Menu className="scene-create" icon="plus" tip={t('シーンに追加','Add to scene')} items={[
        ...addAssetItems(),importMotion(),...(showFx?[addFx]:[]),
        '',...createItems(s)
      ]}>{t('追加','Add')}</Menu>
      <Btn tip={t('ファイルを開く  Ctrl＋O','Open file  Ctrl+O')} icon="open" onClick={()=>send('open')}/>
    </header>
    <div className="scene-wrap">
      {s.treeRows.slice(0,3).map((r,i)=>render(r,i))}
      {showFx&&<div className="scene-fx">
        <button type="button" id="scene-fx-edit" disabled={addFx.disabled} onClick={()=>openFxEditor()}
          title={t('MMEエフェクトの設定と適用順','MME effect settings and order')}>
          <Icon name="layers" size={15}/>
          <span className="text">MME<span>{t('エフェクト',' effects')}</span></span>
          {fxCount>0&&<span className="scene-fx-state" data-live={s.fxLive}>
            {fxCount}{t('件','')} · {s.fxLive?t('適用中','On'):t('停止中','Off')}
          </span>}
        </button>
        <Btn id="scene-fx-add" tip={addFx.label} disabled={addFx.disabled} icon="plus" size={13} onClick={addFx.run}>
          <span>{t('追加','Add')}</span>
        </Btn>
      </div>}
      <div className="models-heading">
        <button className="subhead" aria-expanded={modelOpen} title={t('モデルとアクセサリ','Models & accessories')} onClick={()=>toggleModels(!modelOpen)}>
          <Icon name={modelOpen?'down':'right'} size={13}/><span className="text">{t('モデルとアクセサリ','Models & accessories')}</span>
          <span className="count">{s.actors.length}</span>
        </button>
        <Btn tip={t('モデルを追加…','Add model…')} icon="plus" className="add-model" size={13} onClick={()=>send('openModels')}><span>{t('モデル','Model')}</span></Btn>
      </div>
      {modelOpen&&<Models s={s}/>}
    </div>
    {s.actors[s.actor]&&<>
      <button className="subhead" aria-expanded={expanded} title={s.actors[s.actor].name} onClick={()=>toggle(!expanded)}>
        <Icon name={expanded?'down':'right'} size={13}/><span className="text">{s.actors[s.actor].name}</span><span className="count">{typing&&rows.length>0?`${current+1} / ${rows.length}`:rows.length}</span></button>
      {expanded&&<>
        <div className="tree-filter">
          {labels.length>0&&!s.dialogue&&<div className="display-frame">
            <Menu tip={index?labels[index-1]||'#'+index:t('すべての表示枠','All display frames')} items={[
              {label:t('すべての表示枠','All display frames'),checked:!index,run:()=>chooseFrame(0)},'',
              ...labels.map((label,i)=>({label:label||'#'+(i+1),checked:index===i+1,run:()=>chooseFrame(i+1)}))
            ]}><span className="text">{index?labels[index-1]||'#'+index:t('表示枠・すべて','All display frames')}</span></Menu>
            <Btn tip={t('前の表示枠','Previous display frame')} icon="left" onClick={()=>chooseFrame(index?index-1:labels.length)}/>
            <Btn tip={t('次の表示枠','Next display frame')} icon="right" onClick={()=>chooseFrame((index+1)%(labels.length+1))}/>
            <Btn disabled={!memberCount} tip={t('枠内の全ボーンを選択','Select all bones in this display frame')+'  ·  '+memberCount}
              onClick={()=>display(index,true)}>{t('枠内選択','Select')}</Btn>
          </div>}
          <div className="morph-search">
          <SearchBox field={searchBox} label={t('ボーン・モーフを検索','Find a bone or morph')} value={q} change={search}
            suggestions={{id:listId,active:rows.length?rowId(current):undefined,
              move:step=>{if(!typing&&chosen<0)focusRow(step===1?0:rows.length-1)
                else{const i=Math.min(rows.length-1,Math.max(0,current+step));if(typing)point(i);else focusRow(i)}}}}
            onEnter={rows[current]?()=>{focusRow(current);void send('choose',{target:rows[current].target})}:undefined}/>
          {!!s.actors[s.actor].morphs&&<Btn icon="grid" className="open-morph-gallery" aria-haspopup="dialog"
            disabled={!!s.library||!!s.shelf||s.compositeOpen} tip={t('モーフのサムネイル…','Morph thumbnails…')}
            onClick={()=>pane.set('morph-gallery')}/>}
          </div>
          <Switch options={[[ 'all',t('すべて','All')],['bone',t('ボーン','Bones')],['morph',t('モーフ','Morphs')],['keyed',t('キーあり','Keyed')]]} value={filter} change={value=>{set(value);point(null)}}/>
        </div>
        <div className="track-list" ref={part} id={listId} role="listbox" aria-multiselectable={!s.dialogue} aria-label={t('ボーンとモーフ','Bones and morphs')}
          onFocus={e=>{if(e.target instanceof HTMLButtonElement)point(Number(e.target.dataset.index))}}
          onBlur={e=>{if(!typing&&!e.currentTarget.contains(e.relatedTarget as Node|null))point(null)}}
          onKeyDown={e=>{
            if(commandKey(e)||e.altKey||e.shiftKey||e.nativeEvent.isComposing||!(e.target instanceof HTMLButtonElement))return
            const from=Number(e.target.dataset.index)
            const next=e.key==='Home'?0:e.key==='End'?rows.length-1:e.key==='ArrowUp'?from-1:e.key==='ArrowDown'?from+1:null
            if(next===null&&e.key!=='Escape')return
            e.preventDefault();e.stopPropagation()
            if(next===null){searchBox.current?.focus();searchBox.current?.select()}
            else focusRow(Math.max(0,Math.min(next,rows.length-1)))
          }}>
          {entries}{!rows.length&&<p role="status" className="empty">{t('該当する項目なし','No matches')}</p>}
        </div>
      </>}
    </>}
  </section>
}

export function Inspector({s}:{s:Workspace}){
  const tick=clock.use()
  const [byteColor,displayBytes]=useState(false)
  const curves=easeOpen.use()
  const modelOpen=objectPanel.use()
  useEffect(()=>{if(curves)objectPanel.set(false)},[curves])
  const physics=physicsSection.use()
  useEffect(()=>{if(physics){objectPanel.set(false);easeOpen.set(false)}},[physics])
  useEffect(()=>{if(curves||modelOpen)physicsSection.set(null)},[curves,modelOpen])
  const kind=s.rows.find(r=>equal(r.target,s.target))?.kind??'camera'
  const shape=kind==='morph',light=kind==='light',wind=kind==='wind',camera=kind==='camera'
  const type=s.rig.lights[s.rig.light]?.kind
  const groups=shape?[[t('モーフ','Morph'),0,1] as const]:
    [[light&&type==='Point'?t('位置','Position'):light||wind?t('方向','Direction'):camera?t('注視点','Target'):t('移動','Position'),0,3] as const,
    [wind?t('風','Wind'):light?t('色','Color'):t('回転  °','Rotation  °'),3,wind?4:6] as const,
    [camera?t('レンズ','Lens'):t('表示','Display'),6,8] as const]
  const frame=Math.floor(tick.at)
  const registered=s.graph.some(k=>k.f===frame)
  return <section className="inspector panel">
    <header className="heading inspector-head"><Grip panel="properties"/><Switch options={[[ 'properties',t('プロパティ','Properties')],['curves',t('補間','Curves')],...(s.object?[[ 'model',t('モデル','Model')] as [string,string]]:[]),['physics',t('物理','Physics')]]} value={physics?'physics':curves?'curves':modelOpen&&s.object?'model':'properties'}
        change={v=>{easeOpen.set(v==='curves');objectPanel.set(v==='model');physicsSection.set(v==='physics'?'options':null)}}/><span className="spring"/>
      <span className="faint">{frame} F</span>
    </header>
    {physics?<Physics key={s.tab+physics} part={physics} s={s}/>:curves?<EasePanel s={s}/>:modelOpen&&s.object?<ObjectPanel key={s.tab+'-'+s.actor} s={s} o={s.object}/>:<div className="ins-content">
      <div className="ins-title"><Icon name={kind}/><strong className="text" title={s.title}>{s.title}</strong>
        <span className="spring"/>
        {s.events.active?
          <Btn icon="diamond" className="key-action" tip={t('このプロパティのトラックだけにキーを登録','Key only this property track')}
            onClick={()=>send('key',{axis:s.axis},s.tab)}>{t('この行のみ','This row only')}</Btn>:
          <RecordButton s={s}/>}</div>
      {kind==='bone'&&!s.dialogue&&<BoneControls key={'bone-'+s.tab+'-'+s.actor} s={s}/>}
      {(kind==='bone'||shape)&&!s.dialogue&&<GazeControl key={'gaze-'+s.tab+'-'+s.actor} s={s}/>}
      {(light||camera)&&<RigDetails s={s} light={light} frame={frame}/>}
      {camera&&<AimControl key={'aim-'+s.tab+'-'+s.rig.camera} s={s}/>}
      {camera&&<CameraRigControl key={'rig-'+s.tab+'-'+s.rig.camera} s={s} frame={frame}/>}
      {s.attachment&&!s.dialogue&&<Parent s={s}/>}
      {groups.map(([label,from,to])=>from<s.labels.length&&!(light&&type==='Ambient'&&from===0)&&<details open key={from}>
        <summary>{label}</summary>
        {light&&from===3&&<div className="strip"><span className="spring"/><Switch value={byteColor?'byte':'ratio'} options={[['ratio','0 – 1'],['byte','0 – 255']]} change={id=>displayBytes(id==='byte')}/></div>}
        <div className="axis-group">{s.labels.slice(from,to).map((name,n)=>{
          const axis=from+n
          const v=tick.values[axis]??0
          const xyz=to-from===3&&!light||light&&from===0
          const rgb=light&&from===3
          const short=xyz?'XYZ'[n]:rgb?'RGB'[n]:name
          const fov=camera&&axis===7
          const byte=rgb&&byteColor
          const min=fov?1:shape||rgb?0:-1e6,max=fov?179:byte?255:shape||rgb?1:1e6
          return <div key={axis} className={'axis '+(xyz||rgb?'ch'+n:'')} aria-current={s.axis===axis}>
            <button title={name} onClick={()=>send('choose',{target:s.target,axis})}>{short}</button>
            {(shape||rgb||camera&&axis===7)&&<input aria-label={name} type="range" value={v} min={camera?1:0} max={camera?179:1} step={camera?1:.01}
              onChange={e=>send('property',{target:s.target,axis,value:Number(e.target.value)})}/>}
            <NumberBox label={name} v={byte?Math.round(v*255):v} step={byte?1:shape||rgb?.01:.1} precision={byte?0:3} min={min} max={max} onSet={value=>editValue(s,axis,byte?value/255:value)}/>
            <Btn tip={s.title+' · '+name+'　'+t('プロパティのキーを登録','Key property track')} size={14} icon="diamond" solid={registered} className={registered?'has-key':''} onClick={()=>send('key',{axis})}/>
          </div>
        })}</div>
        {shape&&<button onClick={()=>pane.set('batch')}>{t('表情キーの一括編集…','Batch edit morph keys…')}</button>}
        {from===0&&(light&&type==='Directional'||wind)&&<Compass s={s} kind={wind?'wind':'light'} vector={tick.values.slice(0,3)}/>}
      </details>)}
      {!camera&&!light&&!wind&&s.actors[s.actor]&&<details open className="model-info"><summary>{t('モデル情報','Model details')}</summary>
        <dl>{([[t('名前','Name'),'name'],[t('ボーン','Bones'),'bones'],[t('モーフ','Morphs'),'morphs'],[t('材質','Materials'),'materials'],[t('頂点','Vertices'),'vertices']] as const).map(([k,v])=>
          <div key={v}><dt>{k}</dt><dd>{s.actors[s.actor][v].toLocaleString()}</dd></div>)}</dl>
      </details>}
    </div>}
  </section>
}
