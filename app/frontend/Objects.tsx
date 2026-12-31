import {useLayoutEffect,useRef,useState} from 'react'
import {shared,pane,clock,t,send,scratch} from './store'
import type {Workspace,Args} from './store'
import {Btn,NumberBox,Switch,Icon} from './widgets'
import type {Entry,MenuItem} from './widgets'
import {easeOpen} from './Curves'
import {enlarged} from './Dock'
import {composing} from './typing'
import './objects.css'
import {openPmd} from './Pmd'

type Surface={edges:boolean,all_edges:boolean,width:number,fixed_width:boolean,width_px:number,line_color:number|null,textures:boolean,highlights:boolean,
  toon:boolean,sphere_maps:boolean,additive:boolean}
export type Info={actor:number,version:string,opacity:number,soloSelection:boolean,visible:boolean,all:boolean,cast?:boolean,linkColor:boolean,surface:Surface,line:number,
  drawing:number[],computing:number[],frames:number[],ik:[number,string,boolean][]}
export const objectPanel=shared<boolean|'outline'>('objects',false)
export const item=(s:Workspace,cmd:string,data:Args={})=>send('object',{actor:s.actor,command:{cmd,...data}},s.tab)
export const showObject=()=>{easeOpen.set(false);objectPanel.set(true)}

export function outlineItem(s:Workspace):Entry{
  return {label:t('エッジの太さと色','Outline width and color'),
    keywords:'輪郭線 エッジ色 指定色 倍率 太さ固定 edge color outline width hex',
    disabled:!s.object||s.project.active===0||s.compositeOpen||!!s.dialogue||!!s.library,
    run:async()=>{
      if(s.shelf&&!await scratch(s,'close'))return
      if(enlarged.get()!=='properties')enlarged.set(null)
      easeOpen.set(false)
      objectPanel.set('outline')
      if(s.prefs.layout.detached.includes('properties'))await send('layout',{change:{kind:'focus',panel:'properties'}},null)
    }}
}

export function addAssetItems():MenuItem[]{
  return [
    {label:t('モデルを追加…','Add model…'),keywords:'PMX PMD モデル 読み込み import model',icon:'model',run:()=>send('openModels')},
    {label:t('アクセサリを追加…','Add accessory…'),keywords:'.x VAC アクセサリー ステージ 読み込み import accessory stage',icon:'accessory',run:()=>send('openAccessories')},
  ]
}

export function importMotion(assembling=false):Entry{
  return {label:t('モーションを読み込む（VMD）…','Import motion (VMD)…'),icon:'clip',shortcut:'Ctrl+I',
    keywords:'モーション カメラ 読み込み プレビュー motion camera import preview VMD',disabled:assembling,run:()=>send('pickMotion')}
}

