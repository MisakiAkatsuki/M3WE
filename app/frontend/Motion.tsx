import {send,t,countLabel,pane,clock} from './store'
import type {Workspace} from './store'
import {MotionPreview} from './MotionPreview'
import {Dialog} from './Panel'
import {Btn,NumberBox,Switch} from './widgets'

export type Staging={
  from:number|null,name:string,source:string,modelEnd:number,total:number,count:number,pose:boolean,range:number[],selection:number[]|null,
  frame:number|null,targets:number[],possible:number[],model:boolean,mode:string,busy:boolean,duplicates:number,extra:number,
  plan:null|{first:number,last:number,count:number,unbound:number,conflicts:number,erased:number,hint?:string,conflict:string,keep:boolean}
}
export const transfer=(kind:string,args={})=>send('motion',{command:{kind,...args}})
export function Motion({s,m}:{s:Workspace,m:Staging}){
  const p=m.plan
  const possible=s.actors.filter(a=>m.possible.includes(a.index))
  const set=(at:number)=>transfer('start',{at})
  const local=m.from!=null
  const canUseCurrent=m.possible.includes(s.actor)
  const canUseAll=possible.some(a=>!a.accessory)
  const missing=m.model&&!m.targets.length
  const replace=m.mode==='replace'
  const modes:[string,string][]=[
    ['merge',t('重複を上書き','Overwrite')],['keep',t('既存を優先','Keep existing')]
  ]
  if(!m.pose)modes.push(['replace',t('トラックを置換','Replace tracks')])
  const title=local?(m.selection?t('選択キーの転送','Transfer selected keys'):t('モーションの転送','Transfer motion')):
    m.pose?t('ポーズの読み込み','Import pose'):t('モーションの読み込み','Import motion')
  const vmd=!local&&!m.pose
  const candidates=possible.filter(a=>!a.accessory&&m.targets.includes(a.index))
  const actor=candidates.find(a=>a.index===s.actor)??candidates[0]
  const preview=vmd&&actor?<MotionPreview key={[s.tab,s.revision,m.source,actor.index].join('/')}
    tab={s.tab} revision={s.revision} source={m.source} actor={actor.index} name={actor.name} end={m.modelEnd}/>:null
  const actions=<div className="strip"><Btn tip={local?t('転送を取り消す','Cancel transfer'):t('このファイルを読み込み待ちから外す','Discard import')} onClick={()=>transfer('dismiss')}>{local||vmd?t('キャンセル','Cancel'):t('取り消し','Discard')}</Btn><span className="spring"/>
        {!p&&!missing&&<button disabled={m.busy} onClick={()=>transfer('review')}>{t('再確認','Check again')}</button>}
        <Btn disabled={!p||!!s.flags.pending} className="prominent" tip={s.flags.pending?t('未登録の変更を登録または破棄してください。','Record or discard pending changes first.'):t('確認したキーを適用','Apply reviewed changes')} onClick={()=>transfer('apply')}>{local?t('転送','Transfer'):vmd?t('読み込む','Import'):t('適用','Apply')}</Btn>
      </div>
  return <Dialog title={title+(m.total>1?'　'+m.total+t(' 件',' items'):'')} width={preview?858:385}
    preview={preview} className={vmd?'motion-import':''} footer={vmd?actions:undefined}>
    <div className="strip">{m.from!=null&&<span className="faint">{t('転送元','From')}　{m.from+1}</span>}
      <strong className="text" title={m.name}>{m.name}</strong></div>
    <div className="strip"><span>{(m.selection??m.range)[0]} – {(m.selection??m.range)[1]} F</span><span className="spring"/>{countLabel(m.count,'キー','key')}</div>
    {vmd&&!preview&&<p role="status">{!m.model?
      t('カメラや照明など、モデルのキーがないVMDはプレビューできません。','VMD files without model keys, such as camera motions, cannot be previewed.'):
      t('プレビューするには対象のPMX・PMDモデルを選んでください。','Select a PMX or PMD target to preview the motion.')}</p>}
    {m.duplicates>0&&<p>{t('ファイル内の重複','Duplicates in file')}　{m.duplicates}</p>}
    {m.extra>0&&<p>{t('ファイル末尾の追加データは読み込めません。','Extra data at the end of the file could not be read.')}　{m.extra} B</p>}
    {m.model&&<section>
      <div className="strip"><strong>{local?t('転送先','To'):t('対象モデル','Target models')}　{m.targets.length}</strong><span className="spring"/>
        {canUseCurrent&&<Btn tip={t('選択中のモデルだけに適用','Use selected model')} onClick={()=>transfer('current')}>{t('選択中','Current')}</Btn>}
        {canUseAll&&<Btn tip={t('アクセサリを除く全モデルを選択','Select compatible models')} onClick={()=>transfer('all')}>{t('全モデル','All models')}</Btn>}
      </div>
      <div className="picker">{possible.map(a=><label key={a.index}>
        <input type="checkbox" checked={m.targets.includes(a.index)} onChange={()=>transfer('target',{actor:a.index})}/>
        <span className="faint">{a.index+1}</span><span className="text" title={a.name}>{a.name}</span></label>)}
        {!possible.length&&<p>{t('読み込み先のモデルを追加してください。','Add a compatible model to the scene.')}</p>}
      </div>
    </section>}
    <section>
      <label>{t('同じトラックにあるキー','Existing keys on these tracks')}</label>
      <Switch value={m.mode} change={mode=>transfer('mode',{mode})} options={modes}/>
      {replace?<><p>{t('対象トラックの既存キーをすべて置き換えます。読み込む区間の前後にあるキーも削除されます。','All keys on the affected tracks will be replaced, including keys before and after the incoming range.')}</p>
        {m.selection&&m.selection[0]!==0&&<Switch value={m.frame===0?'zero':'source'}
          options={[[ 'zero',t('0 Fから','From 0 F')],['source',t('元の位置','Original')+' ('+m.selection[0]+' F)']]}
          change={mode=>mode==='zero'?set(0):transfer('original')}/>}
      </>:<div className="strip">{t('開始','Start')}<NumberBox v={m.frame??0} min={0} label={t('開始フレーム','Start frame')} onSet={set}/> F <span className="spring"/>
        <button onClick={()=>set(0)}>0 F</button><button onClick={()=>set(Math.floor(clock.get().at))}>{t('現在位置','Playhead')}</button>
        {m.selection&&<button onClick={()=>transfer('original')}>{t('元の位置','Original')}</button>}
      </div>}
      {p?<><p>{p.first} – {p.last} F　{countLabel(p.count,'キー','key')}　{p.conflict}</p>
        {p.keep&&<p>{t('未割り当てのキーと重なる箇所では、既存のキーを優先します。','Where unassigned keys overlap existing keys, the existing keys take priority.')}</p>}
        {p.hint&&<p>{p.unbound}　{p.hint}</p>}</>
      :<p>{m.busy?t('重複を確認中…','Checking overlaps…'):missing?(local?t('転送先のモデルを選んでください。','Select the receiving models.'):t('適用先を選んでください。','Select a target.')):t('適用先と読み込み方法を確認し、「再確認」を押してください。','Check the destination and import options, then click Check again.')}</p>}
      {!vmd&&actions}
    </section>
  </Dialog>
}
export function Staged({s}:{s:Workspace}){
  if(!s.motion)return null
  return <button onClick={()=>pane.set('motion')}>{s.motion.from!=null?t('転送待ち','Transfers'):t('読み込み待ち','Imports')} {s.motion.total}</button>
}
