import {send,t,pane} from './store'
import type {Workspace} from './store'
import type {Entry} from './widgets'

export function fileEntries(s:Workspace):(Entry|string)[]{
  const actor=s.actors[s.actor]
  const item=(kind:string,label:string,disabled=false):Entry=>({label,disabled,run:()=>send('saveAsset',{kind})})
  const copy=s.flags.pmmCopy
  const label=copy==='missing'?t('PMMの複製（元のPMM 0002が必要）','Copy PMM (requires PMM 0002 source)'):
    copy==='structure'?t('PMMの複製（モデル構成を変更済み）','Copy PMM (model list changed)'):
    copy==='rig'?t('PMMの複製（追加のカメラ・ライト・視線設定は対象外）','Copy PMM (extra cameras, lights or gaze tracking)'):
    t('元のPMMに変更を反映した複製…','Updated copy of source PMM…')
  return [
    t('MMD用のファイル','MMD files'),
    item('vmd',t('モーション VMD…','Motion VMD…'),!actor),
    item('camera',t('カメラとライト VMD…','Camera and lights VMD…')),
    {...item('outputCamera',t('カメラを統合してVMD…','Combined camera VMD…')),
      alternateLabel:t('Combined camera VMD','カメラを統合してVMD'),keywords:'出力カメラ 切り替え 追従 カメラ統合 output bake switches tracking'},
    {label:t('選択キー VMD…','Selected keys VMD…'),disabled:!s.time.span,run:()=>pane.set('adjust-selection')},
    item('pose',t('現在のポーズ VPD…','Current pose VPD…'),!actor||actor.accessory),
    item('vac',t('アクセサリの配置 VAC…','Accessory placement VAC…'),!actor?.accessory),
    item('pmm',t('プロジェクト PMM…','Project PMM…')),
    item('pmmCopy',label,copy!=='ready'),
    '',item('credits',t('クレジットをテキストで保存…','Save credits as text…'))
  ]
}
