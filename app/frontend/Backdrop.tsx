import {useLayoutEffect,useState} from 'react'
import {Panel} from './Panel'
import {pane,panelLabel,t,send} from './store'
import type {Layer,Workspace,Args} from './store'
import {Btn,NumberBox,Menu,Switch} from './widgets'

function change(kind:string,payload:Args={}){return send('background',{command:{kind,...payload}})}
type Mode=Workspace['backdrop']['work']['mode']
function Placement({s,l,unit,patch,still=false,work=false}:{
  s:Workspace,l:Layer,unit:string,patch:(p:Args)=>void,still?:boolean,work?:boolean
}){
  const b=work?s.backdrop.work:s.backdrop
  const percent=unit==='%'
  return <>
    <div className="pair">
      {([['X','x'],['Y','y'],[t('倍率 %','Scale %'),'scale'],[t('不透明度 %','Opacity %'),'opacity']] as const).map(([title,k])=>{
        const position=k==='x'||k==='y'
        const ratio=position?(percent?100/Math.max(1,b.basis[Number(k==='y')]):1):100
        const field=position?title+' '+unit:title
        return <label key={k}>{field}<NumberBox label={field} v={l[k]*ratio} precision={position?percent?2:0:1}
          min={position?percent?-1000:-1e6:k==='scale'?1:0} max={position?percent?1000:1e6:k==='opacity'?100:1e4}
          onSet={n=>patch({[k]:position?Math.round(n/ratio):n/ratio})}/></label>
      })}
    </div>
    <div className="strip">
      <Switch value={l.cover?'fill':'fit'} options={[[ 'fit',t('全体表示','Fit')],['fill',t('枠いっぱい','Fill')]]} change={v=>patch({cover:v==='fill'})}/>
      <label><input type="checkbox" checked={l.flip} onChange={()=>patch({flip:!l.flip})}/>{t('左右反転','Flip')}</label>
      <span className="spring"/>
      <Btn icon="undo" disabled={!l.x&&!l.y&&l.scale===1} tip={t('位置と倍率を初期化','Reset position and scale')}
        onClick={()=>work?change('resetReference'):change('reset',{still})}/>
    </div>
    {l.movie&&<div className="strip"><label>{t('開始','Start')}<NumberBox label={t('動画の開始','Movie start')} min={-1e6} max={1e6} v={b.offset} onSet={offset=>patch({offset})}/> F</label>
      <span className="spring"/>
      <Btn tip={t('現在のフレームから動画を開始','Start video at the playhead')} onClick={()=>change(work?'referenceHere':'startHere')}>{t('現在位置','Here')}</Btn>
      <Btn tip={t('0 Fから動画を開始','Start video at frame 0')} disabled={!b.offset} onClick={()=>patch({offset:0})}>0 F</Btn>
      <Btn tip={t('動画の開始位置に移動','Go to video start')} disabled={b.offset<0||b.offset>s.end} onClick={()=>work?send('seek',{frame:b.offset}):change('goToStart')}>{t('開始へ','Go to start')}</Btn>
    </div>}
  </>
}

function Units({basis,unit,choose}:{basis:number[],unit:string,choose:(unit:string)=>void}){
  return <div className="strip">
    <span>{t('位置の単位','Position units')}</span>
    <Switch value={unit} options={[['px','px'],['%','%']]} change={choose}/>
    <span className="spring"/><span className="faint" title={t('位置の基準サイズ','Reference size')}>{basis.join(' × ')} px</span>
  </div>
}

function Color({rgb,work=false}:{rgb:number[],work?:boolean}){
  const value='#'+rgb.map(n=>n.toString(16).padStart(2,'0')).join('')
  return <label>{t('背景色','Color')}<input type="color" value={value} onChange={e=>
    change(work?'workColor':'color',{rgb:e.target.value.slice(1).match(/../g)!.map(v=>parseInt(v,16))})}/></label>
}

const workTitle=()=>t('操作ビューの背景','Work view background')
const outputSettings=()=>t('出力の背景設定…','Output background settings…')
const same=()=>t('出力と同じ','Match output')
const solid=()=>t('単色','Solid color')
const trace=()=>t('トレース用の画像・動画を開く…','Open tracing image or video…')
const setMode=(mode:Mode)=>change('workMode',{mode})

export async function openWorkBackground(s:Workspace,pick=false){
  if(s.camera&&!await send('camera',{output:false},s.tab))return
  pane.set('work-background')
  if(pick)await change('openReference')
}

export function BackgroundMenu({s}:{s:Workspace}){
  const w=s.backdrop.work
  const title=workTitle()+'…'
  const label=w.mode==='output'?same():w.mode==='solid'?solid():w.layer?.name
  const output={label:outputSettings(),run:()=>pane.set('backdrop')}
  return <Menu tip={s.camera?t('出力の背景','Output background'):workTitle()+' · '+label} items={s.camera?[
    output,{label:title,run:()=>openWorkBackground(s)}
  ]:[
    workTitle(),
    {label:same(),checked:w.mode==='output',run:()=>setMode('output')},
    {label:solid(),checked:w.mode==='solid',run:()=>{void setMode('solid');pane.set('work-background')}},
    ...(w.layer?[{label:t('トレース用の画像・動画','Tracing image or video'),checked:w.mode==='reference',run:()=>setMode('reference')}]:[]),
    {label:w.layer?t('トレース素材を差し替え…','Replace tracing media…'):trace(),disabled:w.loading,run:()=>openWorkBackground(s,true)},
    {label:t('操作ビューの背景設定…','Work view background settings…'),run:()=>openWorkBackground(s)},'',output
  ]}>{t('背景','Background')}</Menu>
}

