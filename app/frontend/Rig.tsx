import {useState} from 'react'
import {createPortal} from 'react-dom'
import {Panel} from './Panel'
import {t,send} from './store'
import type {Workspace} from './store'
import {Btn,Menu,Icon,NumberBox,Switch} from './widgets'
import './rig.css'

const lens=(i:number)=>t('カメラ '+(i+1),'Camera '+(i+1))
const lamp=(i:number)=>t('ライト '+(i+1),'Light '+(i+1))
const label=(kind:string)=>kind==='Ambient'?t('環境光','Ambient'):kind==='Point'?t('点光源','Point'):t('平行光源','Directional')
const rig=(action:unknown)=>send('rig',{action})
const follow=(action:string)=>send('follow',{action})
export const cameraItems=()=>[
  {label:t('カメラ','Camera'),run:()=>rig('AddCamera')},
  {label:t('ターゲットカメラ','Target camera'),run:()=>rig('AddTargetCamera')}
]
const cameraLabel=(r:Workspace['rig'],i:number)=>r.aimed.includes(i)?t('ターゲットカメラ ','Target camera ')+(i+1):lens(i)
export function lightItems(s:Workspace){
  return ['Directional','Point','Ambient'].map(kind=>({label:label(kind),disabled:s.rig.lights.length>=8,run:()=>rig({AddLight:kind})}))
}
export function createItems(s:Workspace){
  return [...cameraItems(),'',...lightItems(s)]
}
export function CameraViews({s}:{s:Workspace}){
  const r=s.rig
  const current=r.finder??r.out
  const options=[{label:t('出力に合わせる','Follow output'),checked:r.finder==null&&s.camera,run:()=>send('camera',{output:true})},'',
    ...Array.from({length:r.cameras},(_,i)=>({label:cameraLabel(r,i)+(r.out===i?t('  ・出力','  · Output'):''),checked:i===r.finder,run:()=>rig({Look:i})})), '',
    {label:t('カメラ追加','Add camera'),run:()=>rig('AddCamera')},
    {label:t('ターゲットカメラ追加','Add target camera'),run:()=>rig('AddTargetCamera')}]
  return <div className="rig-camera">
    <Switch label={t('視点','View')} value={s.camera?'output':'work'} change={view=>send('camera',{output:view==='output'})}
      options={[
        ['work',t('操作ビュー','Work view'),{icon:'model',content:<span>{t('操作ビュー','Work view')}</span>}],
        ['output',t('出力カメラ','Output camera'),{icon:'camera',content:s.camera&&r.cameras>1?lens(current):<span>{t('出力カメラ','Output camera')}</span>}],
      ]}/>
    <Menu tip={t('カメラ切替','Cameras')} items={options}/>
  </div>
}
export function Tracking({s}:{s:Workspace}){
  const r=s.rig
  return <Menu tip={t('カメラ追従','Camera tracking')} items={[
    {label:t('選択中のボーンに注目','Focus on selection'),disabled:!s.actors.length,run:()=>follow('Focus')},
    {label:t('ボーンを追従','Follow bone'),checked:r.anchor==='Bone',disabled:!s.actors.length,run:()=>follow('Bone')},
    {label:t('モデルの中心を追従','Follow model center'),checked:r.anchor==='Center',disabled:!s.actors.length,run:()=>follow('Center')},'',
    {label:t('編集中は出力カメラを使用','Use output camera while editing'),checked:r.edit,run:()=>follow('Edit')},
    {label:t('再生中は出力カメラを使用','Use output camera during playback'),checked:r.playback,run:()=>follow('Playback')}
  ]}>{t('追従','Follow')}</Menu>
}
function cameraValues(s:Workspace,frame:number,values:(number|null)[],perspective?:boolean){
  return send('cameraValues',{camera:s.rig.camera,frame,revision:s.revision,values,perspective},s.tab)
}
const emptyValues=() => Array<number|null>(8).fill(null)
const defaultValues=[0,8,0,0,0,0,-35,30]
const levelValues=[null,null,null,0,0,0,null,null]

