import {invoke} from '@tauri-apps/api/core'
import {useEffect,useRef,useState} from 'react'
import {t,error} from './store'
import type {Workspace} from './store'
import {NumberBox,SearchBox} from './widgets'

export type Focus={kind:'point',xyz:[number,number,number]}|{kind:'bone',actor:number,bone:string}|{kind:'accessory',actor:number}
type Pair=[string,string]
const choices=(tab:string,index:number)=>invoke<Pair[]>('perform',{tab,action:{op:'focusOptions',index}})

function Bones({s,focus,set}:{s:Workspace,focus:Extract<Focus,{kind:'bone'}>,set:(v:Focus)=>void}){
  const [rows,update]=useState<Pair[]>([])
  const [query,search]=useState('')
  const slot=focus.actor,actor=s.actors[slot]
  useEffect(()=>{
    let active=true
    choices(s.tab,slot).then(v=>{if(active)update(v)},e=>{if(active)error(e)})
    return ()=>{active=false}
  },[s.tab,slot,actor?.name,actor?.bones,s.english])
  const key=query.trim().normalize('NFKC').toLocaleLowerCase()
  const list=rows.filter(row=>!key||row.some(n=>n.normalize('NFKC').toLocaleLowerCase().includes(key)))
  const pick=(bone:string)=>{set({...focus,bone});search('')}
  return <>
    <SearchBox label={t('対象のボーンを検索','Find target bone')} value={query} change={search}
      onEnter={()=>{if(list.length)pick(list[0][0])}}/>
    <select aria-label={t('対象のボーン','Target bone')} value={focus.bone} onChange={e=>pick(e.target.value)}>
      {!list.some(v=>v[0]===focus.bone)&&<option hidden value={focus.bone}>{focus.bone}</option>}
      {list.map(([id,label])=><option key={id} value={id}>{label}</option>)}
      {key&&!list.length&&<option disabled>{t('該当なし','No matches')}</option>}
    </select>
  </>
}

export function FocusPicker({s,value,set,label,empty,allowPoint=true,point=[0,10,0]}:{
  s:Workspace,value:Focus|null,set:(v:Focus|null)=>void,label:string,empty?:string,allowPoint?:boolean,point?:[number,number,number]
}){
  const selected=value==null?'none':value.kind==='point'?'point':String(value.actor)
  const pending=useRef(0)
  useEffect(()=>()=>{pending.current++},[s.tab,s.revision])
  async function select(key:string){
    const ticket=++pending.current
    if(key==='none'){set(null);return}
    if(key==='point'){set({kind:'point',xyz:point});return}
    const actor=Number(key)
    if(s.actors[actor].accessory){set({kind:'accessory',actor});return}
    try{
      const rows=await choices(s.tab,actor)
      if(ticket!==pending.current||!rows.length)return
      const first=rows.find(([n])=>n==='頭'||n.toLowerCase()==='head')??rows.find(([n])=>n==='センター')??rows[0]
      set({kind:'bone',actor,bone:first[0]})
    }catch(e){if(ticket===pending.current)error(e)}
  }
  return <div className="focus-fields">
    <select aria-label={label} value={selected} onChange={e=>void select(e.target.value)}>
      {empty&&<option value="none">{empty}</option>}
      {allowPoint&&<option value="point">{t('座標を指定','World coordinates')}</option>}
      {s.actors.filter(a=>a.accessory||a.bones).map(a=>
        <option key={a.index} value={a.index}>{a.index+1}　{a.name}</option>)}
    </select>
    {value?.kind==='point'&&<div className="axis-values">
      {['X','Y','Z'].map((name,i)=><label key={name}>{name}<NumberBox label={label+' '+name}
        v={value.xyz[i]} precision={2} onSet={v=>{
          const xyz:[number,number,number]=[...value.xyz]
          xyz[i]=v;set({kind:'point',xyz})
        }}/></label>)}
    </div>}
    {value?.kind==='bone'&&<Bones key={value.actor} s={s} focus={value} set={set}/>}
  </div>
}
