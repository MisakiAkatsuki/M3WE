import {t,send} from './store'
import type {Workspace} from './store'
import {Btn,NumberBox} from './widgets'
import {FocusPicker,type Focus} from './FocusPicker'

type Point=[number,number,number]
export type Aim={enabled:boolean,focus:Focus,offset:Point}

export function AimControl({s}:{s:Workspace}){
  const r=s.rig
  const current=r.aim
  const target:Aim=current??{enabled:false,focus:{kind:'point',xyz:r.aimPoint},offset:[0,0,0]}
  const apply=(next:Partial<Aim>|null)=>send('targetCamera',{
    index:r.camera,revision:s.revision,setting:next?{...target,...next}:null
  },s.tab)
  return <details className="tracking-section" open={!!current}>
    <summary>{t('ターゲットカメラ','Target camera')}{current?.enabled&&
      <span> · {current.focus.kind==='point'?t('座標','Point'):s.actors[current.focus.actor]?.name}</span>}</summary>
    <div className="rig-info">
      <div className="strip">
        <label><input type="checkbox" checked={target.enabled} onChange={e=>void apply({enabled:e.target.checked})}/>
          {t('対象を注視','Aim at target')}</label>
        <span className="spring"/>
        <Btn disabled={!current} tip={t('注視設定を消して元の向きに戻す','Clear target settings and restore the original view')}
          onClick={()=>apply(null)}>{t('リセット','Reset')}</Btn>
      </div>
      <span className="tracking-label">{t('注視先','Target')}</span>
      <FocusPicker s={s} label={t('注視する対象','Camera target')} value={target.focus}
        set={focus=>{if(focus)void apply({focus,enabled:true,offset:[0,0,0]})}} point={r.aimPoint}/>
      {target.focus.kind!=='point'&&<>
        <span className="tracking-label">{t('注視点のオフセット','Target offset')}</span>
        <div className="axis-values focus-offset">{['X','Y','Z'].map((axis,i)=>
          <label key={axis}>{axis}<NumberBox label={t('注視点の補正 ','Target offset ')+axis} v={target.offset[i]}
            min={-100000} max={100000} precision={2} onSet={n=>{
              const offset:Point=[...target.offset]
              offset[i]=n;void apply({offset})
            }}/></label>)}</div>
      </>}
    </div>
  </details>
}
