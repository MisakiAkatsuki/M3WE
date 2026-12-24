import {useState} from 'react'
import {t,send,pane,alertMsg} from './store'
import type {Workspace,Args} from './store'
import {SearchBox,Btn,NumberBox,Switch} from './widgets'
import {Panel} from './Panel'
import './pmd.css'

type Vector=number[]
type Part={name:string,position:Vector,rotation:Vector}
type Body=Part&{bone:number|null,mode:number,group:number,mask:number,shape:number,size:Vector,mass:number,friction:number,
  linear_drag:number,angular_drag:number,restitution:number}
type Joint=Part&{kind:number,a:number,b:number,lower:Vector,upper:Vector,angle_min:Vector,angle_max:Vector,linear_spring:Vector,angular_spring:Vector}
type Form=Body|Joint
export type Draft={revision:number,loading:boolean,busy:boolean,edited:boolean,name:string,saved:string|null,
  bones:[string,Vector][],english:[string,number,string][],toons:string[],uses:number[],bodies:Body[],joints:Joint[]}
export const openPmd=()=>{pane.set(null);return send('pmd',{command:{cmd:'open'}})}
const xyz=['X','Y','Z']
function Triplet({title,value,angle=false,write}:{title:string,value:Vector,angle?:boolean,write:(value:Vector)=>void}){
  const k=angle?180/Math.PI:1
  return <div className="pmd-vec"><span>{title}{angle?' °':''}</span>{xyz.map((axis,i)=>
    <NumberBox key={axis} label={title+' '+axis} v={value[i]*k} precision={3} step={angle?1:.1}
      onSet={n=>write(value.map((x,j)=>i===j?n/k:x))}/>)}</div>
}

function PartFields({d,value:v,change}:{d:Draft,value:Form,change:(v:Form)=>void}){
  const coord=(name:string,title:string,angle=false)=><Triplet key={name} title={title}
    value={(v as unknown as Record<string,Vector>)[name]} angle={angle} write={vector=>change({...v,[name]:vector})}/>
  return <>
    <label>{t('名前','Name')}<input value={v.name} onChange={e=>change({...v,name:e.target.value})}/></label>
    {'shape' in v?<>
      <label>{t('関連ボーン','Bone')}<select value={v.bone??-1} onChange={e=>change({...v,bone:e.target.value==='-1'?null:Number(e.target.value)})}>
        <option value={-1}>{t('なし','None')}</option>
        {d.bones.map(([name],i)=><option value={i} key={i}>{i+1} · {name}</option>)}</select></label>
      <label>{t('動作','Mode')}<select value={v.mode} onChange={e=>change({...v,mode:Number(e.target.value)})}>
        {[t('ボーン追従','Follow bone'),t('物理演算','Simulate'),t('物理演算とボーン位置','Simulate with bone position')].map((l,i)=><option key={i} value={i}>{l}</option>)}</select></label>
      <label>{t('形状','Shape')}<select value={v.shape} onChange={e=>change({...v,shape:Number(e.target.value)})}>
        {[t('球','Sphere'),t('箱','Box'),t('カプセル','Capsule')].map((l,i)=><option key={i} value={i}>{l}</option>)}</select></label>
      <label>{t('グループ','Group')}<NumberBox label={t('グループ','Group')} v={v.group+1} min={1} max={16} onSet={n=>change({...v,group:n-1})}/></label>
      <div>{t('衝突しないグループ','Ignore collisions with')}</div>
      <div className="collision-mask">{Array.from({length:16},(_,i)=>
        <Btn key={i} tip={t('グループ ','Group ')+(i+1)} active={!!(v.mask&(1<<i))}
          onClick={()=>change({...v,mask:v.mask^(1<<i)})}>{i+1}</Btn>)}</div>
    </>:<>
      {(['a','b'] as const).map(id=><label key={id}>{t('剛体','Body')} {id.toUpperCase()}
        <select value={v[id]} onChange={e=>change({...v,[id]:Number(e.target.value)})}>
          {d.bodies.map((b,i)=><option value={i} key={i}>{i+1} · {b.name}</option>)}</select></label>)}
    </>}
    <div className="pmd-vec"><span/>{xyz.map((axis,i)=><strong key={axis} className={'ch'+i}>{axis}</strong>)}</div>
    {'size' in v&&coord('size',t('サイズ','Size'))}
    {coord('position',t('位置','Position'))}
    {coord('rotation',t('回転','Rotation'),true)}
    {'friction' in v?
      ([['mass',t('質量','Mass')],['linear_drag',t('移動減衰','Linear damping')],['angular_drag',t('回転減衰','Angular damping')],
        ['restitution',t('反発力','Restitution')],['friction',t('摩擦力','Friction')]] as const).map(([id,label])=>
          <label key={id}>{label}<NumberBox v={v[id]} label={label} precision={3} step={.05} min={0} max={id.endsWith('drag')?1:1e6} onSet={n=>change({...v,[id]:n})}/></label>):
      <>{coord('lower',t('移動下限','Min move'))}{coord('upper',t('移動上限','Max move'))}
        {coord('angle_min',t('回転下限','Min angle'),true)}{coord('angle_max',t('回転上限','Max angle'),true)}
        {coord('linear_spring',t('ばね移動','Move spring'))}{coord('angular_spring',t('ばね回転','Turn spring'))}</>}
  </>
}
function make(d:Draft,joint:boolean,bone:number){
  if(!joint)return {name:'Body_'+d.bodies.length,bone:bone<0?null:bone,group:0,mode:0,mask:65535,shape:0,size:[1,1,1],
    position:d.bones[bone]?.[1]??[0,0,0],rotation:[0,0,0],mass:1,friction:.5,restitution:0,linear_drag:.5,angular_drag:.5}
  return {name:'Joint_'+d.joints.length,a:0,b:1,kind:0,position:d.bodies[0].position.map((x,i)=>(x+d.bodies[1].position[i])/2),
    rotation:[0,0,0],lower:[0,0,0],upper:[0,0,0],angle_min:[0,0,0],angle_max:[0,0,0],linear_spring:[0,0,0],angular_spring:[0,0,0]}
}

