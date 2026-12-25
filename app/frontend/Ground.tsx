import {useState} from 'react'
import {send,t} from './store'
import type {Workspace} from './store'
import {PreviewDialog} from './PreviewDialog'
import {Btn,NumberBox} from './widgets'

type Ground=Workspace['drawing']['ground']
const initial:Ground={enabled:true,brightness:1,opacity:.5,translucent:.5}

export function GroundPanel({s}:{s:Workspace}){
  const [g,set]=useState(s.drawing.ground)
  function update(next:Partial<Ground>){
    const value={...g,...next}
    if(value.opacity>0&&value.opacity<1)value.translucent=value.opacity
    set(value)
    void send('ground',{settings:value,apply:true},s.tab)
  }
  const blend=g.opacity>0&&g.opacity<1
  const floor=s.shadows==='floor'
  const slider=(label:string,value:number,max:number,step:number,change:(v:number)=>void)=>
    <div className="strip">
      <span>{label}</span>
      <input aria-label={label} type="range" min={0} max={max} step={step} value={value}
        style={{flex:1,minWidth:50}} onChange={e=>change(+e.target.value)}/>
      <NumberBox v={value} label={label} min={0} max={max} step={step} precision={step<1?2:0} onSet={change}/>
    </div>
  return <PreviewDialog tool="ground" s={s} title={t('地面に落ちる影','Ground shadows')}>
    <div className="strip">
      <label><input type="checkbox" checked={floor||g.enabled} disabled={floor}
        onChange={e=>update({enabled:e.target.checked})}/>{t('表示','Visible')}</label>
      <label><input type="checkbox" checked={blend}
        onChange={e=>update({opacity:e.target.checked?(g.translucent>0&&g.translucent<1?g.translucent:.5):1})}/>{t('半透明','Translucent')}</label>
      <span className="spring"/>
      <Btn tip={t('影の設定を初期値に戻す','Reset ground shadow settings')} onClick={()=>update(initial)}>{t('初期値','Reset')}</Btn>
    </div>
    {slider(t('明るさ','Brightness'),g.brightness,2,.01,brightness=>update({brightness}))}
    {slider(t('不透明度 %','Opacity %'),Math.round(g.opacity*100),100,1,value=>update({opacity:value/100}))}
    {s.shadows==='off'?<p>{t('地面に影を表示するには、影の方式を「影なし」以外に変更してください。','Choose a shadow mode other than Off to show shadows on the ground.')}</p>:
      floor&&<p>{t('「接地影」では地面の影を常に表示します。','Ground shadow mode always shows the floor shadow.')}</p>}
  </PreviewDialog>
}
