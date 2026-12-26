import {t} from './store'

export type Space={bytes:number,free:number|null,short:boolean,estimate:boolean}
const units=['B','KiB','MiB','GiB','TiB','PiB','EiB']
function size(bytes:number){
  const scale=Math.min(units.length-1,Math.floor(Math.log2(Math.max(1,bytes))/10))
  const n=bytes/1024**scale
  return n.toFixed(scale===0?0:n<10?2:1)+' '+units[scale]
}

export function spaceError(space?:Space|null){
  return space?.short?t('空き容量が不足しています。別の保存先を選ぶか、空き容量を増やしてください。',
    'Not enough space. Choose another destination or free up space.'):null
}

export function SpaceLine({space,assets=false}:{space?:Space|null,assets?:boolean}){
  const warning=space&&space.free!==null&&space.bytes>space.free
  const note=assets?t('素材の合計と作品ファイルの見込みサイズです。','Includes the collected assets and an estimate for the project file.'):
    t('一時ファイルと追加のマットやマップを含む目安です。圧縮率によって実際の容量は変わります。',
      'Includes temporary files and any extra mattes or maps. Actual size depends on compression.')
  return <div className={warning?'warn':'faint'} role="status" title={note}>
    {space===undefined?t('容量を確認しています…','Checking space…'):!space?t('必要な容量を確認できません。','Size unavailable.'):
      <>{space.estimate?t('目安 ','Est. '):''}{size(space.bytes)}
      {'　'}{space.free===null?t('空き容量は不明です','Free space unavailable'):t('空き ','Free ')+size(space.free)}
      {warning&&!space.short&&<div>{t('空き容量が足りなくなる可能性があります。','The estimate exceeds the available space.')}</div>}
      {assets&&space.short&&<div>{spaceError(space)}</div>}</>}
  </div>
}
