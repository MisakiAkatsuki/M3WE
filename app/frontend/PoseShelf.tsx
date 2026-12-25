import {composing} from './typing'
import {useEffect,useMemo,useRef,useState} from 'react'
import {burst,clock,send,t,scratch} from './store'
import type {Workspace} from './store'
import {Btn,Icon,NumberBox,Switch} from './widgets'
import {Grip} from './Dock'
import {BoneControls} from './Handles'
import './pose.css'

export type ScratchList={
  entries:[string,number,number][],at:number,names:string[],index:number,selection:number,
  deleted:string|null,subset:boolean,count:number,weight:number,tween:boolean,preview:boolean,writing:boolean
}
const count=(n:number)=>n+t('本',n===1?' bone':' bones')

export function PoseShelf({s}:{s:Workspace}){
  const shelf=s.shelf!
  const [name,rename]=useState('')
  const pick=useRef<HTMLButtonElement>(null)
  const clockState=clock.use()
  const current=shelf.entries[shelf.index]
  const paused=!clockState.playing&&Math.floor(clockState.at)===shelf.at
  const ready=paused&&shelf.count>0
  const hasBones=shelf.selection>0
  const canStore=hasBones&&paused&&!shelf.entries.some(([n])=>n===name.trim())
  const act=(kind:string,params={})=>scratch(s,kind,params)
  const store=async()=>{if(canStore&&await act('store',{name:name.trim()}))rename('')}
  const weight=useMemo(()=>burst((value:number)=>act('weight',{value})),[s.tab,s.actor,s.version,shelf.at,current?.[0],shelf.tween])
  const [drag,slide]=useState<number|null>(null)
  // Newer WebViews return a promise from scrollIntoView. Effects must not
  // hand it to React as the cleanup callback on selection changes.
  useEffect(()=>{void pick.current?.scrollIntoView({block:'nearest'})},[shelf.index,shelf.entries.length])
  const startLabel=shelf.tween?t('前のキー','Previous key'):t('現在の姿勢','Current pose')
  const endLabel=shelf.tween?t('次のキー','Next key'):t('一時ポーズ','Stored pose')
  const label=shelf.tween?t('次のキーの割合','Next key influence'):t('適用する強さ','Pose influence')
  const value=drag??shelf.weight
  return <aside className="panel scratch-panel">
    <header className="heading"><Grip panel="properties"/>{t('一時ポーズ','Pose shelf')}
      <span className="faint text">{s.actors[s.actor]?.name}</span><span className="spring"/>
      <Btn icon="close" tip={t('一時ポーズを閉じる','Close pose shelf')} onClick={()=>act('close')}/>
    </header>
    <div className="scratch-scroll">
      {hasBones&&<BoneControls s={s}/>}
      <section className="scratch-bank">
        <strong>{t('選択中のポーズ','Current selection')}</strong>
        <span className="spring"/><span className="faint">{count(shelf.selection)}　{Math.floor(clockState.at)} F</span>
      </section>
      <div className="scratch-bank">
        <input placeholder={t('名前（省略可）','Name (optional)')} value={name} maxLength={120} aria-label={t('ポーズ名','Pose name')}
          onChange={e=>rename(e.target.value)} onKeyDown={e=>{if(e.key==='Enter'&&!composing(e)){e.preventDefault();void store()}}}/>
        <Btn icon="plus" disabled={!canStore} onClick={store} tip={t('選択ボーンの姿勢をこのモデルに一時保存','Store selected bones for this model')}>{t('一時保存','Store')}</Btn>
      </div>
      <p className="faint">{!hasBones?t('シーンパネルかタイムラインでボーンを選んでください。','Select bones in the scene or timeline.'):
        paused&&!canStore?t('同じ名前があります。別の名前を入力してください。','This name is taken. Enter another name.'):
        t('一時ポーズは作品を閉じると消えます。次回も使う場合はプリセットに登録してください。','Temporary poses are cleared when you close the project. Save a preset to use the pose again.')}</p>
      <div className="scratch-bank">
        <strong>{t('保存したポーズ','Stored poses')}　{shelf.entries.length}</strong>
        <span className="spring"/>
        <Btn icon="left" tip={t('前のポーズ','Previous pose')} disabled={shelf.entries.length<2||shelf.tween||!paused} onClick={()=>act('step',{by:-1})}/>
        <Btn icon="right" tip={t('次のポーズ','Next pose')} disabled={shelf.entries.length<2||shelf.tween||!paused} onClick={()=>act('step',{by:1})}/>
        <Btn icon="delete" tip={t('一時ポーズを削除','Delete stored pose')} disabled={!current||shelf.tween||!paused} onClick={()=>act('remove')}/>
        <Btn icon="undo" tip={t('削除を取り消す','Restore deleted pose')+'　'+(shelf.deleted??'')} disabled={!shelf.deleted||shelf.tween||!paused} onClick={()=>act('restore')}/>
      </div>
      {current&&<>
        <div className="scratch-list">{shelf.entries.map(([title,f,total],i)=>
          <button key={title} ref={i===shelf.index?pick:undefined} aria-pressed={i===shelf.index} title={title} disabled={!paused||shelf.tween}
            onClick={()=>act('pick',{index:i,name:title})}>
            <Icon name="bone" size={14}/><span className="text">{title.replace('　'+f+' F','')||title}</span>
            <span className="faint">{count(total)}</span><span>{f} F</span>
          </button>)}</div>
        <details><summary>{t('含まれるボーン','Included bones')}　{count(shelf.names.length)}</summary>
          <p>{shelf.names.join(' / ')}</p></details>
        <div className="scratch-bank">
          <Btn icon="save" disabled={shelf.writing||shelf.tween||!paused} tip={t('保存時の全ボーンをプリセットに登録','Save all stored bones as a reusable preset')}
            onClick={()=>act('preset')}>{t('プリセット登録','Save preset')}</Btn>
          <span className="spring"/><Btn icon="list" disabled={shelf.writing} tip={t('プリセット一覧に切り替え','Open preset library')}
            onClick={()=>send('library',{command:{kind:'open'}})}>{t('一覧','Library')}</Btn>
        </div>
      </>}
      <div className="scratch-bank scratch-header">
        <Switch value={shelf.tween?'between':'stored'} options={[[ 'stored',t('ポーズ適用','Use pose')],['between',t('前後のキーで中割り','Tween keys')]]}
          change={v=>{if(paused&&(v==='between')!==shelf.tween)void act(v==='between'?'tween':'stop')}}/>
      </div>
      {!shelf.tween&&current&&<div className="scratch-bank">
        <Switch options={[[ 'all',t('全体','All')],['subset',t('選択のみ','Selection')]]} value={shelf.subset?'subset':'all'}
          change={v=>act('scope',{selected:v==='subset'})}/><span className="spring"/><span>{count(shelf.count)}</span>
      </div>}
      {shelf.tween&&<p>{t('現在位置の前後にキーがあるボーンだけが対象です。','Only bones with keys on both sides of the playhead are included.')} {count(shelf.count)}</p>}
      {(shelf.tween||current)&&<>
        <div className="scratch-bank"><span>{label}</span><span className="spring"/>
          <NumberBox label={label} precision={1} min={0} max={100} v={value/10} disabled={!ready} onSet={v=>weight(Math.round(v*10))}/> %</div>
        <div className="scratch-bank">
          <input aria-label={label} type="range" min="0" max="1000" step="1" value={value} disabled={!ready}
            onChange={e=>{const n=e.target.valueAsNumber;if(e.currentTarget.matches(':active'))slide(n);void weight(n)}}
            onPointerUp={()=>slide(null)} onPointerCancel={()=>slide(null)} onBlur={()=>slide(null)}/>
        </div>
        <div className="scratch-bank">
          <Btn disabled={!ready} tip={startLabel} onClick={()=>weight(0)}>{startLabel}</Btn>
          <span className="spring"/><Btn disabled={!ready} tip={t('半分ずつ混ぜる','Blend equally')} onClick={()=>weight(500)}>50%</Btn>
          <span className="spring"/><Btn disabled={!ready} tip={endLabel} onClick={()=>weight(1000)}>{endLabel}</Btn>
        </div>
        <p className="faint">{!paused?t('停止中に調整できます。','Pause playback to adjust.'):!ready?t('一時ポーズに含まれるボーンを選んでください。','Select a bone included in this pose.'):
          shelf.preview?t('プレビューを表示しています。適用するまでキーは変わりません。','This is a preview. Keys remain unchanged until you apply the pose.'):
          t('強さを変えるとプレビューできます。','Set the influence to preview the pose.')}</p>
        <div className="scratch-bank">
          <Btn disabled={!shelf.preview||!paused} tip={t('プレビューを終了  Esc','End preview  Esc')} onClick={()=>act('stop')}>{t('元の姿勢','Reset')}</Btn>
          <span className="spring"/>
          <Btn disabled={!shelf.preview||!ready} className="key-action" icon={s.flags.manual?'check':'diamond'} tip={s.flags.manual?t('未登録の姿勢として適用','Apply pose without inserting keys'):t('現在のフレームに登録','Key at current frame')}
            onClick={()=>act('apply')}>{shelf.at} F {s.flags.manual?t('に適用','Apply'):t('に登録','Key')}</Btn>
        </div>
      </>}
    </div>
  </aside>
}