export function assignMotion(s:Workspace){
  return {label:t('モーションの割り当て…','Assign motion…'),disabled:!s.object||!!s.dialogue||!!s.library||!!s.actors[s.actor]?.accessory,run:()=>pane.set('assign')}
}
export function modelMenu(s:Workspace):MenuItem[]{
  const disabled=!s.object||!!s.dialogue||!!s.library
  return [
    {label:t('素材情報…','Asset information…'),disabled:!s.object,run:()=>pane.set('notes-info')},
    {label:t('差し替え…','Replace asset…'),disabled,run:()=>send('changeModel')},
    {label:t('すべてのテクスチャを再読み込み','Reload all textures'),keywords:'テクスチャ 更新 スフィアマップ toon texture refresh',disabled:!s.actors.length||s.quality.busy||!s.preview.ready||!!s.dialogue||!!s.library,run:()=>send('quality',{change:{kind:'reloadTextures'}},s.tab)},
    {label:t('PMD編集・複製保存…','Edit PMD and save a copy…'),disabled:disabled||!s.actors[s.actor]?.pmd,run:openPmd},
    '',
    {label:t('モデルとアクセサリの設定','Model and accessory settings'),icon:'model',disabled,run:async()=>{if(!s.shelf||await scratch(s,'close'))showObject()}},
    outlineItem(s),
    t('モデルの表示','Model visibility'),
    {label:t('選択に合わせて単独表示','Solo follows selection'),checked:s.object?.soloSelection??false,disabled,run:()=>item(s,'soloSelection')},
    {label:t('このモデルだけを表示','Only this model in work view'),disabled,run:()=>item(s,'hide',{index:s.actor,solo:true})},
    {label:t('操作ビューですべて表示','Unhide all in work view'),disabled:!!s.dialogue||(!s.actors.some(a=>a.hidden)&&!s.object?.soloSelection&&s.object?.opacity===1),run:()=>item(s,'hide',{solo:false})},
    {label:t('選択モデルを半透明で表示','Dim selected model'),shortcut:'V',disabled,checked:s.object?.opacity===.45,run:()=>item(s,'fade',{full:false})},
    {label:t('選択モデルを透明にしてボーンを表示','Show only selected skeleton'),shortcut:'Shift+V',disabled,checked:s.object?.opacity===0,
      run:async()=>{if(await item(s,'fade',{full:true})&&s.object?.opacity!==0)await send('handles',{command:{cmd:'tool',bones:true}},s.tab)}}
  ]
}
export function Models({s}:{s:Workspace}){
  const list=useRef<HTMLDivElement>(null)
  useLayoutEffect(()=>{
    list.current?.querySelector('[aria-current="true"]')?.scrollIntoView({block:'nearest'})
  },[s.tab,s.actor,s.actors.length])
  return <div className="model-list" ref={list}>{s.actors.map(a=><div className="actor-row" key={a.index}>
    <button aria-current={s.actor===a.index} data-context={s.actor===a.index&&!(typeof s.target==='object'&&'Accessory' in s.target&&s.target.Accessory===a.index&&!s.events.active)}
      className="scene-row actor" title={s.actor===a.index?t('表示対象　','Active model · ')+a.name:a.name} onClick={()=>send('actor',{index:a.index})}>
      <Icon name={a.accessory?'accessory':'model'} size={15}/><span className="text">{a.index+1} · {a.name}</span>
    </button>
    <Btn icon={a.hidden?'hidden':'visible'} size={14} active={a.hidden} tip={a.name+'　'+(a.hidden?t('操作ビューに表示','Show in work view'):t('操作ビューで非表示','Hide in work view'))}
      onClick={()=>item(s,'hide',{index:a.index,solo:false})}/>
  </div>)}</div>
}
function EdgeColor({color,onSet}:{color:number,onSet:(value:number)=>void}){
  const [draft,setDraft]=useState<string|null>(null)
  const cancel=useRef(false)
  const hex='#'+color.toString(16).padStart(6,'0').toUpperCase()
  const label=t('エッジ色のカラーコード','Outline color code')
  const digits=draft?.trim().replace(/^#/,'')
  const valid=digits!=null&&/^[0-9a-f]{6}$/i.test(digits)
  return <div className="edge-code">
    <input className="color-swatch" type="color" aria-label={t('エッジ色を選択','Choose outline color')}
      title={t('エッジ色を選択','Choose outline color')} value={hex}
      onChange={e=>onSet(Number.parseInt(e.target.value.slice(1),16))}/>
    <input type="text" spellCheck={false} aria-label={label} title={label+'  #RRGGBB'} value={draft??hex}
      aria-invalid={draft!==null&&!valid} onChange={e=>setDraft(e.target.value)}
      onFocus={e=>{cancel.current=false;e.currentTarget.select()}}
      onBlur={()=>{
        if(!cancel.current&&valid)onSet(Number.parseInt(digits,16))
        setDraft(null)
      }}
      onKeyDown={e=>{
        if(composing(e))return
        if(e.key==='Escape'){cancel.current=true;e.currentTarget.blur()}
        if(e.key==='Enter'&&(draft===null||valid))e.currentTarget.blur()
      }}/>
  </div>
}
function Materials({s,o}:{s:Workspace,o:Info}){
  const f=o.surface
  const update=(patch:Partial<Surface>)=>item(s,'surface',{data:{...f,...patch}})
  const request=objectPanel.use()==='outline'
  const section=useRef<HTMLDetailsElement>(null)
  useLayoutEffect(()=>{
    if(!request||!section.current)return
    section.current.open=true
    section.current.scrollIntoView({block:'start'})
    section.current.querySelector('summary')?.focus({preventScroll:true})
    objectPanel.set(true)
  },[request])
  return <details open ref={section} className="material-settings">
    <summary>{t('材質とエッジ','Materials & outlines')}</summary>
    <div className="asset-grid">
      {!s.drawing.edges&&<button onClick={()=>send('edges')}>{t('シーンの輪郭線を表示','Show scene outlines')}</button>}
      <Switch value={f.edges?f.all_edges?'all':'parts':'none'} change={v=>update({edges:v!=='none',all_edges:v==='all'})}
        options={[[ 'none',t('輪郭なし','None')],['parts',t('材質ごと','Material')],['all',t('全材質','All')]]}/>
      <fieldset className="edge-controls" disabled={!f.edges}>
        <Switch value={f.fixed_width?'fixed':'model'} change={v=>update({fixed_width:v==='fixed'})}
          options={[['model',t('モデル基準','Model scale')],['fixed',t('太さ固定','Fixed pixels')]]}/>
        <div className="material-line">
          <span>{t('エッジの太さ','Outline width')}</span>
          {f.fixed_width
            ?<NumberBox key="fixed" label={t('出力時のエッジの太さ（px）','Outline width in output pixels')} v={f.width_px} min={0} max={32} precision={1} step={.1} disabled={!f.edges} onSet={width_px=>update({width_px})}/>
            :<NumberBox key="model" label={t('エッジの太さの倍率','Outline scale')} v={f.width} min={0} max={100} precision={2} step={.1} disabled={!f.edges} onSet={width=>update({width})}/>}
          <span>{f.fixed_width?'px':t('倍','×')}</span>
        </div>
        <div className="material-line edge-source">
          <span>{t('エッジ色','Outline color')}</span>
          <Switch label={t('エッジ色','Outline color')} value={f.line_color==null?'material':'custom'}
            change={v=>update({line_color:v==='custom'?o.line:null})}
            options={[['material',t('材質色','Material')],['custom',t('指定色','Custom')]]}/>
        </div>
        {f.line_color!=null&&<EdgeColor color={f.line_color} onSet={line_color=>update({line_color})}/>}
      </fieldset>
      <div className="asset-options">
        {([['textures',t('テクスチャ','Textures')],['toon',t('トゥーン','Toon')],['sphere_maps',t('スフィアマップ','Sphere maps')],
          ['highlights',t('ハイライト','Highlights')],['additive',t('加算合成','Additive')]] as const).map(([k,label])=>
          <label key={k}><input type="checkbox" checked={f[k]} onChange={e=>update({[k]:e.target.checked})}/>{label}</label>)}
      </div>
      <div className="asset-line">
        {o.linkColor&&<Btn tip={t('この輪郭色をシーン内のすべてのPMDに適用','Apply this outline color to all PMDs')} onClick={()=>item(s,'pmdColor')}>{t('全PMDに同じ色','Match PMD colors')}</Btn>}
        <span className="spring"/><button onClick={()=>item(s,'surface')}>{t('材質を初期化','Reset materials')}</button>
      </div>
    </div>
  </details>
}
function Sequence({s,o}:{s:Workspace,o:Info}){
  const [coord,change]=useState('draw')
  const [picked,select]=useState(o.actor)
  const compute=coord==='compute'
  const list=compute?o.computing:o.drawing
  const index=list.includes(picked)?picked:list[0]
  const at=list.indexOf(index)
  return <details>
    <summary>{t('描画順と計算順','Rendering and evaluation order')}</summary>
    <div className="asset-grid">
      <Switch value={coord} change={change} options={[[ 'draw',t('描画順','Draw')],['compute',t('計算順','Evaluate')]]}/>
      <div className="sort-rows">{list.map((n,i)=>
        <button className="scene-row" key={n} aria-current={n===index} onClick={()=>select(n)} title={s.actors[n].name}>
          <span className="faint">{i+1}</span><span className="text">{s.actors[n].name}</span>
        </button>)}</div>
      <div className="asset-line">
        <Btn icon="up" disabled={at<=0} tip={t('1つ上へ','Move up')} onClick={()=>item(s,'sort',{compute,index,step:-1})}>{t('上へ','Up')}</Btn>
        <Btn icon="down" disabled={at<0||at>=list.length-1} tip={t('1つ下へ','Move down')} onClick={()=>item(s,'sort',{compute,index,step:1})}>{t('下へ','Down')}</Btn>
        <span className="spring"/><button onClick={()=>item(s,'sort',{compute,step:0})}>{t('初期順','Reset')}</button>
      </div>
    </div>
  </details>
}
function Visibility({s,o,accessory}:{s:Workspace,o:Info,accessory:boolean}){
  const frame=s.tick.at
  const has=o.frames.includes(frame)
  const acting=!accessory||typeof s.target==='object'&&'Accessory' in s.target&&s.target.Accessory===s.actor
  return <details open>
    <summary>{accessory?t('表示と影','Visibility & shadows'):t('表示とIK','Visibility & IK')}　<span className="faint">{frame} F</span></summary>
    <div className="asset-grid">
      {!acting&&<button onClick={()=>send('actor',{index:s.actor})}>{t('アクセサリを選択','Select accessory')}</button>}
      <div className="asset-line">
        <Btn tip={t('前のキー','Previous key')} disabled={!o.frames.some(f=>f<frame)} icon="prev" onClick={()=>item(s,'jump',{direction:-1})}/>
        <Btn icon="diamond" solid={has} tip={t('現在の表示状態をキーに登録','Key visibility')} disabled={!acting}
          className="key-action" onClick={()=>item(s,'record')}>{t('キー登録','Set key')}</Btn>
        <Btn tip={t('次のキー','Next key')} disabled={!o.frames.some(f=>f>frame)} icon="next" onClick={()=>item(s,'jump',{direction:1})}/>
        <span className="spring"/>
        <Btn tip={t('現在の表示キーを削除','Remove visibility key')} disabled={!has||!acting} icon="delete" onClick={()=>item(s,'remove')}/>
      </div>
      <div className="asset-options">
        <label title={t('この位置から先の表示をキーに登録','Key visibility at this frame')}><input type="checkbox" disabled={!acting} checked={o.visible}
          onChange={()=>item(s,'visible')}/>{t('ここから表示','Visible from here')}</label>
        {accessory&&<label><input type="checkbox" checked={o.cast} disabled={!acting} onChange={()=>item(s,'cast')}/>{t('影を落とす','Cast shadows')}</label>}
        <label title={t('この設定は、すべての表示キーより優先されます。','This setting overrides all visibility keys.')}><input type="checkbox" checked={!o.all}
          onChange={()=>item(s,'hiddenAll')}/>{t('常に隠す','Always hide')}</label>
      </div>
      {!!o.ik.length&&<details className="ik-list">
        <summary>{t('IKの切り替え','IK controllers')} · {o.ik.length}</summary>
        <div className="asset-line">
          <button onClick={()=>item(s,'ik',{on:true})}>{t('すべて有効','Enable all')}</button>
          <button onClick={()=>item(s,'ik',{on:false})}>{t('すべて無効','Disable all')}</button>
        </div>
        {o.ik.map(([index,name,on])=><div className="asset-line" key={index}>
          <label><input type="checkbox" checked={on} onChange={()=>item(s,'ik',{index,on:!on})}/><span className="text">{name}</span></label>
          <span className="spring"/>
          <Btn icon="bone" tip={t('ボーンを選択','Select bone')} onClick={()=>item(s,'controller',{index})}/>
        </div>)}
      </details>}
    </div>
  </details>
}

export function ObjectPanel({s,o}:{s:Workspace,o:Info}){
  const [detach,ask]=useState<string|null>(null)
  const a=s.actors[o.actor],tick=clock.use()
  if(!a)return null
  return <div className="ins-content object-panel">
    <div className="ins-title"><Icon name={a.accessory?'accessory':'model'}/>
      <select value={s.actor} aria-label={t('編集するモデル','Model to edit')} onChange={e=>send('actor',{index:Number(e.target.value)})}>
        {s.actors.map(b=><option key={b.index} value={b.index}>{b.index+1} · {b.name}</option>)}
      </select>
    </div>
    <fieldset disabled={tick.playing}>
      <details open>
        <summary>{t('操作ビューのみ','Work view only')}</summary>
        <div className="asset-grid">
          <label title={t('操作ビューには選択中のモデルだけが表示されます。書き出す映像には影響しません。','Only the selected model appears in the work view. Exports are unchanged.')}>
            <input type="checkbox" checked={o.soloSelection} onChange={()=>item(s,'soloSelection')}/>{t('選択に合わせて単独表示','Solo follows selection')}</label>
          <div className="asset-line">
            <Btn tip={t('このモデルだけを一時的に表示','Temporarily hide others')} onClick={()=>item(s,'hide',{solo:true,index:s.actor})}>{t('単独表示','Solo')}</Btn>
            <Btn active={o.opacity===.45} tip={t('半透明で表示  V','Dim model  V')} onClick={()=>item(s,'fade',{full:false})}>{t('半透明','Dim')}</Btn>
            <Btn tip={t('一時的に隠したモデルをすべて表示','Unhide all models')} disabled={!o.soloSelection&&!s.actors.some(a=>a.hidden)&&o.opacity===1} onClick={()=>item(s,'hide',{solo:false})}>{t('すべて表示','Show all')}</Btn>
          </div>
        </div>
      </details>
      <Visibility s={s} o={o} accessory={a.accessory}/>
      <Materials s={s} o={o}/>
      <Sequence s={s} o={o}/>
      <details>
        <summary>{t('モデルの管理','Manage model')}</summary>
        <div className="asset-grid">
          {a.pmd&&<button onClick={openPmd}>{t('PMD編集・複製保存…','Edit PMD and save a copy…')}</button>}
          <div className="asset-line">
            <button onClick={()=>pane.set('notes-info')}>{t('素材情報','Asset info')}</button>
            <button onClick={()=>send('changeModel')}>{t('差し替え…','Replace…')}</button>
            {!a.accessory&&<button onClick={()=>pane.set('assign')}>{t('割り当て','Assign')}</button>}
          </div>
          {detach==null?<button onClick={()=>ask(o.version)}>{t('作品から外す…','Remove from scene…')}</button>:<>
            <strong>{a.name}</strong>
            <div>{t('このモデルと関連するキーを作品から削除します。これまでの編集を取り消せなくなります。元のモデルファイルは残ります。','This removes the model and its keys from the project and clears the undo history. The model file stays on disk.')}</div>
            <div className="asset-line">
              <button onClick={()=>ask(null)}>{t('キャンセル','Cancel')}</button>
              <button className="danger" onClick={async()=>{if(await item(s,'detach',{version:detach}))ask(null)}}>{t('作品から外す','Remove')}</button>
            </div>
          </>}
        </div>
      </details>
    </fieldset>
  </div>
}
