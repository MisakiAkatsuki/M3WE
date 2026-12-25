import {useState} from 'react'
import {commandKey} from './platform'
import {composing} from './typing'
import {Btn,Icon,NumberBox,Menu,divider} from './widgets'
import {send,t,countLabel,clamp,equal} from './store'
import type {Clip,Track,Workspace,SheetRow} from './store'
import type {Mode} from './Timeline'

export function commandClip(kind:string,clip?:Clip,args={},lane=0){
  return send('clip',{id:clip?.id,lane,command:{kind,...args}})
}
export function clipRows(s:Workspace):Track[]{
  return s.clips.entries.map(clip=>{
    const lane=clip.lanes[0]
    return {target:lane.target,name:clip.name,kind:'bone',frames:clip.lanes.flatMap(l=>l.keys.map(f=>f+clip.start)),
      group:0,bands:[],selected:[],clip}
  })
}
export function togglePart(r:Pick<Track,'part'|'bands'>) {
  return r.part==='base'||r.part==='front'?r.part==='base':r.bands.length?false:undefined
}
export function expandRow(r:Track,open:boolean):Track[]{
  if(!r.bands.length)return [r]
  const original=r.frames.filter(f=>!r.bands.some(b=>f>=b.lo&&f<=b.hi))
  const base=[...original,...r.bands.flatMap(b=>b.base)].sort((a,b)=>a-b)
  const front=r.bands.flatMap(b=>b.front).sort((a,b)=>a-b)
  const source=r.bands[0].editingBase
  if(!open)return [{...r,frames:[...original,...front].sort((a,b)=>a-b),selected:source?r.selected.filter(f=>original.includes(f)):r.selected}]
  return [
    {...r,part:'summary',frames:[...original,...front].sort((a,b)=>a-b),selected:[]},
    {...r,name:t('クリップ','Clip'),part:'front',frames:front,selected:source?[]:r.selected.filter(f=>front.includes(f))},
    {...r,name:t('元の動き','Original'),part:'base',frames:base,selected:source?r.selected:r.selected.filter(f=>original.includes(f))},
  ]
}
export type ClipDrag={type:string,from:number,to:number,track?:Pick<Track,'clip'>}
export function clipSpan(c:Clip,m:ClipDrag|null){
  const d=m&&m.track?.clip?.id===c.id?m.to-m.from:0
  if(m?.type==='clip-left')return {start:clamp(c.start+d,0,c.end),end:c.end}
  if(m?.type==='clip-right')return {start:c.start,end:clamp(c.end+d,c.start,1e6)}
  const offset=clamp(d,-c.start,1e6-c.end)
  return {start:c.start+offset,end:c.end+offset}
}
export function canMakeClip(s:Workspace){
  return !s.events.active&&s.selection.length>0&&typeof s.target==='object'&&('Bone' in s.target||'Face' in s.target)
}
export function EmptyClips({s,change}:{s:Workspace,change:(m:Mode)=>void}){
  const ready=canMakeClip(s)
  return <div className="empty-clips">
    <strong>{ready?t('選択したキーからクリップを作成','Create a clip from selected keys'):t('クリップを作成','Create a clip')}</strong>
    <span>{ready?s.title+' · '+countLabel(s.selection.length,'キー','key'):t('キー一覧でボーンやモーフのキーを選びます。','Select bone or morph keys in the key list.')}</span>
    <div>
      {ready?<Btn className="prominent" icon="clip" tip={t('元の動きを残してクリップを作成','Create a clip and preserve the original keys')}
        onClick={()=>commandClip('create')}>{t('クリップ化','Create clip')}</Btn>:
        <Btn className="prominent" icon="list" tip={t('キー一覧を開いてキーを選択','Choose keys in the key list')} onClick={()=>change('list')}>{t('キー一覧で選択','Select keys')}</Btn>}
      <Btn icon="open" tip={t('プリセットからクリップを配置','Insert a clip from a preset')} onClick={()=>send('library',{command:{kind:'open'}})}>{t('プリセット','Presets')}</Btn>
    </div>
  </div>
}
function MotionBlend({c,clips}:{c:Clip,clips:Clip[]}){
  const b=c.blend,duration=c.end-c.start
  const set=(changes:Partial<typeof b>)=>void commandClip('blend',c,{...b,...changes})
  const previous=clips.filter(p=>p.layer&&!p.muted&&p.end<c.start&&p.lanes.some(l=>c.lanes.some(k=>equal(l.target,k.target))))
    .sort((a,b)=>b.end-a.end)[0]
  const from=previous?previous.end+1:0
  return <>
    <span>{t('開始側','In')}</span>
    <NumberBox label={t('開始側のブレンド幅','Blend in frames')} v={b.head} min={0} max={duration-b.tail}
      onSet={head=>set({head})}/> F
    <span>{t('終了側','Out')}</span>
    <NumberBox label={t('終了側のブレンド幅','Blend out frames')} v={b.tail} min={0} max={duration-b.head}
      onSet={tail=>set({tail})}/> F
    <Menu tip={t('ブレンドの補間','Blend interpolation')}
      items={[{label:t('なめらか','Smooth'),checked:b.smooth,run:()=>set({smooth:true})},
              {label:t('リニア','Linear'),checked:!b.smooth,run:()=>set({smooth:false})}]}>
      {b.smooth?t('なめらか','Smooth'):t('リニア','Linear')}
    </Menu>
    {previous&&from!==c.start&&<Btn tip={t('同じボーンやモーフを含む前のクリップの直後へ移動','Move directly after the previous clip with matching channels')}
      onClick={()=>commandClip('position',c,{start:from,end:from+duration})}>{t('前に詰める','Close gap')}</Btn>}
    <Btn disabled={!b.head&&!b.tail} tip={t('開始側と終了側のブレンドを解除','Remove both fades')}
      onClick={()=>set({head:0,tail:0})}>{t('解除','Clear')}</Btn>
  </>
}

