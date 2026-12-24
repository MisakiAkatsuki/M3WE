import type {Workspace} from './store'
import {t,send} from './store'
import {Btn,ScrubField} from './widgets'
import {FocusPicker,type Focus} from './FocusPicker'

type Gaze={enabled:boolean,focus:Focus|null,eyes:number,head:number,neck:number}
export type GazeState={channels:boolean[],setting:Gaze|null}

export function GazeControl({s}:{s:Workspace}){
  const info=s.rig.gaze
  if(!info)return null
  const current=info.setting
  const values=current??{enabled:false,focus:null,eyes:90,head:45,neck:20}
  const edit=(update:Partial<Gaze>|null)=>send('gaze',{
    actor:s.actor,revision:s.revision,setting:update?{...values,...update}:null
  },s.tab)
  const controls=[['eyes',t('目','Eyes')],['head',t('頭','Head')],['neck',t('首','Neck')]] as const
  const actor=s.actors[s.actor]
  return <details className="tracking-section">
    <summary>{t('視線の追従','Gaze tracking')}{values.enabled&&<span> · {values.focus==null?t('出力カメラ','Output camera'):
      values.focus.kind==='point'?t('座標','Point'):s.actors[values.focus.actor]?.name}</span>}</summary>
    <div className="rig-info">
      <div className="strip">
        <label><input type="checkbox" checked={values.enabled} onChange={e=>void edit({enabled:e.target.checked})}/>
          {t('追従','Track gaze')}</label>
        <span className="text faint" title={actor?.name}>{actor?.name}</span><span className="spring"/>
        <Btn disabled={!current} tip={t('このモデルの視線設定を削除','Clear gaze settings for this model')}
          onClick={()=>edit(null)}>{t('リセット','Reset')}</Btn>
      </div>
      <span className="tracking-label">{t('視線の対象','Gaze target')}</span>
      <FocusPicker s={s} label={t('視線の対象','Gaze target')} value={values.focus}
        empty={t('出力カメラ','Output camera')} set={focus=>void edit({focus,enabled:true})}/>
      <div className="tracking-strength">{controls.map(([id,name],i)=>info.channels[i]&&
        <ScrubField key={id} label={name} min={0} max={100} v={values[id]}
          slider unit="%" onSet={n=>void edit({[id]:n,enabled:true})}/>)}</div>
    </div>
  </details>
}
