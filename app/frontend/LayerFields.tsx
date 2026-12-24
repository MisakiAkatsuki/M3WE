import {commandKey} from './platform'
import {useEffect,useState} from 'react'
import {t} from './store'
import {composing} from './typing'
import {Btn,NumberBox} from './widgets'
import type {Desk} from './compositeEditor'
import {lengthOf,joinWidth} from './compositeModel'
import type {Layer,Title} from './compositeModel'

type Props={desk:Desk}
let availableFonts:Promise<string[]>|undefined
function FontFamily({desk:d}:Props){
  const l=d.current,font=l.text!.font
  const [options,set]=useState<string[]>([])
  useEffect(()=>{
    let open=true
    availableFonts??=d.request<string[]>('fonts').catch(()=>{availableFonts=undefined;return []})
    availableFonts.then(list=>{if(open)set(list)})
    return ()=>{open=false}
  },[])
  return <select aria-label={t('フォント','Font family')} value={font} onChange={e=>d.edit(l.id,a=>a.text!.font=e.target.value)}>
    {!options.includes(font)&&<option>{font}</option>}
    {options.map(item=><option key={item}>{item}</option>)}
  </select>
}
const hex=(c:number[])=>'#'+c.map(n=>n.toString(16).padStart(2,'0')).join('')
function TextBody({desk:d}:Props){
  const l=d.current,value=l.text!.body
  const [draft,set]=useState<string|null>(null)
  const change=(v:string)=>{
    const body=v.replace(/\0/g,'').split('\n',128).join('\n')
    set(null)
    if(body!==value)d.edit(l.id,c=>c.text!.body=body)
  }
  return <textarea className="title-body" value={draft??value} maxLength={4096} spellCheck={false}
    aria-label={t('テキスト内容','Text content')} placeholder={t('文字を入力','Enter text')}
    onChange={e=>(e.nativeEvent as InputEvent).isComposing?set(e.target.value):change(e.target.value)}
    onCompositionEnd={e=>change(e.currentTarget.value)}
    onBlur={e=>{if(draft!=null)change(e.currentTarget.value)}}
    onKeyDown={e=>{if(!composing(e)&&(e.key==='Escape'||commandKey(e)&&e.key==='Enter'))e.currentTarget.blur()}}/>
}
export function TitleStyle({desk:d}:Props){
  const l=d.current,body=l.text!
  const set=(fn:(v:Title)=>void)=>d.edit(l.id,c=>fn(c.text!))
  const numeric=(k:'size'|'spacing'|'leading'|'stroke'|'shadow',label:string,min:number,max:number)=>
    <label><span>{label}</span><NumberBox label={label} v={body[k]} min={min} max={max} onSet={v=>set(b=>b[k]=v)}/></label>
  const color=(k:'fill'|'outline',label:string)=>
    <label><span>{label}</span><input aria-label={label} type="color" value={hex(body[k])}
      onChange={e=>set(b=>b[k]=e.target.value.slice(1).match(/../g)!.map(x=>parseInt(x,16)))}/></label>
  return <div className="title-style">
    <TextBody desk={d}/>
    <div className="comp-subject">
      <FontFamily desk={d}/>
      <Btn className="title-bold" tip={t('太字','Bold')} active={body.bold} onClick={()=>set(b=>b.bold=!b.bold)}>B</Btn>
    </div>
    <div className="title-controls">
      {numeric('size',t('サイズ','Size'),4,1024)}
      <div className="title-align" role="group" aria-label={t('文字揃え','Text alignment')}>{(['left','center','right'] as const).map((a,i)=>
        <Btn key={a} icon={(['alignLeft','alignCenter','alignRight'] as const)[i]}
          tip={[t('左揃え','Align left'),t('中央揃え','Center'),t('右揃え','Align right')][i]}
          active={a===body.align} onClick={()=>set(b=>b.align=a)}/>)}</div>
      {numeric('spacing',t('字間','Tracking'),-256,512)}
      {numeric('leading',t('行間','Leading'),-512,1024)}
      {color('fill',t('文字色','Fill'))}{color('outline',t('縁の色','Outline'))}
      {numeric('stroke',t('縁の太さ','Stroke'),0,64)}{numeric('shadow',t('影の濃さ','Shadow'),0,100)}
    </div>
  </div>
}

export function TransitionField({frames,max,change,label=t('ディゾルブ','Dissolve')}:
  {frames:number,max:number,change:(frames:number)=>void,label?:string}){
  return <div className="comp-field join-field"><span className="text" title={label}>{label}</span>
    <div className="comp-length">
      <Btn icon="dissolve" active={frames>0} tip={frames?t('カットに戻す','Use hard cut'):t('ディゾルブを適用','Apply dissolve')}
        onClick={()=>change(frames?0:Math.min(12,max))} disabled={!max}/>
      <NumberBox label={label+t('の長さ',' length')} min={0} max={max} v={frames} disabled={!max} onSet={change}/><span>F</span>
    </div>
  </div>
}
export function neighbor(layers:Layer[],l:Layer){
  const i=layers.indexOf(l),a=layers[i-1],b=layers[i+1]
  const before=a&&a.end+1===l.start&&!!a.text===!!l.text?a:undefined
  const after=b&&l.end+1===b.start&&!!l.text===!!b.text?b:undefined
  return {before,after}
}
export function FadeFields({desk:d}:Props){
  const l=d.current,{before,after}=neighbor(d.layers,l)
  function pair(a:Layer,b:Layer,isIn:boolean){
    const name=isIn?t('前から','From previous'):t('次へ','To next')
    const two=before&&after
    return <TransitionField frames={joinWidth(a,b)} max={Math.min(lengthOf(a),lengthOf(b))}
      label={two?name:t('ディゾルブ','Dissolve')} change={n=>d.dissolve(a,n)}/>
  }
  const n=lengthOf(l)-1
  return <>
    <div className="comp-field">
      <span>{t('フェード','Fade')}</span>
      <div className="comp-length fade-fields">
        <span>IN</span><NumberBox label={t('フェードイン','Fade in')} v={l.fadeIn} min={0} max={n}
          disabled={!n||!!before?.join?.frames} onSet={v=>d.edit(l.id,c=>c.fadeIn=v)}/>
        <span>OUT</span><NumberBox label={t('フェードアウト','Fade out')} v={l.fadeOut} min={0} max={n}
          disabled={!n||!!l.join?.frames} onSet={v=>d.edit(l.id,c=>c.fadeOut=v)}/><span>F</span>
      </div>
    </div>
    {before&&pair(before,l,true)}
    {after&&pair(l,after,false)}
  </>
}
