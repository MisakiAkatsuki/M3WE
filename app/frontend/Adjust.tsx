import {useEffect,useState} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {Btn,NumberBox,Switch} from './widgets'
import type {MenuItem} from './widgets'
import {Dialog} from './Panel'
import {send,t,countLabel,pane} from './store'
import type {Workspace} from './store'
import './adjust.css'

type Settings={fields?:number[],scope?:string,feet?:boolean,camera?:boolean,rebase?:boolean,local?:boolean,ik?:boolean}
type Stats={stamp:string,count:number,range:[number,number],rows:number,fields:number[],scope:string|null,
  example:[number,number|null][],feet:boolean|null,camera:boolean,model:number,scene:number,local:boolean|null,
  name:string,rebase:boolean,ik:boolean,skipped:number,missing:number,others:string[],omittedIk:boolean,foreign:boolean}
type Review={id:string,stats?:Stats,error?:string}
type Layer={start:number,end:number,bones:string[],faces:string[],gain:number,enabled:boolean}
export type Layers={can:boolean,rows:Layer[]}

function names():Record<string,string>{
  return {bones:t('ボーンの一括補正','Adjust bones'),camera:t('カメラの一括補正','Adjust camera'),face:t('モーフの一括補正','Adjust morphs'),
    center:t('センターと足元の位置補正','Offset center and feet'),angle:t('画角の一括補正','Offset field of view'),distance:t('距離の一括補正','Offset camera distance'),
    clean:t('選択した不要キーの削除','Clean selected keys'),cleanModel:t('全ボーンの不要キーの削除','Clean all bone tracks'),
    selection:t('選択キーをVMDに書き出し','Export selected keys to VMD'),layers:t('修正レイヤー','Correction layers')}
}
const adjustments=['layers','bones','center','face','camera','distance','angle','clean','cleanModel'] as const
export function adjustItems(s:Workspace,items:readonly typeof adjustments[number][]=adjustments):MenuItem[]{
  const labels=names(),model=!s.actors.length||!!s.actors[s.actor]?.accessory
  return items.map(k=>({
    shortcut:k==='bones'&&s.prefs.mmdKeys?'R':undefined,
    label:labels[k]+'…',disabled:!!s.dialogue||(['layers','bones','center','face','cleanModel'].includes(k)&&model)
      ||(k==='clean'&&!s.time.span),run:()=>pane.set('adjust-'+k)
  }))
}
function Corrections({s}:{s:Workspace}){
  const {can,rows}=s.correction
  const sendLayer=(kind:string,index?:number,value?:number)=>send('correction',{actor:s.actor,version:s.version,kind,index,value},s.tab)
  return <>
    <b className="text">{s.actors[s.actor]?.name}</b>
    <p>{t('「自動キー」をオフにし、ボーンの位置や回転、モーフの値を調整します。再生時には、元の動きに調整した分だけ変化が加わります。','Turn off Auto key and adjust a bone or morph. During playback, the correction is added to the original motion.')}</p>
    <div className="strip">
      <Btn tip={t('自動キーを切り替え','Toggle auto key')} active={!s.flags.manual} onClick={()=>send('autoKey')}>{t('自動キー','Auto key')}</Btn>
      <span className="spring"/>
      <Btn tip={t('このフレームだけに追加','Apply to current frame')} disabled={!can} onClick={()=>sendLayer('single')}>{t('現在位置','Current frame')}</Btn>
      <Btn tip={t('再生範囲全体に追加','Apply to playback range')} disabled={!can||s.tick.at<s.range[0]||s.tick.at>s.range[1]} onClick={()=>sendLayer('range')}>{s.range.join(' – ')} F</Btn>
    </div>
    {!rows.length&&<p>{t('まだ修正レイヤーはありません。','No corrections yet.')}</p>}
    {rows.map((row,i)=><section key={i}>
      <div className="strip">
        <Btn tip={t('有効・無効','Enable or disable')} icon={row.enabled?'visible':'hidden'} active={row.enabled} onClick={()=>sendLayer('toggle',i)}/>
        <button title={t('先頭に移動','Go to start')} onClick={()=>send('seek',{frame:row.start})}>{row.start} {row.start!==row.end?'– '+row.end:''} F</button>
        <span className="spring"/>
        <NumberBox label={t('補正の強さ','Strength')} v={row.gain} min={0} max={100} onSet={v=>sendLayer('gain',i,v)}/> %
        <Btn tip={t('修正レイヤーを削除','Remove correction')} icon="delete" onClick={()=>sendLayer('remove',i)}/>
      </div>
      <span title={[...row.bones,...row.faces].join(' / ')} className="text">{[...row.bones,...row.faces].join(' / ')}</span>
    </section>)}
  </>
}
function ExportChoice({v,set}:{v:Stats,set:(c:Settings)=>void}){
  const label=(start:number,end:number)=>start===end?start+' F':start+' – '+end+' F'
  const [lo,hi]=v.range
  return <>
    <div className="strip">
      <Btn disabled={!v.model} active={!v.camera} tip={v.name} onClick={()=>set({camera:false})}>{t('モデル','Model')}　{v.model}</Btn>
      <Btn disabled={!v.scene} active={v.camera} tip={t('カメラ・ライト・セルフ影','Camera, light and self-shadow')} onClick={()=>set({camera:true})}>
        {t('カメラ・ライト','Scene')}　{v.scene}</Btn>
    </div>
    {!v.camera&&<strong className="text">{v.name}</strong>}
    <div>{label(lo,hi)} {v.rebase?' → '+label(0,hi-lo):''}　{countLabel(v.count,'キー','key')}</div>
    <label><input type="checkbox" checked={v.rebase} onChange={e=>set({rebase:e.target.checked})}/>{t('最初のキーを0 Fに移動','Start at frame zero')}</label>
    {v.local!=null&&<Switch options={[[ 'bake',t('追従を反映','Bake follow')],['raw',t('元のカメラキー','Original keys')]]}
        value={v.local?'raw':'bake'} change={v=>set({local:v==='raw'})}/>}
    {!v.camera&&v.others.length>0&&<label title={v.others.join(' / ')}><input type="checkbox" checked={v.ik} onChange={e=>set({ik:e.target.checked})}/>
        {t('未割り当てのIKも含める','Include unmapped IK')}　{v.others.length}</label>}
    {!v.camera&&v.omittedIk&&<p>{t('このモデルに対応するボーンがないIKの設定は書き出せません。','IK settings without a matching bone on this model cannot be exported.')}</p>}
    {!v.camera&&v.foreign&&<p>{t('外部親の設定はVMDに保存されません。','External parents are not stored in VMD files.')}</p>}
    {(v.skipped>0||v.missing>0||v.model&&v.scene>0)?<p>{t('対象外のキー','Excluded keys')}　{v.skipped+(v.camera?v.model:v.scene)}　{t('参照できないキー','Unavailable')}　{v.missing}</p>:null}
  </>
}
function Fields({v,kind,set}:{v:Stats,kind:string,set:(c:Settings)=>void}){
  const names=kind==='face'?[t('強さ','Weight')]:kind==='angle'?[t('画角','Field of view')]:kind==='distance'?[t('距離','Distance')]:
    [t('位置 X','Position X'),t('位置 Y','Position Y'),t('位置 Z','Position Z'),t('回転 X','Rotation X'),t('回転 Y','Rotation Y'),t('回転 Z','Rotation Z'),t('距離','Distance'),t('画角','Field of view')]
  const edit=(index:number,value:number)=>set({fields:v.fields.map((n,i)=>i===index?value:n)})
  const add=v.fields.length===1
  const uniform=()=>set({fields:v.fields.map((n,i)=>i===2||i===4?v.fields[0]:n)})
  return <>
    {v.scope&&<Switch options={[[ 'selected',t('選択キー','Selected')],['range',t('再生範囲','Range')],['all',t('全体','All')]]}
        value={v.scope} change={scope=>set({scope})}/>}
    {kind==='center'&&<label><input type="checkbox" checked={!!v.feet} onChange={e=>set({feet:e.target.checked})}/>{t('足のIKも移動','Move foot IK too')}</label>}
    <div>{v.range.join(' – ')} F　{countLabel(v.rows,'行','track')}　{countLabel(v.count,'キー','key')}</div>
    {v.fields.length>0&&<>
      <div className="adjust-grid">
        <b>{t('項目','Channel')}</b><b>{t('倍率','Scale')}</b><b>{t('加算','Add')}</b><b>{t('先頭のキー','First key')}</b>
        {v.example.map(([from,to],i)=><div key={i}>
          <span>{names[i]}</span>
          {add?<span/>:<NumberBox label={names[i]+t('の倍率',' scale')} precision={3} step={.1} v={v.fields[i*2]} onSet={x=>edit(i*2,x)}/>}
          <NumberBox label={names[i]+t('に加算',' offset')} precision={3} step={kind==='face'?.05:1} v={v.fields[add?0:i*2+1]} onSet={x=>edit(add?0:i*2+1,x)}/>
          <span>{from.toFixed(3)} → {to?.toFixed(3)??'—'}</span>
        </div>)}
      </div>
      <div className="strip">
        <button onClick={()=>set({fields:undefined})}>{t('数値をリセット','Reset values')}</button>
        {v.fields.length>=6&&<button onClick={uniform}>{t('YとZの倍率もXに合わせる','Use the X scale for Y and Z')}</button>}
      </div>
    </>}
  </>
}
export function AdjustPanel({s,kind}:{s:Workspace,kind:string}){
  const title=names()[kind]
  const [settings,change]=useState<Settings>({})
  const [review,show]=useState<Review|null>(null)
  const [busy,wait]=useState(false)
  const layers=kind==='layers',selection=kind==='selection',clean=kind.startsWith('clean')
  const input={...settings,kind,apply:false}
  const id=JSON.stringify([s.tab,s.v,input])
  useEffect(()=>{
    if(layers)return
    let current=true
    const timer=setTimeout(()=>{
      void invoke<Stats>('perform',{tab:s.tab,action:{op:'adjust',request:input}}).then(stats=>{
        if(current)show({id,stats})
      }).catch(e=>{if(current)show(prev=>({id,error:String(e),stats:prev?.stats}))})
    },55)
    return ()=>{current=false;clearTimeout(timer)}
  },[id])
  const set=(values:Settings)=>change({...settings,...values})
  const v=review?.stats
  const apply=async()=>{
    if(!v||!v.count||busy||review?.id!==id||review?.error)return
    wait(true)
    const ok=await send('adjust',{request:{...input,apply:true,stamp:v.stamp}},s.tab)
    wait(false)
    if(ok&&!selection)pane.set(null)
  }
  return <Dialog title={title} width={layers||clean||selection?370:463} footer={layers&&<button onClick={()=>pane.set(null)}>{t('閉じる','Close')}</button>}>
    {layers?<Corrections s={s}/>:<>
      {clean&&<p>{t('値、補間、物理演算の設定が同じキーが続く場合に、削除しても動きが変わらないキーだけを取り除きます。','When consecutive keys have the same values, interpolation and physics settings, only keys that can be removed without changing the motion are deleted.')}</p>}
      {v&&(selection?<ExportChoice v={v} set={set}/>:<Fields kind={kind} v={v} set={set}/>)}
      {review?.error&&<p className="adjust-error" role="alert">{review.error}</p>}
      <div className="strip"><span className="spring"/>
        <button onClick={()=>pane.set(null)}>{t('キャンセル','Cancel')}</button>
        <button disabled={!v?.count||busy||review?.id!==id||!!review?.error} className={clean?'danger':'prominent'} onClick={apply}>
          {clean?t('削除','Remove'):selection?t('保存先を選択…','Choose file…'):t('適用','Apply')}</button>
      </div>
    </>}
  </Dialog>
}