function CameraFields({s,frame,close}:{s:Workspace,frame:number,close:()=>void}){
  const [original]=useState(()=>({s,frame}))
  const [fields,edit]=useState(emptyValues)
  const [perspective,project]=useState(s.rig.perspective)
  const lock=original.frame!==frame||original.s.tab!==s.tab||original.s.revision!==s.revision||
    original.s.rig.camera!==s.rig.camera||s.tick.playing
  const source=original.s.tick.values
  const names=original.s.labels
  function set(i:number,n:number){edit(a=>a.map((v,k)=>i===k?n:v))}
  return createPortal(<Panel width={324} title={lens(original.s.rig.camera)+'  ·  '+original.frame+' F'} close={close}>
    <div className="strip">
      <Switch value={perspective?'view':'flat'} options={[['view',t('透視投影','Perspective')],['flat',t('平行投影','Orthographic')]]} change={id=>project(id==='view')}/>
      <span className="spring"/>
      <Btn tip={t('構図を初期値に戻す。投影方法は維持','Reset framing and keep projection')}
        onClick={()=>edit(defaultValues)}>{t('初期値','Defaults')}</Btn>
    </div>
    {[0,3,6].map(from=><section key={from}>
      <div className="strip">
        <strong>{[t('注視点','Target'),t('回転  °','Rotation  °'),t('レンズ','Lens')][from/3]}</strong>
        <span className="spring"/>
        {from===3&&<Btn tip={t('3軸の角度をすべて0°にする','Set all angles to 0°')}
          onClick={()=>edit(a=>a.map((v,k)=>levelValues[k]??v))}>{t('回転をゼロに','Zero rotation')}</Btn>}
      </div>
      <div className="axis-values">{names.slice(from,from+3).map((name,n)=>{
        const i=from+n
        return <label key={i} className={from<6?'ch'+n:''}>{from<6?'XYZ'[n]:name}
          <NumberBox label={name} precision={4} step={.1} v={fields[i]??source[i]} min={i===7?1:-100000} max={i===7?179:100000}
            onSet={value=>set(i,value)}/>
        </label>
      })}</div>
    </section>)}
    {lock&&<p className="danger">{t('編集対象が変わりました。数値入力を開き直してください。','Reopen the editor for the current camera and frame.')}</p>}
    <div className="strip"><span className="spring"/>
      <button onClick={close}>{t('キャンセル','Cancel')}</button>
      <button className="prominent" disabled={lock} onClick={async()=>{
        if(await cameraValues(original.s,original.frame,fields,perspective))close()
      }}>{t('まとめて登録','Apply as one key')}</button>
    </div>
  </Panel>,document.body)
}

function LightDirections({s}:{s:Workspace}){
  const run=(preset:string)=>send('lightPreset',{light:s.rig.light,preset},s.tab)
  if(s.rig.lights[s.rig.light].kind!=='Directional')
    return <Btn tip={t('このフレームのライトを初期化','Reset light at this frame')} onClick={()=>run('Reset')}>{t('初期化','Reset')}</Btn>
  return <Menu tip={t('現在のフレームに方向を登録。色は維持','Key a direction and keep the current color')} items={[
    ...[['UpperRight',t('右上から','Upper right')],['UpperLeft',t('左上から','Upper left')],['Top',t('真上から','Above')],
      ['Front',t('正面から','Front')],['Backlight',t('逆光','Backlight')]].map(([id,label])=>({label,run:()=>run(id)})),
    '',{label:t('方向と色を初期化','Reset direction and color'),run:()=>run('Reset')}
  ]}>{t('方向プリセット','Direction presets')}</Menu>
}

