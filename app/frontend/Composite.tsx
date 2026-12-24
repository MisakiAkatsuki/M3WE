import {Btn,CommandStrip,Icon,Menu,divider} from './widgets'
import {CaptureTools,Stage} from './Stage'
import {ProjectNav} from './Sequence'
import {Layers} from './CompositeTimeline'
import {Inspector} from './CompositeInspector'
import {drag} from './compositeEditor'
import {useMedia} from './Media'
import type {Desk,Compare} from './compositeEditor'
import {bound,names,presetKeys} from './compositeModel'
import {atom,send,t,panelSides} from './store'
import {EdgeGrip} from './Dock'
import type {Workspace} from './store'
import './composite.css'

export function toggleComposite(s:Workspace,open:boolean){
  if(s.compositeOpen!==open)return send('composite',{control:{kind:'open',open}},s.tab)
}
export function CompositeToggle({s}:{s:Workspace}){
  return <div className="comp-toggle switch" role="group" aria-label={t('作業画面','Workspace')}>
    <Btn active={!s.compositeOpen} tip={s.project.active===0?t('シーンの配置と区間を編集','Arrange and trim scenes'):t('モデルとアニメーションの編集','Edit models and animation')} onClick={()=>toggleComposite(s,false)}>{t('編集','Edit')}</Btn>
    <Btn active={s.compositeOpen} tip={t('調整レイヤーとエフェクトを編集','Edit adjustment layers and effects')} onClick={()=>toggleComposite(s,true)}>{t('コンポジット','Compositing')}</Btn>
  </div>
}
function Toolbar({desk:d}:{desk:Desk}){
  const views:[Compare,string][]=[['before',t('元の映像','Before')],['split',t('左右比較','Split')],['after',t('適用後','After')]]
  const preset=d.stack.preset??(d.layers.length?null:'plain')
  return <CommandStrip className="comp-toolbar" grip={<><EdgeGrip panel="preview"/><ProjectNav s={d.s}/></>}>
    {d.s.project.active===0?<><Icon name="sequence"/><strong>{t('シーケンス全体','Full sequence')}</strong></>:<><Icon name="camera"/><strong>{t('出力カメラ','Output camera')}</strong></>}
    {divider}
    <div className="switch" role="group" aria-label={t('比較表示','Comparison')}>
      {views.map(([key,name])=><Btn key={key} tip={key==='split'?t('境界線を左右にドラッグして比較','Drag the divider to compare'):name}
        active={d.mode===key&&!d.mask&&!d.picker} onClick={()=>d.view(key)}>{name}</Btn>)}
    </div>
    <span className="spring"/>
    {d.testing&&<span className="comp-trial text" role="status">{t('プレビュー','Preview')} · {t(...names[d.testing])}</span>}
    <span className="comp-caption">{t('プリセット','Preset')}</span>
    <Menu className="comp-preset" tip={t('ポインターか上下キーでプレビュー。選ぶと調整レイヤーを置き換えます','Hover or use arrow keys to preview. Choose to replace the layers.')}
      resetPreview={d.resetPreview} items={presetKeys.map(k=>({...d.presetItem(k),checked:preset===k}))}>
      <span className="text">{preset?t(...names[preset]):t('カスタム','Custom')}</span>
    </Menu>
    {d.current&&<Btn active={d.gallery} tip={t('プリセットを画像で比較','Browse preset thumbnails')} onClick={d.toggleGallery}>{t('一覧','Browse')}</Btn>}{divider}
    <CaptureTools final/>
  </CommandStrip>
}
function Overlay({desk:d}:{desk:Desk}){
  if(d.picker||d.mask){
    const target=d.targets.find(([n])=>n===d.current?.target)?.[1]??t('対象なし','Unavailable')
    return <div className={'comp-masking'+(d.picker?' picking':'')} onPointerDown={e=>{
      if(!d.picker||e.button!==0)return
      const r=e.currentTarget.getBoundingClientRect()
      void d.pick([(e.clientX-r.x)/r.width,(e.clientY-r.y)/r.height])
    }}>
      <span className="comp-badge">{d.picker?t('適用先をクリック　Esc でキャンセル','Click the subject · Esc to cancel'):t('マスク　','Mask · ')+target}</span>
    </div>
  }
  if(d.mode!=='split')return null
  const set=(ratio:number)=>d.setWipe(bound(ratio,.01,.99))
  return <>
    {d.wipe>.12&&<span className="comp-badge before">{t('元の映像','Before')}</span>}
    {d.wipe<.88&&<span className="comp-badge after">{t('適用後','After')}</span>}
    <div className="comp-divider" role="slider" tabIndex={0} aria-valuenow={Math.round(d.wipe*100)} aria-valuemin={1} aria-valuemax={99}
      aria-label={t('比較位置','Split position')} title={t('左右にドラッグ　ダブルクリックで中央','Drag left or right · Double-click to center')}
      style={{left:(d.wipe*100)+'%'}} onDoubleClick={()=>set(.5)}
      onKeyDown={e=>{
        if(['ArrowLeft','ArrowRight','Home','End'].includes(e.key)){
          e.preventDefault()
          set(e.key==='Home'?0:e.key==='End'?1:d.wipe+(e.key==='ArrowLeft'?-.01:.01)*(e.shiftKey?10:1))
        }
      }} onPointerDown={e=>{
        const r=e.currentTarget.parentElement!.getBoundingClientRect()
        drag(e,v=>set((v.clientX-r.x)/r.width),()=>d.setWipe(d.wipe))
      }}><span><Icon name="left" size={13}/><Icon name="right" size={13}/></span>
    </div>
  </>
}
// This is the workspace layout, independent of which scene owns the effects.
const defaults={width:352,height:232}
const panelSize=atom(defaults)
function CompositeDivider({axis,leading}:{axis:'width'|'height',leading:boolean}){
  const vertical=axis==='width'
  const label=vertical?t('エフェクトパネルの幅','Effects width'):t('レイヤーパネルの高さ','Layers height')
  const min=vertical?300:142
  const max=Math.max(min,Math.floor(vertical?Math.min(560,innerWidth*.43):innerHeight*.52))
  const value=bound(panelSize.use()[axis],min,max)
  const change=(size:number)=>panelSize.set({...panelSize.get(),[axis]:bound(size,min,max)})
  const move=(delta:number)=>change(value+(leading?delta:-delta))
  return <div className={'comp-resize '+axis} role="separator" tabIndex={0} aria-label={label}
    aria-orientation={vertical?'vertical':'horizontal'} aria-valuemin={min} aria-valuemax={max} aria-valuenow={value}
    title={label+t('　ダブルクリックで標準に戻す',' · Double-click to reset')} onDoubleClick={()=>change(defaults[axis])}
    onKeyDown={e=>{
      const step=e.shiftKey?32:8
      if(e.key===(vertical?'ArrowRight':'ArrowDown'))move(step)
      else if(e.key===(vertical?'ArrowLeft':'ArrowUp'))move(-step)
      else if(e.key==='Home')change(min)
      else if(e.key==='End')change(max)
      else return
      e.preventDefault()
      e.stopPropagation()
    }}
    onPointerDown={e=>{if(!e.button)drag(e,v=>move(vertical?v.clientX-e.clientX:v.clientY-e.clientY),()=>change(value))}}/>
}
export function CompositeWorkspace({s}:{s:Workspace}){
  const {desk}=useMedia()
  const {effectsLeft,layersTop}=panelSides.use()
  const {width,height}=panelSize.use()
  return <div id="project-desk" role="tabpanel" aria-labelledby="active-project-tab" className="comp" data-left={effectsLeft} data-top={layersTop} style={{'--inspector':width+'px','--layers':height+'px'} as React.CSSProperties}>
    <Stage s={s} composite={{toolbar:<Toolbar desk={desk}/>,overlay:<Overlay desk={desk}/>,jump:desk.jump}}/>
    <CompositeDivider axis="height" leading={layersTop}/>
    <Layers desk={desk}/>
    <CompositeDivider axis="width" leading={effectsLeft}/>
    <Inspector desk={desk}/>
  </div>
}