export function WorkBackdrop({s}:{s:Workspace}){
  const [unit,choose]=useState('px')
  useLayoutEffect(()=>{
    const register=(owner:string|null)=>void send('referenceTarget',{window:panelLabel,owner},null)
    register(s.tab)
    return ()=>register(null)
  },[s.tab])
  const b=s.backdrop.work
  const l=b.layer
  const patch=(p:Args)=>change('placeReference',p)
  const use=(mode:Mode)=>mode==='reference'&&!l?change('openReference'):setMode(mode)
  return <Panel title={workTitle()} width={360}>
    <Switch label={workTitle()} value={b.mode} change={use} options={[
      ['output',same()],['solid',solid()],['reference',t('画像・動画','Image or video')]
    ]}/>
    {s.camera&&<Btn tip={t('操作ビューに切り替える','Switch to work view')} onClick={()=>send('camera',{output:false})}>{t('操作ビューに切り替え','Switch to work view')}</Btn>}
    {b.loading&&<p role="status">{t('読み込み中…','Loading…')}</p>}
    {!s.camera&&<p>{t('この画面に画像や動画を1つドロップすると、トレース素材として使えます。','Drop one image or video in this window to use it for tracing.')}</p>}
    {b.mode==='output'?<>
      <p>{t('出力カメラと同じ背景を表示します。','The work view uses the output camera’s background.')}</p>
      <div className="strip"><Btn tip={outputSettings()} onClick={()=>pane.set('backdrop')}>{outputSettings()}</Btn></div>
    </>:<>
      <p>{t('この背景は操作ビュー専用です。画像コピーや書き出しには含まれません。','Only shown in the work view. Copied frames and exports keep the output background.')}</p>
      {b.mode==='reference'&&l&&<section>
        <div className="strip">
          <strong className="text" title={l.name}>{l.name}</strong><span className="spring"/>
          <Btn disabled={b.loading} icon="open" tip={trace()} onClick={()=>change('openReference')}>{t('差し替え…','Replace…')}</Btn>
          <Btn icon="delete" tip={t('トレース素材を取り外す','Remove tracing media')} onClick={()=>change('clearReference')}/>
        </div>
        {l.missing&&<p role="alert">{t('ファイルを開けません。［差し替え］で選び直してください。','Cannot open this file. Choose Replace to locate it.')}</p>}
        <Units basis={b.basis} unit={unit} choose={choose}/>
        <Placement s={s} l={l} unit={unit} patch={patch} work/>
        {l.movie&&<label><input type="checkbox" checked={!s.rig.playback} onChange={()=>send('follow',{action:'Playback'})}/>
          {t('再生中も操作ビューを表示','Keep work view during playback')}</label>}
      </section>}
      <section><div className="strip"><Color rgb={b.color} work/><span className="spring"/>
        <label><input type="checkbox" checked={s.grid} onChange={()=>send('grid')}/>{t('床グリッド','Floor grid')}</label>
      </div></section>
    </>}
  </Panel>
}

export function Backdrop({s}:{s:Workspace}){
  const [unit,choose]=useState('px')
  const b=s.backdrop
  function layer(l:Layer|null,still:boolean){
    const patch=(p:Args)=>change('place',{...l,still,offset:b.offset,...p})
    const title=still?t('追加画像','Overlay image'):t('画像・動画','Image or video')
    return <section>
      <div className="strip">
        <b className="section-title">{title}</b><span className="spring"/>
        <Btn icon="open" tip={t('ファイルを選択','Choose file')} onClick={()=>change('open',{still})}>{l?t('差し替え…','Replace…'):t('開く…','Open…')}</Btn>
        {l&&<Btn icon="delete" tip={t('取り外す','Remove')} onClick={()=>change('clear',{still})}/>}
      </div>
      {l&&<>
        <label title={l.name}><input type="checkbox" checked={l.visible} onChange={()=>patch({visible:!l.visible})}/><span className="text">{l.name}</span></label>
        <Placement s={s} l={l} unit={unit} patch={patch} still={still}/>
      </>}
    </section>
  }
  const options=[t('なし','None'),t('カメラ','Camera'),t('カメラの複製','Duplicate view'),t('背景動画','Movie')]
  return <Panel title={t('出力の背景','Output background')} width={360}>
    <div className="strip">
      <label><input type="checkbox" checked={b.active} onChange={()=>change('toggle')}/>{t('背景を表示','Show background')}</label>
      <span className="spring"/>
      <Color rgb={b.color}/>
    </div>
    {(b.primary||b.still)&&<Units basis={b.basis} unit={unit} choose={choose}/>}
    {layer(b.primary,false)}
    {layer(b.still,true)}
    {b.primary&&b.still&&<label><input type="checkbox" checked={b.top} onChange={()=>change('order')}/>{t('追加画像を手前に表示','Overlay image in front')}</label>}
    <section><div className="strip"><span>{t('ステージのスクリーン','Stage screen')}</span><span className="spring"/>
      <Menu tip={t('映像ソース','Screen source')} items={options.map((label,mode)=>({label,checked:mode===b.screen,run:()=>change('screen',{mode})}))}>{options[b.screen]}</Menu>
    </div></section>
  </Panel>
}
