import {useEffect,useState} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {t,send,pane} from './store'
import type {Workspace} from './store'
import {Btn,NumberBox,Switch} from './widgets'
import {Dialog} from './Panel'

type Review={valid:boolean,text:string,eye?:number,eyes:[number,string][],id:string}
export function Batch({s}:{s:Workspace}){
  const [mode,select]=useState('blink')
  const [part,setPart]=useState('2')
  const [eye,setEye]=useState<number|null>(null)
  const [fields,edit]=useState([s.range[0],s.range[1],1,60,150,42])
  const [review,show]=useState<Review>()
  const [busy,wait]=useState(false)
  const choose=(m:string)=>{if(m==='shift'&&part==='1')setPart('2');select(m)}
  const update=(i:number,v:number)=>edit(fields.map((x,j)=>i===j?v:x))
  const request={mode,part:+part,actor:s.actor,version:s.version,eye,fields,apply:false}
  const id=JSON.stringify([s.tab,s.flags.pending,s.prefs.mmdKeys,request])
  useEffect(()=>{
    let current=true
    const timer=setTimeout(()=>{
      void invoke<Review>('perform',{tab:s.tab,action:{op:'batch',request}})
        .then(value=>{if(current)show({...value,id})})
        .catch(e=>{if(current)show({id,valid:false,text:String(e),eyes:[]})})
    },60)
    return ()=>{current=false;clearTimeout(timer)}
  },[id])
  const apply=async()=>{
    if(!review?.valid||review.id!==id||busy)return
    wait(true)
    if(await send('batch',{request:{...request,apply:true}}))pane.set(null)
    wait(false)
  }
  const [start,end]=fields
  const play=(a:number,b:number)=>edit([a,b,...fields.slice(2)])
  const labels=[t('開始','Start'),t('終了','End'),t('移動量','Offset'),t('最短間隔','Minimum'),t('最長間隔','Maximum'),t('シード','Seed')]
  const field=(i:number,min=0,max=1e6)=><label>{labels[i]}<NumberBox label={labels[i]} v={fields[i]} min={min} max={max} onSet={v=>update(i,v)}/>{i!==5&&' F'}</label>
  let parts:[string,string][]=[['2',t('目','Eyes')],['3',t('口','Mouth')]]
  if(mode==='delete')parts=[['1',t('眉','Brows')],...parts]
  return <Dialog title={t('表情キーの一括編集','Batch edit morph keys')} width={378}>
    <strong className="text">{s.actors[s.actor]?.name}</strong>
    <Switch options={[['blink',t('目ぱち','Blink')],['shift',t('移動','Shift')],['delete',t('削除','Remove')]]} value={mode} change={choose}/>
    {mode==='blink'?<label>{t('目のモーフ','Eye morph')}
      <select style={{flex:1,minWidth:0}} value={eye??review?.eye??''} onChange={e=>setEye(+e.target.value)}>
        <option value="" disabled>{t('選択してください','Choose a morph')}</option>
        {review?.eyes.map(([i,name])=><option key={i} value={i}>{name}</option>)}
      </select>
    </label>:<Switch options={parts} value={part} change={setPart}/>}
    <section>
      <div className="strip"><strong>{t('対象範囲','Range')}</strong><span className="spring"/>
        <button onClick={()=>play(...s.range)}>{t('再生範囲','Playback')}</button>
        <button onClick={()=>play(0,s.end)}>{t('全体','All')}</button>
      </div>
      <div className="pair">{field(0)}{field(1)}</div>
      <div className="pair"><button disabled={s.tick.at>end} onClick={()=>update(0,s.tick.at)}>{t('開始を現在位置に','Start at current')}</button>
        <button disabled={s.tick.at<start} onClick={()=>update(1,s.tick.at)}>{t('終了を現在位置に','End at current')}</button></div>
    </section>
    {mode==='blink'?<section>
      <div className="pair">{field(3,6)}{field(4,6)}{field(5,-2147483648,2147483647)}
        <Btn tip={t('別のシードで配置を確認','Preview another seed')} onClick={()=>update(5,(fields[5]+1)|0)}>{t('別の配置','Reseed')}</Btn>
      </div>
      <p>{t('まぶたを2フレームで閉じ、3フレームで開きます。登録済みのまばたきと重なる区間はスキップします。','The eyes close over two frames and open over three. Intervals with existing blink keys are skipped.')}</p>
    </section>:mode==='shift'?<section><div className="strip">{field(2,-1e6)}<span className="spring"/>
      {[-1,1].map(n=><button key={n} onClick={()=>update(2,fields[2]+n||n)}>{n>0?'+1':'−1'} F</button>)}
    </div></section>:null}
    <section>
      <p className="tool-feedback" role="status" aria-busy={review?.id!==id}>{review?.text}</p>
      <div className="strip">
        <span className="spring"/><button onClick={()=>pane.set(null)}>{t('キャンセル','Cancel')}</button>
        <button disabled={busy||review?.id!==id||!review.valid} className={mode==='delete'?'danger':'prominent'} onClick={apply}>
          {mode==='delete'?t('削除','Remove'):mode==='shift'?t('移動','Shift'):t('目ぱちを追加','Add blinks')}</button>
      </div>
    </section>
  </Dialog>
}