export function Pmd({s,d}:{s:Workspace,d:Draft}){
  const [part,select]=useState('body')
  const [index,choose]=useState(0)
  const [local,modify]=useState<Form|null>(null)
  const [labels,write]=useState<Record<number,string>>({})
  const [toon,edit]=useState<string|null>(null)
  const [query,filter]=useState('')
  const [ask,confirm]=useState('')
  const run=(cmd:string,p:Args={})=>send('pmd',{revision:d.revision,command:{cmd,...p}},s.tab)
  const joint=part==='joint',english=part==='english',ramp=part==='toon'
  const pending=!!local||toon!=null||Object.keys(labels).length>0
  const close=()=>{
    if(d.busy)return
    if(pending||d.edited&&!d.saved)confirm('close')
    else void run('close')
  }
  if(d.loading)return <Panel center title={t('PMDを読み込み中','Loading PMD')} close={close}><p>{t('元ファイルを確認中…','Checking the source file…')}</p></Panel>
  const list=joint?d.joints:d.bodies
  const name=(i:number)=>english?d.english[i][0]:ramp?'Toon '+String(i+1).padStart(2,'0'):list[i].name
  const detail=(i:number)=>english?d.english[i][2]:ramp?d.toons[i]:joint?[d.bodies[d.joints[i].a]?.name,d.bodies[d.joints[i].b]?.name].join(' / '):
    [d.bones[d.bodies[i].bone??-1]?.[0],[t('球','Sphere'),t('箱','Box'),t('カプセル','Capsule')][d.bodies[i].shape]].join(' ')
  const count=english?d.english.length:ramp?10:list.length
  const rows=Array.from({length:count},(_,i)=>i).filter(i=>(name(i)+' '+detail(i)).toLowerCase().includes(query.trim().toLowerCase()))
  const current=local??list[index]
  const active=index>=0&&(index<count||!!local)
  const reset=()=>{modify(null);write({});edit(null);confirm('')}
  function open(i:number){
    if((local||toon!=null)&&i!==index){alertMsg.set(t('適用するか、取り消してから次を選択してください。','Apply or revert before selecting another item.'));return}
    choose(i);confirm('')
  }
  function create(){
    const target=s.target
    const bone=typeof target==='object'&&'Bone' in target?d.bones.findIndex(([n])=>n===target.Bone[1]):-1
    choose(count);modify(make(d,joint,bone));confirm('')
  }
  async function apply(){
    const ok=await run(part,english?{labels:Object.entries(labels).map(([i,v])=>[Number(i),v])}:{index,value:ramp?toon:local})
    if(ok)reset()
  }
  return <div className="overlay-guard">
    <Panel center width={622} title={t('PMD編集','Edit PMD')+'　'+d.name} close={close}>
      <fieldset className="pmd-fields" disabled={d.busy}>
        <div className="strip"><Switch options={[['body',t('剛体','Bodies')],['joint',t('ジョイント','Joints')],['english',t('英語表記','English names')],['toon',t('トゥーン','Toons')]]} value={part}
          change={v=>{if(pending)alertMsg.set(t('先に編集中の項目を適用するか、取り消してください。','Apply or revert the edited fields first.'));else{choose(0);filter('');select(v);confirm('')}}}/>
          <span className="spring"/>{!ramp&&!english&&<Btn tip={t('新しい項目を追加','Add item')} icon="plus" onClick={create} disabled={pending||joint&&d.bodies.length<2}>{t('追加','Add')}</Btn>}</div>
        <div className="pmd-grids">
          <div className="pmd-items"><SearchBox label={t('名前で検索','Find by name')} value={query} change={filter}/>
            <div className="pmd-index">{rows.map(i=><Btn key={i} tip={name(i)+'  '+detail(i)} active={i===index} onClick={()=>open(i)}>
              <span className="text">{name(i)}</span>{english&&i in labels&&<span>•</span>}
            </Btn>)}</div>
            <span className="faint">{rows.length} / {count}</span></div>
          <div className="pmd-editor">
            {!active?<p>{t('項目がありません','No items')}</p>:english?<>
              <strong>{name(index)}</strong>
              <textarea className="credit-body" aria-label={t('英語表記','English label')} value={labels[index]??d.english[index][2]}
                onChange={e=>{
                  const items={...labels},value=e.target.value
                  if(value===d.english[index][2])delete items[index];else items[index]=value
                  write(items)
                }}/>
              <span className="faint">Shift JIS · {d.english[index][1]} {t('バイト以内','bytes maximum')}</span>
              <div className="strip">
                <Btn tip={t('前の項目','Previous match')} icon="left" disabled={rows.indexOf(index)<1} onClick={()=>open(rows[rows.indexOf(index)-1])}/>
                <Btn tip={t('次の項目','Next match')} icon="right" disabled={!rows.length||rows.indexOf(index)===rows.length-1} onClick={()=>open(rows[rows.indexOf(index)+1])}/>
                <span className="spring"/>{t('変更','Edited')} {Object.keys(labels).length}</div>
            </>:ramp?<>
              <strong>{name(index)}</strong>
              <span>{t('使用する材質','Materials')}　{d.uses[index]}</span>
              <input aria-label={t('トゥーン画像のファイル名','Toon texture file name')} value={toon??d.toons[index]} onChange={e=>edit(e.target.value===d.toons[index]?null:e.target.value)}/>
              <div className="strip">
                <button disabled={pending} onClick={()=>run('selectToon',{index})}>{t('参照…','Browse…')}</button>
                <button disabled={pending} onClick={()=>run('shared',{index})}>{t('共通トゥーン','Shared toon')}</button>
                <button onClick={()=>edit('')}>{t('クリア','Clear')}</button>
              </div><p>{t('PMDと同じフォルダーか、その中にある画像を指定します。','Select an image in the model folder or a subfolder.')}</p>
            </>:<PartFields d={d} value={current} change={modify}/>}
          </div>
        </div>
        <div className="strip">
          {!ramp&&!english&&active&&index<count&&<button disabled={pending} onClick={()=>confirm('delete')}>{t('削除…','Delete…')}</button>}
          <span className="spring"/>
          <button disabled={!pending} onClick={()=>{if(index>=count)choose(Math.max(0,count-1));reset()}}>{t('取り消す','Revert')}</button>
          <button disabled={!pending} className={pending?'prominent':''} onClick={apply}>{t('適用','Apply')}</button>
        </div>
        {ask?<div className="strip pmd-confirm">
          {ask==='close'?t('複製していない編集を破棄しますか？','Discard unsaved edits?'):t('この項目を削除しますか？','Remove this item?')}
          <span className="spring"/><button onClick={()=>confirm('')}>{t('キャンセル','Cancel')}</button>
          <button onClick={async()=>{if(ask==='close')await run('close');else if(await run('delete',{index,joint})){reset();choose(Math.max(0,index-1))}}}>{ask==='close'?t('破棄','Discard'):t('削除','Delete')}</button>
        </div>:<div className="strip pmd-confirm">
          <span className="text">{d.busy?t('保存中…','Saving…'):d.saved&&!pending?t('保存済み  ','Saved  ')+d.saved:t('元ファイルはそのまま残ります。','Keeps the original file intact.')}</span>
          <span className="spring"/>
          {d.saved&&!pending&&<button onClick={()=>run('useCopy')}>{t('差し替えの確認…','Review replacement…')}</button>}
          <button onClick={close}>{t('閉じる','Close')}</button>
          <button className="prominent" disabled={!d.edited||pending} onClick={()=>run('save')}>{t('複製保存…','Save a copy…')}</button>
        </div>}
      </fieldset>
    </Panel>
  </div>
}
