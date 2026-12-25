import {useEffect,useRef,useState} from 'react'
import {EdgeGrip} from './Dock'
import {Btn,Icon,Menu,NumberBox} from './widgets'
import type {MenuItem} from './widgets'
import {BlendMenu,Eye,Handle,LayerName} from './CompositeTimeline'
import {ALL,MISSING,depthParams,setDepthMap,at,bound,colors,curvePath,luts,makeEffect,preset,presetKeys,effectParams,setValue,opacity,tools,trim} from './compositeModel'
import type {Channel,Effect,Kind,Layer,Param} from './compositeModel'
import {drag,reorder,sortDrag} from './compositeEditor'
import type {Desk} from './compositeEditor'
import {clock,playhead,t} from './store'
import {FadeFields,TitleStyle} from './LayerFields'
import {maxLayers} from './compositeModel'

type Props={desk:Desk}
function Subject({desk:d,id,change,focus=false}:Props&{id:number,change:(id:number)=>void,focus?:boolean}){
  const [all,...items]=d.targets
  const models=items.filter(([i])=>i>=0&&!d.s.actors[i]?.accessory)
  const more=items.filter(([i])=>i>=0&&d.s.actors[i]?.accessory)
  const label=focus?t('ピント','Focus'):t('適用先','Target')
  const opt=([i,name]:[number,string])=><option key={i} value={i}>{name}</option>
  return <select aria-label={label} title={d.targets.find(([n])=>n===id)?.[1]??label} value={id} onChange={e=>change(Number(e.target.value))}>
    {id===MISSING&&<option disabled value={id}>{t('対象を選択','Choose target')}</option>}
    {!focus&&opt(all)}
    {items.filter(([i])=>i<0).map(opt)}
    {models.length>0&&<optgroup label={t('モデル','Models')}>{models.map(opt)}</optgroup>}
    {more.length>0&&<optgroup label={t('アクセサリ','Accessories')}>{more.map(opt)}</optgroup>}
  </select>
}
function Parameter({desk:d,access,spec}:Props&{access:(l:Layer)=>Channel,spec:Param}){
  const frame=Math.floor(playhead.use())
  const c=access(d.current)
  const label=t(...spec.label)
  const value=at(c,frame),keyed=c.keys.some(([n])=>n===frame)
  const precision=spec.step===1?0:spec.step===.1?1:2
  const update=(x:number)=>d.setParam(access,x,frame)
  const percent=(n:number)=>100*(n-spec.min)/(spec.max-spec.min)
  const zero=percent(Math.max(0,spec.min))
  const adjust=(e:React.PointerEvent<HTMLInputElement>)=>{
    const rect=e.currentTarget.getBoundingClientRect()
    e.currentTarget.focus({preventScroll:true})
    const move=(x:number,end:boolean)=>{
      const v=spec.min+bound((x-rect.left-5)/Math.max(1,rect.width-10),0,1)*(spec.max-spec.min)
      d.setParam(access,Number((Math.round(v/spec.step)*spec.step).toFixed(precision)),frame,!end)
    }
    if(e.button!==0)return
    move(e.clientX,false);drag(e,(event,end)=>move(event.clientX,end),d.cancel)
  }
  const action=keyed?t('のキーを削除',' · Remove key'):t('のキーを登録',' · Set key')
  return <div className="comp-param">
    <span className="text" title={label}>{label}</span>
    <input className="comp-slider" type="range" min={spec.min} max={spec.max} step={spec.step} value={value}
      aria-label={label} title={label+t('　ダブルクリックで初期値に戻す',' · Double-click to reset')}
      style={{'--lo':Math.min(percent(value),zero)+'%','--hi':Math.max(percent(value),zero)+'%'} as React.CSSProperties}
      onPointerDown={adjust} onDoubleClick={()=>update(spec.initial)} onChange={e=>update(+e.target.value)}/>
    <div className="comp-value" data-unit={spec.unit}>
      <NumberBox v={value} label={label+t('の値',' value')} min={spec.min} max={spec.max} step={spec.step} precision={precision} onSet={update}/>
      {spec.unit&&<span>{spec.unit}</span>}
    </div>
    <Btn className="comp-key" icon="diamond" size={15} tip={label+action+'　'+frame+' F'} solid={keyed}
      data-animated={c.keys.length>0} data-keyed={keyed} onClick={()=>d.key(access)}/>
  </div>
}
function Histogram({desk:d}:{desk:Desk}){
  const [rgb,set]=useState<number[][]>([])
  const {playing,at:f}=clock.use()
  // Measure the final image independently of the wipe or mask.
  useEffect(()=>{
    if(playing)return
    let alive=true,retries=0
    const read=async()=>{
      try{
        const data=await d.request<number[][]|null>('histogram')
        if(!alive)return
        if(data)set(data)
        else if(retries++<3)timer=window.setTimeout(read,200)
      }catch{if(alive)set([])}
    }
    let timer=window.setTimeout(read,165)
    return ()=>{alive=false;clearTimeout(timer)}
  },[d.s.revision,d.stack,f,playing])
  const label=t('補正後のRGBヒストグラムは、再生を止めると更新されます。','The RGB histogram shows the adjusted image and updates when playback stops.')
  const max=Math.max(1,...rgb.flat().sort((a,b)=>b-a).slice(3))
  return <svg className="comp-hist" viewBox="0 0 128 48" preserveAspectRatio="none" role="img" aria-label={label}>
    <title>{label}</title>
    <path d="M32 0V48M64 0V48M96 0V48M0 24H128" stroke="var(--grid)" strokeWidth="1" vectorEffect="non-scaling-stroke"/>
    {rgb.map((row,i)=>{
      const color=['var(--x)','var(--y)','var(--z)'][i]
      return <path key={i} d={'M0 48 '+row.map((v,n)=>'L'+(n+.5)+' '+(47-45*Math.min(1,Math.sqrt(v/max)))).join(' ')+' L128 48Z'}
        vectorEffect="non-scaling-stroke" strokeWidth="1" stroke={color} fill={color} fillOpacity=".28" strokeOpacity=".9"/>
    })}
  </svg>
}
function Curve({desk:d,f}:{desk:Desk,f:Effect}){
  const frame=Math.floor(playhead.use())
  const values=[0,...['p1','p2','p3'].map(k=>at(f.params[k],frame)),100]
  return <div className="comp-curve">
    <svg viewBox="0 0 100 100" preserveAspectRatio="none">
      <path d="M25 0V100M50 0V100M75 0V100M0 25H100M0 50H100M0 75H100M0 100L100 0" stroke="var(--line)" strokeWidth="1" vectorEffect="non-scaling-stroke"/>
      <path stroke="var(--accent)" d={curvePath(values)} fill="none" vectorEffect="non-scaling-stroke" strokeWidth="1.75"/>
    </svg>
    {['p1','p2','p3'].map((k,i)=>{
      const access=(l:Layer)=>l.effects.find(r=>r.id===f.id)!.params[k]
      return <button aria-label={t(...tools.curve.params[k].label)} title={t('上下にドラッグ','Drag vertically')} key={k}
        style={{left:25*(i+1)+'%',top:100-values[i+1]+'%'}} onPointerDown={e=>{
          const rect=e.currentTarget.parentElement!.getBoundingClientRect()
          drag(e,(v,final)=>d.setParam(access,bound(Math.round(100*(rect.bottom-v.clientY)/rect.height),0,100),frame,!final),d.cancel)
        }} onKeyDown={e=>{
          if(e.key==='ArrowUp'||e.key==='ArrowDown'){
            e.preventDefault()
            d.setParam(access,bound(values[i+1]+(e.key==='ArrowUp'?1:-1),0,100),frame)
          }
        }}/>
    })}
  </div>
}
const hex=(rgb:number[])=>'#'+rgb.map(c=>c.toString(16).padStart(2,'0')).join('')
function VignetteCenter({desk:d,f}:Props&{f:Effect}){
  const frame=Math.floor(playhead.use())
  const x=at(f.params.centerX,frame),y=at(f.params.centerY,frame)
  const move=(e:React.PointerEvent<HTMLDivElement>)=>{
    if(e.button!==0)return
    const box=e.currentTarget.getBoundingClientRect()
    const update=(v:{clientX:number,clientY:number},done:boolean)=>d.edit(d.current.id,l=>{
      const params=l.effects.find(it=>it.id===f.id)!.params
      setValue(params.centerX,frame,bound(Math.round(100*(v.clientX-box.x)/box.width),0,100))
      setValue(params.centerY,frame,bound(Math.round(100*(v.clientY-box.y)/box.height),0,100))
    },!done)
    update(e,false)
    drag(e,update,d.cancel)
  }
  return <div className="comp-field"><span>{t('中心位置','Center')}</span>
    <div className="comp-center" style={{aspectRatio:d.s.size.join(' / ')}} onPointerDown={move}
      title={t('ドラッグで中心を移動','Drag to move the center')}>
      <i style={{left:x+'%',top:y+'%'}}/>
    </div>
  </div>
}
function EffectFields({desk:d,f}:{desk:Desk,f:Effect}){
  const get=(l:Layer)=>l.effects.find(e=>e.id===f.id)!
  const set=(edit:(effect:Effect)=>void)=>d.edit(d.current.id,l=>edit(get(l)))
  const blur=f.kind==='focus'||f.kind==='blur'
  const wholeLayer=d.current.target===ALL
  const subjectFocus=wholeLayer && f.kind==='focus' && !f.backgroundOnly
  function color(k:'dark'|'light'){
    const caption=f.kind==='vignette'?(k==='dark'?t('暗くする色','Dark tint'):t('明るくする色','Light tint')):
      k==='dark'?t('暗部','Shadows'):t('明部','Highlights')
    return <label>{caption}<input type="color" aria-label={caption} value={hex(f[k]!)} onChange={e=>{
      const rgb=e.target.value.slice(1).match(/../g)!.map(x=>parseInt(x,16))
      set(it=>it[k]=rgb)
    }}/></label>
  }
  return <div className="comp-fields">
    {f.kind==='color'&&d.s.compositeOpen&&<Histogram desk={d}/>}
    {f.kind==='curve'&&<Curve desk={d} f={f}/>}
    {f.kind==='lut'&&<label className="comp-field">LUT<select value={f.lut} onChange={e=>set(it=>it.lut=e.target.value)}>
      {Object.entries(luts).map(([key,label])=><option key={key} value={key}>{t(...label)}</option>)}</select></label>}
    {f.kind==='grade'&&<div className="comp-gradient">{color('dark')}<span style={{background:'linear-gradient(90deg,'+hex(f.dark!)+','+hex(f.light!)+')'}}/>{color('light')}</div>}
    {blur&&d.s.project.active!==0&&<>
      {wholeLayer&&<label className="comp-field">{t('ぼかす範囲','Blur area')}
        <select value={f.backgroundOnly?'background':'full'} onChange={e=>set(it=>{it.backgroundOnly=e.target.value==='background'})}>
          <option value="full">{t('画面全体','Entire image')}</option>
          <option value="background">{t('背景のみ','Background only')}</option>
        </select>
      </label>}
      <label className="comp-field">{t('デプスマップ','Depth map')}
        <select value={f.depthMap?'scene':'none'} onChange={e=>set(it=>setDepthMap(it,e.target.value==='scene'))}>
          <option value="none">{subjectFocus?t('なし（ピントを指定）','Off · select subject'):t('なし（均一）','Off · uniform')}</option>
          <option value="scene">{t('シーンから自動生成','From scene')}</option>
        </select>
      </label>
      {f.depthMap&&<>
        <div className="comp-depth-note">{t('0でカメラの注視点にピントが合います。負の値で手前に、正の値で奥にピントを移せます。','At zero, the camera focuses on its target. Negative values bring the focus closer, and positive values move it farther away.')}</div>
        {Object.entries(depthParams).map(([k,desc])=><Parameter desk={d} key={k} spec={desc} access={l=>get(l).params[k]}/>)}
      </>}
      {subjectFocus&&!f.depthMap&&<label className="comp-field">{t('ピント','Focus')}
        <Subject desk={d} focus id={f.focus!} change={id=>set(it=>{it.focus=id;it.enabled=true})}/></label>}
    </>}
    {f.kind==='vignette'&&f.params.amount&&<>
      <div className="comp-gradient">{color('dark')}<span className="spring"/>{color('light')}</div>
      <VignetteCenter desk={d} f={f}/>
      <span className="comp-depth-note">{t('負の値を指定すると画面の周辺が暗くなり、正の値を指定すると明るくなります。','Negative values darken the edges. Positive values lighten them.')}</span>
    </>}
    {Object.entries(effectParams(f)).map(([k,desc])=><Parameter desk={d} key={k} spec={desc} access={l=>get(l).params[k]}/>)}
    {f.kind==='glow'&&<label className="comp-check"><input type="checkbox" checked={!!f.only} onChange={()=>set(it=>it.only=!it.only)}/>{t('光だけを合成','Composite glow only')}</label>}
    {f.kind==='noise'&&<>
      <label className="comp-check"><input type="checkbox" checked={!!f.colored} onChange={()=>set(it=>it.colored=!it.colored)}/>{t('カラーノイズ','Color noise')}</label>
      <label className="comp-check"><input type="checkbox" checked={!!f.animated} onChange={()=>set(it=>it.animated=!it.animated)}/>{t('フレームごとに変化','Change every frame')}</label>
    </>}
  </div>
}
function Effects({desk:d}:Props){
  const l=d.current
  const open=d.expanded[l.id]??l.effects[0]?.id
  const addItems:MenuItem[]=[]
  for(const k of Object.keys(tools) as Kind[]){
    if(k==='focus'&&d.s.project.active===0)continue
    if(k==='color')addItems.push(t('色と明るさ','Color and tone'))
    if(k==='glow')addItems.push(t('光と質感','Light and texture'))
    addItems.push({label:t(...tools[k].name),run:()=>d.addEffect(k)})
  }
  const tail=useRef<HTMLDivElement>(null)
  useEffect(()=>{
    tail.current?.querySelector('[aria-expanded=true].comp-disclose')?.scrollIntoView({block:'nearest'})
  },[open])
  return <>
    <div className="comp-fx-bar strip"><strong>{t('エフェクト','Effects')}</strong>
      <span className="comp-caption">{l.effects.length}</span><span className="spring"/>
      <Menu items={addItems} tip={t('エフェクトを追加','Add effect')} icon="plus" disabled={l.effects.length>=16} arrow={false}>{t('追加','Add')}</Menu>
    </div>
    <div ref={tail}>
      {l.effects.map((f,i)=>{
        const name=t(...tools[f.kind].name)
        const order=(to:number)=>d.edit(l.id,x=>reorder(x.effects,f.id,to))
        const items:MenuItem[]=[
          {label:t('上に移動','Move up'),icon:'up',disabled:!i,run:()=>order(i-1)},
          {label:t('下に移動','Move down'),icon:'down',disabled:i===l.effects.length-1,run:()=>order(i+1)},'',
          {label:t('複製','Duplicate'),icon:'copy',disabled:l.effects.length>=16,run:()=>d.duplicateEffect(f.id)},
          {label:t('初期値に戻す','Reset effect'),icon:'restore',hint:t('設定とキーを初期化','Reset parameters and keys'),run:()=>d.edit(l.id,x=>x.effects[i]=makeEffect(f.id,f.kind,d.model))},'',
          {label:t('削除','Remove'),icon:'delete',run:()=>d.edit(l.id,x=>x.effects.splice(i,1))}]
        return <div key={f.id} className="comp-fx" data-enabled={f.enabled}>
          <div className="comp-fx-row">
            <Handle label={t('エフェクトを並べ替え','Reorder effects')} down={e=>sortDrag(e,'.comp-fx',i,order)}/>
            <Eye on={f.enabled} change={()=>d.edit(l.id,x=>x.effects[i].enabled=!f.enabled)}/>
            <Btn className="comp-disclose" tip={name} icon={open===f.id?'down':'right'} size={13} aria-expanded={open===f.id}
              onClick={()=>d.open(open===f.id?0:f.id)}><span className="text">{name}</span></Btn>
            <Menu tip={name+t('の操作',' options')} items={items} icon="more" arrow={false}/>
          </div>
          {open===f.id&&<EffectFields desk={d} f={f}/>}
        </div>
      })}
      {!l.effects.length&&<p className="comp-note">{t('「追加」からエフェクトを選んでください。','Select Add and choose an effect.')}</p>}
    </div>
  </>
}
function LayerMenu({desk:d}:Props){
  const l=d.current
  const frame=bound(Math.floor(playhead.use()),0,d.s.end)
  const options:MenuItem[]=[
    {label:t('現在位置で分割','Split at playhead'),icon:'split',disabled:d.layers.length>=maxLayers||frame<=l.start||frame>l.end,run:()=>d.split(l)},
    {label:t('レイヤーを複製','Duplicate layer'),icon:'copy',disabled:d.layers.length>=maxLayers,run:()=>d.copy(l)},
    {label:t('レイヤーを削除','Delete layer'),icon:'delete',run:()=>d.remove(l)},'',
    {label:t('ここから適用','Start at playhead'),disabled:frame>l.end||frame===l.start,run:()=>d.edit(l.id,x=>trim(x,'start',frame,d.s.end))},
    {label:t('ここまで適用','End at playhead'),disabled:frame<l.start||frame===l.end,run:()=>d.edit(l.id,x=>trim(x,'end',frame,d.s.end))},
    {label:t('再生範囲に合わせる','Trim to playback range'),run:()=>d.edit(l.id,x=>{x.start=d.s.range[0];x.end=d.s.range[1]})},
    {label:t('全フレームに適用','Extend to full length'),run:()=>d.edit(l.id,x=>{x.start=0;x.end=d.s.end})},
    t('ラベルの色','Label color'),
    ...[t('青','Blue'),t('緑','Green'),t('紫','Violet'),t('オレンジ','Orange'),t('水色','Cyan'),t('ピンク','Pink')].map((label,i)=>({label,checked:l.color===i,run:()=>d.edit(l.id,x=>x.color=i)})),'',
    {label:t('全レイヤーを削除','Delete all layers'),icon:'delete',danger:true,run:d.clearLayers,
      hint:t('テキストレイヤーと調整レイヤーをすべて削除します。「元に戻す」で復元できます。','This removes all text and adjustment layers. Choose Undo to restore them.')}
  ]
  return <Menu items={options} icon="more" arrow={false} tip={t('レイヤーの操作','Layer options')}/>
}
const groups=[
  [0,3,'基本','Basic'],[3,6,'アニメ','Animation'],[6,10,'映画','Cinema'],
  [10,13,'ミュージックビデオ','Music video'],[13,16,'フィルム','Film']
] as const
function PresetGallery({desk:d}:Props){
  const [sheet,setSheet]=useState('')
  const [failed,setFailed]=useState(false)
  const {playing,at:frame}=clock.use()
  const actor=d.s.project.active===0?ALL:d.model
  useEffect(()=>{
    if(playing||!d.gallery)return
    let alive=true,retries=0
    const stacks=presetKeys.map(k=>preset(k,actor,1_000_000,0).stack)
    const read=async()=>{
      try{
        const data=await d.request<string|null>('gallery',{stacks})
        if(!alive)return
        if(data){setSheet(data);setFailed(false)}
        else if(retries++<3)timer=window.setTimeout(read,220)
        else setFailed(true)
      }catch{if(alive)setFailed(true)}
    }
    let timer=window.setTimeout(read,155)
    return ()=>{alive=false;clearTimeout(timer)}
  },[frame,playing,d.s.tab,d.s.revision,actor,d.gallery])
  return <div className="comp-gallery" style={{'--sheet':sheet&&!failed?'url(data:image/png;base64,'+sheet+')':'none'} as React.CSSProperties}>
    <p>{playing?t('再生を止めるとサムネイルが更新されます。','Thumbnails update when you stop playback.'):
      failed?t('サムネイルを取得できませんでした。プリセットにポインターを合わせると効果を確認できます。','Thumbnails are unavailable. Hover over a preset to preview it.'):
      d.mode==='before'?t('「適用後」または「左右比較」を選ぶと効果を確認できます。','Choose After or Split to see the effects.'):
      d.layers.some(l=>!l.text)?t('プリセットを適用すると調整レイヤーが置き換わります。テキストレイヤーは残ります。','Applying a preset replaces the adjustment layers and keeps the text layers.'):
      t('プリセットにポインターを合わせると効果を確認できます。クリックすると適用されます。','Hover over a preset to preview it. Click to apply it.')}</p>
    {groups.map(([from,to,ja,en])=><section key={from}>
      <strong>{t(ja,en)}</strong>
      <div>{presetKeys.slice(from,to).map((k,index)=>{
        const item=d.presetItem(k)
        return <Btn className="comp-swatch" key={k} tip={item.label+'　'+item.hint} active={d.stack.preset===k} disabled={item.disabled}
          onClick={item.run} onPointerEnter={e=>{if(e.pointerType!=='touch')item.preview?.()}} onPointerLeave={d.resetPreview}
          onFocus={e=>{if(e.currentTarget.matches(':focus-visible'))item.preview?.()}} onBlur={d.resetPreview}>
          {!failed&&<span aria-hidden="true" style={{backgroundPosition:'0 '+(100*(from+index)/(presetKeys.length-1))+'%',backgroundSize:'100% '+(100*presetKeys.length)+'%',aspectRatio:d.s.size.join(' / ')}}/>}
          <span>{item.label}</span>
        </Btn>
      })}</div>
    </section>)}
  </div>
}
export function Inspector({desk:d,compact=false}:Props&{compact?:boolean}){
  const l=d.current
  if(!l||d.gallery&&!compact)return <aside className="comp-inspector" key="presets">
    <div className="strip comp-fx-bar">{!compact&&<EdgeGrip panel="effects"/>}<Icon name="layers"/>
      <strong>{t('プリセット','Presets')}</strong><span className="spring"/>
      {l&&<Btn icon="close" tip={t('エフェクトに戻る','Back to effects')} onClick={d.toggleGallery}/>}
    </div>
    {!l&&<div className="comp-empty">
      <Btn className="prominent" icon="plus" tip={t('調整レイヤーを追加','Add adjustment layer')} onClick={d.add}>{t('調整レイヤー','Adjustment layer')}</Btn>
      <Btn icon="title" tip={t('テキストを追加','Add text')} onClick={d.addTitle}>{t('テキスト','Text')}</Btn>
    </div>}
    {d.gallery&&<PresetGallery desk={d}/>}
    {!d.gallery&&<p className="comp-note">{t('コンポジットでプリセットを選択できます。','Open Compositing to browse presets.')}</p>}
  </aside>
  return <aside className="comp-inspector" key={l.id} style={{'--ink':colors[l.color]} as React.CSSProperties}>
    <div className="strip comp-selection">
      {!compact&&<EdgeGrip panel="effects"/>}
      <i className="comp-color"/><LayerName desk={d} l={l} rename/>
      <Btn icon="rename" tip={t('名前を変更','Rename layer')} onClick={()=>d.rename(-l.id)}/>
      <LayerMenu desk={d}/>
    </div>
    <div className="comp-params">
      {l.text?<TitleStyle desk={d}/>:d.s.project.active===0?null:<div className="comp-field"><span>{t('適用先','Target')}</span>
        <div className="comp-subject">
          <Subject desk={d} id={l.target} change={n=>d.edit(l.id,x=>{if(x.target===MISSING)x.enabled=true;x.target=n})}/>
          {!compact&&<><Btn icon="pick" tip={t('プレビューで適用先を選択','Pick a subject in the viewer')} active={d.picker} onClick={d.setPicker}/>
          <Btn icon="mask" tip={t('適用範囲を白黒で確認','View the mask')} disabled={l.target===ALL||l.target===MISSING} active={d.mask} onClick={d.setMask}/></>}
        </div>
      </div>}
      <div className="comp-field"><span>{t('描画モード','Blend mode')}</span><BlendMenu desk={d} l={l}/></div>
      <Parameter desk={d} spec={l.text?opacity:{...opacity,label:['適用量','Amount']}} access={x=>x.opacity}/>
      <div className="comp-field"><span>{t('適用区間','Range')}</span><div className="comp-length">
        <NumberBox label={t('開始フレーム','First frame')} min={0} max={Math.min(l.end,d.s.end)} v={l.start} onSet={v=>d.edit(l.id,x=>trim(x,'start',v,d.s.end))}/>
        <span>–</span>
        <NumberBox label={t('終了フレーム','Last frame')} min={l.start} max={d.s.end} v={l.end} onSet={v=>d.edit(l.id,x=>trim(x,'end',v,d.s.end))}/>
        <span>F</span>
      </div></div>
      <FadeFields desk={d}/>
    </div>
    {l.text?<><div className="strip comp-fx-bar"><strong>{t('トランスフォーム','Transform')}</strong></div>
      <div className="comp-params">
        <Parameter desk={d} access={a=>a.text!.x} spec={{label:['位置 X','Position X'],min:-d.s.size[0],max:d.s.size[0]*2,initial:d.s.size[0]/2,step:1,unit:''}}/>
        <Parameter desk={d} access={a=>a.text!.y} spec={{label:['位置 Y','Position Y'],min:-d.s.size[1],max:d.s.size[1]*2,initial:d.s.size[1]/2,step:1,unit:''}}/>
        <Parameter desk={d} access={a=>a.text!.scale} spec={{label:['スケール','Scale'],min:0,max:2000,initial:100,step:1,unit:'%'}}/>
        <Parameter desk={d} access={a=>a.text!.rotation} spec={{label:['回転','Rotation'],min:-360,max:360,initial:0,step:1,unit:'°'}}/>
      </div></>:<Effects desk={d}/>}
  </aside>
}
