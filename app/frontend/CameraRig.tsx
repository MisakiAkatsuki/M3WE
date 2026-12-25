import {t,send} from './store'
import type {Workspace} from './store'
import {Btn,NumberBox,ScrubField} from './widgets'
import {FocusPicker,type Focus} from './FocusPicker'

export type CameraRig={
  enabled:boolean,follow:Focus|null,amount:number,orbit:number,shake:number,
  speed:number,seed:number,origin:number,reference:[number,number,number]
}

export function CameraRigControl({s,frame}:{s:Workspace,frame:number}){
  const r=s.rig
  const current=r.cameraRig
  const setting:CameraRig=current??{enabled:false,follow:null,amount:100,orbit:0,shake:0,speed:1,seed:1,origin:frame,reference:[0,0,0]}
  const {enabled,follow,amount,orbit,shake,speed,seed,origin}=setting
  const apply=(update:Partial<CameraRig>|null,rebase=false)=>send('cameraRig',{
    index:r.camera,revision:s.revision,rebase,
    setting:update?{...setting,enabled:current?.enabled??true,...update}:null
  },s.tab)
  const active=[follow&&amount>0?t('追従','Follow'):'',orbit?t('周回','Orbit'):'',shake?t('手持ち','Handheld'):''].filter(Boolean)
  return <details className="tracking-section camera-motion" open={!!current}>
    <summary>{t('カメラリグ','Camera rig')}{enabled&&active.length>0&&<span> · {active.join(' / ')}</span>}</summary>
    <div className="rig-info">
      <div className="strip">
        <label><input type="checkbox" checked={enabled} onChange={e=>void apply({enabled:e.target.checked})}/>
          {t('リグを適用','Enable rig')}</label>
        <span className="spring"/>
        <Btn disabled={!current} tip={t('このカメラのリグ設定を削除','Clear the rig on this camera')}
          onClick={()=>apply(null)}>{t('リセット','Reset')}</Btn>
      </div>
      <span className="tracking-label">{t('位置の追従先','Follow subject')}</span>
      <FocusPicker s={s} label={t('位置の追従先','Follow subject')} value={follow} allowPoint={false}
        empty={t('追従なし','None')} set={value=>void apply({follow:value})}/>
      {follow&&<ScrubField label={t('追従の強さ','Follow strength')} slider v={amount} min={0} max={100} unit="%" onSet={n=>void apply({amount:n})}/>}
      <div className="motion-rate" title={t('カメラが注視点の周りを回ります。負の値を入力すると逆方向に回ります。','The camera orbits the target. Enter a negative value to reverse the direction.')}>
        <span>{t('周回速度','Orbit speed')}</span>
        <NumberBox label={t('周回速度','Orbit speed')} v={orbit} min={-360} max={360} precision={1} onSet={n=>void apply({orbit:n})}/>
        {t('°/秒','°/s')}
      </div>
      <ScrubField label={t('手持ちの揺れ','Handheld shake')} slider v={shake} min={0} max={100} unit="%" onSet={n=>void apply({shake:n})}/>
      {shake>0&&<div className="tracking-strength">
        <label className="motion-rate"><span>{t('揺れの速さ','Shake speed')}</span>
          <NumberBox label={t('揺れの速さ','Shake speed')} v={speed} min={0.1} max={6} precision={1} step={0.1} onSet={n=>void apply({speed:n})}/>×</label>
        <ScrubField label={t('シード','Seed')} v={seed} min={0} max={65535} onSet={n=>void apply({seed:n})}/>
      </div>}
      <div className="strip">
        <span className="faint">{t('基準 ','Origin ')}{origin} F</span><span className="spring"/>
        <Btn disabled={!current} tip={t('このフレームの構図を追従と周回の基準に設定','Use this frame as the reference for follow and orbit')}
          onClick={()=>apply({},true)}>{t('ここを基準に','Set reference')}</Btn>
      </div>
    </div>
  </details>
}
