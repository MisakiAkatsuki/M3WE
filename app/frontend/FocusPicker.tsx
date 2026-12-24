import {invoke} from '@tauri-apps/api/core'
import {useEffect,useId,useLayoutEffect,useRef,useState} from 'react'
import {t,error} from './store'
import type {Workspace} from './store'
import {NumberBox,SearchBox} from './widgets'

export type Focus={kind:'point',xyz:[number,number,number]}|{kind:'bone',actor:number,bone:string}|{kind:'accessory',actor:number}
type Pair=[string,string]
const choices=(tab:string,index:number)=>invoke<Pair[]>('perform',{tab,action:{op:'focusOptions',index}})

function Bones({s,focus,set}:{s:Workspace,focus:Extract<Focus,{kind:'bone'}>,set:(v:Focus)=>void}){
  const [rows,update]=useState<Pair[]>([])
  const [query,search]=useState('')
  const [cursor,move]=useState(0)
  const id=useId(),active=useRef<HTMLDivElement>(null)
  const slot=focus.actor,actor=s.actors[slot]
  useEffect(()=>{
    let active=true
    choices(s.tab,slot).then(v=>{if(active)update(v)},e=>{if(active)error(e)})
    return ()=>{active=false}
  },[s.tab,slot,actor?.name,actor?.bones,s.english])
  const key=query.trim().normalize('NFKC').toLocaleLowerCase()
  const list=key?rows.filter(row=>row.some(n=>n.normalize('NFKC').toLocaleLowerCase().includes(key))):[]
  const index=Math.min(cursor,list.length-1)
  useLayoutEffect(()=>{active.current?.scrollIntoView({block:'nearest'})},[key,index])
  const pick=(bone:string)=>{set({...focus,bone});search('')}
  return <>
    <SearchBox label={t('対象のボーンを検索','Find target bone')} value={query}
      change={v=>{move(0);search(v)}} onEnter={index<0?undefined:()=>pick(list[index][0])}
      suggestions={{id,active:index<0?undefined:id+'-'+index,move:step=>move(Math.max(0,Math.min(list.length-1,index+step)))}}/>
    {!key?<select aria-label={t('対象のボーン','Target bone')} value={focus.bone} title={focus.bone} onChange={e=>pick(e.target.value)}>
      {!rows.some(v=>v[0]===focus.bone)&&<option hidden value={focus.bone}>{focus.bone}</option>}
      {rows.map(([name,label])=><option key={name} value={name}>{label}</option>)}
    </select>:!list.length?<div role="status" className="target-empty">{t('該当するボーンがありません','No matching bones')}</div>:
      <div className="target-matches" id={id} role="listbox" aria-label={t('ボーンの候補','Matching bones')}>
        {list.map(([name,label],i)=><div className="text" role="option" id={id+'-'+i} key={name} ref={i===index?active:null}
          aria-selected={i===index} title={label} onMouseDown={e=>e.preventDefault()} onClick={()=>pick(name)}>{label}</div>)}
      </div>}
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
