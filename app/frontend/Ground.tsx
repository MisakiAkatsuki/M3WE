import {useEffect,useMemo,useRef,useState} from 'react'
import {burst,doc,pane,send,t} from './store'
import type {Workspace} from './store'
import {Panel} from './Panel'
import {Btn,NumberBox} from './widgets'

type Ground=Workspace['drawing']['ground']
const initial:Ground={enabled:true,brightness:1,opacity:.5,translucent:.5}

export function GroundPanel({s}:{s:Workspace}){
  const [g,set]=useState(s.drawing.ground)
  const [busy,wait]=useState(false)
  const changed=useRef(false),closing=useRef(false)
  const preview=useMemo(()=>burst((settings:Ground)=>closing.current||doc.get()?.tab!==s.tab?
    Promise.resolve():send('ground',{settings,apply:false},s.tab)),[s.tab])
  useEffect(()=>()=>{
    if(changed.current&&!closing.current&&s.tab===doc.get()?.tab)void send('ground',{settings:null,apply:false},s.tab)
    closing.current=true
  },[s.tab])
  function update(next:Partial<Ground>){
    const value={...g,...next}
    if(value.opacity>0&&value.opacity<1)value.translucent=value.opacity
    changed.current=true
    set(value)
    void preview(value)
  }
  async function finish(apply:boolean){
    if(busy)return
    closing.current=true
    wait(true)
    if(!changed.current||await send('ground',{apply,settings:apply?g:null},s.tab)){
      if(pane.get()==='ground'&&doc.get()?.tab===s.tab)pane.set(null)
    }else{
      closing.current=false
      wait(false)
    }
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
  return <Panel width={344} title={t('地面に落ちる影','Ground shadows')} close={()=>void finish(false)}>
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
    <p>{s.shadows==='off'?t('現在は「影なし」です。影の種類を切り替えると表示されます。','Select another shadow mode to see the result.'):
      floor?t('「接地影」では地面の影を常に表示します。','Ground shadow mode always shows the floor shadow.'):
      t('「適用」で変更をまとめて確定します。','Apply to save these changes together.')}</p>
    <div className="strip"><span className="spring"/>
      <button disabled={busy} onClick={()=>void finish(false)}>{t('キャンセル','Cancel')}</button>
      <button className="prominent" disabled={busy} onClick={()=>void finish(true)}>{t('適用','Apply')}</button>
    </div>
  </Panel>
}
