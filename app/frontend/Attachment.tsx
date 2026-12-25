import {invoke} from '@tauri-apps/api/core'
import {useEffect,useState} from 'react'
import {bakeStatus,t,send,error} from './store'
import type {Args,Workspace} from './store'
import {Btn,SearchBox,Switch} from './widgets'
import './attachment.css'

export type Relation={label:string|null,parent:[number,number]|null,root:boolean,keep:boolean,orient:boolean,local:boolean,
  fixed:boolean,ground:boolean}
export type Calculation={id:string,range:[number,number],camera:boolean}
export function BakeStatus({task}:{task:Calculation}){
  const status=bakeStatus.use()
  return <><strong>{task.camera?t('追従を変換中','Baking camera'):t('物理演算を固定中','Baking physics')}　
    {status?.id===task.id?status.frame:task.range[0]} / {task.range[1]} F</strong>
    <Btn tip={t('計算を中止','Cancel calculation')} icon="close" onClick={()=>send('bake',{kind:'cancel'})}/></>
}

type Pair=[number,string]
function Selector({s,relation:r}:{s:Workspace,relation:Relation}){
  const target=s.target
  const camera=target==='Camera'
  const model=typeof target==='object'&& ('Bone' in target||'Face' in target)
  const bone=typeof target==='object'&& 'Bone' in target
  const actors=s.actors.filter(a=>!a.accessory&&a.bones&&(camera||a.index!==s.actor))
  const [choice,select]=useState<number|undefined>(r.parent?.[0])
  const parent=actors.find(a=>a.index===choice)??actors.find(a=>a.index===s.actor)??actors[0]
  const slot=parent?.index
  const [data,setData]=useState<{owner:number,bones:Pair[]}|null>(null)
  const [query,search]=useState('')
  const [selected,pick]=useState<number|undefined>(r.parent?.[1])
  const [keep,toggle]=useState(r.keep)
  const [orient,turn]=useState(r.orient)
  useEffect(()=>{
    if(slot==null)return
    let active=true
    invoke<Pair[]>('perform',{tab:s.tab,action:{op:'parentOptions',index:slot}})
      .then(bones=>{if(active)setData({owner:slot,bones})},e=>{if(active)error(e)})
    return ()=>{active=false}
  },[s.tab,slot,s.english,parent?.name,parent?.bones])
  const list=(data?.owner===slot?data?.bones??[]:[]).filter(([,name])=>name.toLocaleLowerCase().includes(query.toLocaleLowerCase().trim()))
  const at=list.find(p=>p[0]===selected)??list[0]
  const apply=(args:Args)=>send('parent',{target,frame:Math.floor(s.tick.at),version:s.revision,command:args})
  const update=(attach:boolean,ground=false)=>apply({cmd:'set',keep,orient,ground,parent:attach&&at?[slot,at[0]]:null})
  return <div className="asset-grid parent-controls">
    {bone&&<Switch value={r.root?'root':'bone'} options={[[ 'bone',t('このボーン','Bone')],['root',t('モデル全体','Model')]]}
      change={key=>apply({cmd:'root',root:key==='root'})}/>}
    <span className="text relation" title={r.label??''}>{t('現在  ','Current  ')}
      {r.label||(r.ground?t('地面','Ground'):r.fixed?t('位置・角度の補正のみ','Offset only'):t('なし','None'))}</span>
    {actors.length?<><select aria-label={t('親モデル','Parent model')} value={slot} onChange={e=>{select(+e.target.value);search('');pick(undefined)}}>
      {actors.map(a=><option key={a.index} value={a.index}>{a.index+1} · {a.name}</option>)}
    </select>
    <SearchBox label={t('親ボーンを検索','Find parent bone')} value={query} change={search}/>
    <select value={at?.[0]??''} aria-label={t('親ボーン','Parent bone')} onChange={e=>pick(+e.target.value)}>
      {list.map(([i,name])=><option key={i} value={i}>{name}</option>)}
      {!list.length&&<option value="">{t('該当するボーンなし','No matches')}</option>}
    </select></>:<span className="faint">{t('親に指定できるモデルがほかにありません。','No other model can be used as a parent.')}</span>}
    <label><input type="checkbox" checked={keep} onChange={e=>toggle(e.target.checked)}/>{t('現在の位置と角度を保つ','Keep world transform')}</label>
    {camera&&<label><input type="checkbox" checked={orient} onChange={e=>turn(e.target.checked)}/>{t('ボーンの回転にも追従','Follow rotation')}</label>}
    <div className="asset-line">
      <button className="prominent" disabled={!at||slot==null} onClick={()=>update(true)}>{t('登録','Set parent')}</button>
      {model&&<button onClick={()=>update(false,true)}>{t('地面に固定','Ground')}</button>}
      <button disabled={!r.parent&&!r.fixed} onClick={()=>update(false)}>{t('解除','Detach')}</button>
    </div>
    {camera&&<>
      <label><input type="checkbox" checked={r.local} onChange={e=>apply({cmd:'export',local:e.target.checked})}/>{t('VMDに追従前の値を使用','VMD uses local values')}</label>
      <Btn disabled={!!s.bake} tip={t('再生範囲の追従を1フレームごとのカメラキーに変換','Convert tracking into one camera key per frame')}
        onClick={()=>send('bake',{kind:'camera'})}>{s.range.join(' – ')} F　{t('追従をキーに変換','Bake camera')}</Btn>
    </>}
  </div>
}
export function Parent({s}:{s:Workspace}){
  const [open,setOpen]=useState(false)
  if(!s.attachment)return null
  return <details onToggle={e=>setOpen(e.currentTarget.open)}>
    <summary>{s.target==='Camera'?t('カメラの追従先','Camera parent'):t('外部親','External parent')}
      {s.attachment.parent&&<span className="tag">　{t('設定あり','Active')}</span>}
    </summary>
    {open&&<Selector s={s} relation={s.attachment} key={s.tab+JSON.stringify(s.target)+'/'+s.rig.camera}/>}
  </details>
}