export function ClipToolbar({s,change}:{s:Workspace,change:(m:Mode)=>void}){
  const [blendID,openBlend]=useState('')
  const c=s.clips.entries.find(c=>c.index===s.clips.index)
  const set=(start:number,end:number)=>commandClip('position',c,{start,end})
  if(s.clips.conflict!=null)return <>
    <b>{t('既存のキーと重複','Overlapping keys')}　{s.clips.conflict}</b>
    <button onClick={()=>commandClip('cancel')}>{t('キャンセル','Cancel')}</button>
    <button className="prominent" onClick={()=>commandClip('confirm')}>{t('置き換え','Replace')}</button>
  </>
  if(!s.clips.entries.length)return <strong className="text" title={s.actors[s.actor]?.name}>{s.actors[s.actor]?.name??t('トラック','Tracks')}</strong>
  if(!c)return <><Btn icon="list" tip={t('プリセット一覧','Preset library')} onClick={()=>send('library',{command:{kind:'open'}})}>{t('プリセット','Presets')}</Btn><Btn icon="list" tip={t('キー一覧に戻る','Back to keys')} onClick={()=>change('list')}>{t('キー一覧','Keys')}</Btn>
    <span className="faint">{t('編集するクリップを選択','Select a clip to edit')}</span></>
  return <>
    <Btn tip={t('プリセットの登録と配置','Register and place presets')} icon="list" onClick={()=>send('library',{command:{kind:'open'}})}>{t('プリセット','Presets')}</Btn>
    <span className="text" title={s.actors[c.actor]?.name}>{s.actors[c.actor]?.name}</span>
    {divider}
    <input key={c.id+c.name} aria-label={t('クリップ名','Clip name')} className="clip-name" defaultValue={c.name}
      onKeyDown={e=>{if(composing(e))return;if(e.key==='Enter')e.currentTarget.blur();if(e.key==='Escape'){e.currentTarget.value=c.name;e.currentTarget.blur()}}}
      onBlur={e=>{if(e.target.value!==c.name)void commandClip('rename',c,{name:e.target.value})}}/>
    {c.layer&&c.end>c.start&&<Btn active={blendID===c.id}
      tip={t('隣り合うクリップの動きを滑らかにつなぎます。隣にクリップがない場合は、元のモーションとつなぎます。','Motion blends between adjacent clips. Where there is no adjacent clip, it blends with the underlying motion.')}
      onClick={()=>openBlend(blendID===c.id?'':c.id)}>{t('ブレンド','Blend')}{c.blend.head+c.blend.tail>0?' '+c.blend.head+' / '+c.blend.tail+' F':''}</Btn>}
    {c.layer&&c.end>c.start&&blendID===c.id?<MotionBlend c={c} clips={s.clips.entries}/>:<>
      <span>{t('開始','Start')}</span><NumberBox label={t('開始位置を移動','Move clip')} v={c.start} min={0} max={1e6-c.end+c.start} onSet={n=>set(n,n+c.end-c.start)}/>
      <span>{t('長さ','Duration')}</span><NumberBox label={t('長さを変更','Stretch clip')} v={c.end-c.start} min={0} max={1e6-c.start} onSet={n=>set(c.start,c.start+n)}/> F
      <span>{t('強さ','Strength')}</span><NumberBox label={t('クリップ全体の強さ','Clip strength')} v={c.gain*100} min={0} max={1000} onSet={amount=>commandClip('gain',c,{amount})}/> %
    </>}
    {divider}
    {c.layer&&<Btn icon={c.muted?'hidden':'visible'} active={!c.muted} tip={c.muted?t('クリップを有効にする','Enable clip'):t('無効にして元の動きを確認','Disable to see original motion')} onClick={()=>commandClip('toggle',c)}/>}
    <Btn icon="copy" tip={t('クリップを複製','Duplicate clip')} onClick={()=>commandClip('duplicate',c)}/>
    <Btn icon="delete" tip={c.layer?t('削除して元の動きに戻す','Delete and restore original'):t('クリップとキーを削除','Delete clip and keys')} onClick={()=>commandClip('remove',c)}/>
    <Menu tip={t('対象のトラックへ移動','Show target track')} items={c.lanes.map(l=>({label:l.name,run:async()=>{
      await send('choose',{target:l.target,base:false,frames:l.keys.map(f=>f+c.start)});change('list')
    }}))}>{t('対象','Tracks')} {c.lanes.length}</Menu>
    <Menu tip={t('その他の操作','More actions')} items={[
      {label:t('基準位置へ移動','Go to anchor'),run:()=>commandClip('jump',c)},
      {label:t('通常のキーに変換','Convert to keys'),disabled:c.muted,run:()=>commandClip('detach',c)},
      {label:t('プリセットのリンクを解除','Unlink preset'),disabled:!c.linked,run:()=>commandClip('unlink',c)}
    ]}>{t('その他','More')}</Menu>
  </>
}
// Shift+right-click adds or subtracts the row without clearing other rows.
export function selectRow(r:SheetRow,add:boolean){
  const remove=add&&r.selected.length>0&&r.frames.every(f=>r.selected.includes(f))
  const item={target:r.target,base:r.axis==null?togglePart(r):undefined,axis:r.axis,frames:r.frames,remove}
  if(!add||r.axis!=null)return send('choose',remove?{...item,frames:[]}:item)
  if(r.frames.length)return send('pick',{items:[item],add:true})
}
export const rowTip=()=>t('右クリックで行の全キーを選択　Shift＋右クリックで行を追加・解除','Right-click to select row keys. Shift+right-click to add or remove a row.')
export function TrackName({r,s,expand,graph,opened}:{r:Track,s:Workspace,opened:boolean,expand:()=>void,graph:(full:boolean)=>void}){
  const clip=r.clip
  const active=!s.events.active&&equal(r.target,s.target)&&r.part!=='summary'&&(r.axis==null||r.axis===s.axis)
  if(clip)return <div className="track-row" aria-current={s.clips.index===clip.index}>
    {clip.layer&&<Btn icon={clip.muted?'hidden':'visible'} tip={clip.muted?t('有効','Enable'):t('無効','Disable')} onClick={()=>commandClip('toggle',clip)}/>}
    <button onClick={()=>commandClip('select',clip)} title={clip.text||clip.name}>
      <Icon name="clip" size={14}/><span className="text">{clip.name}</span><span className="spring"/>{clip.end-clip.start} F</button></div>
  const child=r.part==='base'||r.part==='front'
  return <div className={'track-row '+(child?'child ':'')+(r.part??'')} aria-current={active&&(!child||r.bands[0].editingBase===(r.part==='base'))}>
    {!child&&r.bands.length>0&&<Btn icon={opened?'down':'right'} size={14} onClick={expand} tip={opened?t('行をまとめる','Collapse layers'):t('クリップと元の動きを表示','Expand clip and original')}/>}
    <button onClick={e=>commandKey(e)?selectRow(r,true):send('choose',{target:r.target,axis:r.axis,base:r.axis==null?togglePart(r):undefined})} onDoubleClick={()=>graph(true)}
      onContextMenu={e=>{e.preventDefault();void selectRow(r,e.shiftKey)}}
      title={r.name+'　'+t('ダブルクリックでグラフ','Double-click for graph')+'\n'+rowTip()}>
      {r.axis!=null?<i className={'swatch ch'+r.axis%3}/>:<Icon name={r.part==='front'?'clip':r.kind} size={14}/>} <span className="text">{r.name}</span><span className="spring"/>
      <span className="count">{r.axis!=null?s.tick.values[r.axis]?.toFixed(2):r.frames.length||''}</span></button>
    <Btn icon="graph" className="reveal-graph" tip={t('一覧の下でグラフを編集','Edit graph below keys')} onClick={()=>graph(false)}/>
  </div>
}