export function RigDetails({s,light,frame}:{s:Workspace,light:boolean,frame:number}){
  const [numerical,edit]=useState(false)
  const r=s.rig,cuts=Object.entries(r.cuts)
  const i=r.camera,used=i===r.base||cuts.some(([_,n])=>n===i)
  const l=r.lights[r.light]
  if(light)return <div className="rig-info">
    <div className="strip">
      <Menu className="light-selector" tip={t('ライトを選択','Select light')} items={r.lights.map((item,index)=>({
        label:lamp(index)+' ・ '+label(item.kind),checked:index===r.light,run:()=>rig({Light:index})}))}>
        <span><span>{lamp(r.light)}</span><span>{label(l.kind)}</span></span></Menu>
      <span className="spring"/>
      <Btn tip={l.off?t('点灯','Turn on'):t('消灯','Turn off')} icon={l.off?'hidden':'light'} active={!l.off} onClick={()=>rig('ToggleLight')}/>
      <Menu tip={t('ライト追加','Add light')} icon="plus" arrow={false} items={lightItems(s)}/>
      <Btn tip={t('ライト削除','Delete light')} icon="delete" disabled={r.light===0} onClick={()=>rig('RemoveLight')}/>
    </div>
    <div className="strip"><LightDirections s={s}/></div>
  </div>
  return <div className="rig-info">
    <div className="strip">
      <Menu tip={t('編集するカメラ','Edit camera')} items={Array.from({length:r.cameras},(_,n)=>({
        label:cameraLabel(r,n),checked:i===n,run:()=>rig({SelectCamera:n})}))}>{lens(i)}</Menu>
      <span className="spring"/>
      <Btn tip={t('構図を確認','Look through camera')} icon="camera" active={r.finder===i} onClick={()=>rig({Look:i})}/>
      <Menu tip={t('今の構図でカメラ追加','Add camera from view')} icon="plus" arrow={false} items={cameraItems()}/>
      <Btn tip={i===0?t('最初のカメラは削除できません','Cannot remove first camera'):used?t('出力に使用中','Used by output'):t('カメラ削除','Remove camera')} disabled={!i||used} icon="delete" onClick={()=>rig('RemoveCamera')}/>
    </div>
    <div className="strip">
      <Btn tip={t('操作ビューの構図をキーに登録','Key the current work view')} disabled={s.camera} onClick={()=>send('bindView')}>{t('構図を登録','Key view')}</Btn>
      <Btn tip={t('最初の切替まで使うカメラ','Default before first cut')} active={r.base===i} onClick={()=>rig('Base')}>{t('基本カメラ','Default')}</Btn>
      <span className="spring"/>
      <Btn tip={t('この位置で出力カメラを切り替える','Cut to this camera here')} icon="key" active={r.cuts[frame]===i} onClick={()=>rig('Cut')}>{t('切替','Cut')}</Btn>
    </div>
    <div className="strip">
      <Switch value={r.perspective?'view':'flat'} options={[[ 'view',t('透視','Perspective')],['flat',t('平行','Ortho')]]} change={id=>cameraValues(s,frame,emptyValues(),id==='view')}/>
      <span className="spring"/>
      <Btn disabled={s.tick.playing} tip={t('注視点・角度・レンズを一度に変更','Edit the target, angles and lens together')} onClick={()=>edit(true)}>{t('数値入力…','Values…')}</Btn>
    </div>
    {numerical&&<CameraFields s={s} frame={frame} close={()=>edit(false)}/>}
    <div className="rig-status"><span>{t('出力','Output')}</span><span className="spring"/><Icon name="camera" size={14}/>{lens(r.out)}</div>
    {cuts.length>0&&<div className="cut-points">{cuts.map(([f,n])=><div className="strip" key={f}>
      <button aria-current={frame===Number(f)} onClick={()=>send('seek',{frame:Number(f)})}>{f} F<span className="spring"/>{lens(n)}</button>
      <Btn tip={t('切替を削除','Remove cut')} icon="close" onClick={()=>send('editCut',{from:+f})}/>
    </div>)}</div>}
  </div>
}
