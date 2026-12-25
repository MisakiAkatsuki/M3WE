import {composing} from './typing'
import {useEffect,useRef,useState} from 'react'
import type {PointerEvent} from 'react'
import {overlay,send,equal,t,countLabel} from './store'
import type {Workspace} from './store'
import {PreviewDialog} from './PreviewDialog'
import {Btn,Switch} from './widgets'
import type {GuideData} from './Handles'
type XY=[number,number]
type Contact={ready:boolean,busy?:boolean,error?:string,peak?:[number,number],line?:number[],proposal?:[number,number]|null}
type Settings={radius:number,ghost:number,numbers:boolean,tip:boolean}
export type PathOptions=Settings&{contact:Contact,info:string}
export type PathData={past:number,points:[number,XY,boolean,boolean][],ghosts:[XY,XY,boolean,boolean][],numbers:boolean,protected:boolean}|null
const tone=(past:boolean)=>past?'#75c9ff':'#ff948c'

function PathPreview(){
  const data=overlay.use()
  if(!data?.path)return null
  return <svg viewBox={'0 0 '+data.size.join(' ')}><PathDrawing data={data} interactive={false}/></svg>
}

export function PathsPanel({s}:{s:Workspace}){
  const {contact:c,info,...mode}=s.handles.path
  const {radius,tip,ghost,numbers}=mode
  const update=(v:Partial<Settings>)=>send('handles',{command:{cmd:'trajectory',...mode,...v}},s.tab)
  const contact=(method:string)=>send('handles',{command:{cmd:'contact',method}},s.tab)
  const feet=s.rows.filter(({target:v})=>typeof v==='object'&&'Bone' in v&&v.Bone[0]===s.actor&&
    /^(?:[左右]?足ik|(?:left|right)(?:leg|foot)ik|(?:foot|leg)ik[rl])$/.test(v.Bone[1].normalize('NFKC').toLowerCase().replace(/[\s_\-.]/g,'')))
  const options=(n:number[])=>n.map(i=>[String(i),i===0?t('なし','None'):i+' F'] as [string,string])
  const [correction,enable]=useState(false)
  const correct=!!(c.proposal&&correction&&c.ready)
  return <PreviewDialog tool="paths" s={s} title={t('軌跡と足の接地','Motion paths and foot contact')}
    overlay={<PathPreview/>} compare={false} disabled={!!c.busy}
    submit={correct?()=>contact('apply'):undefined} confirm={correct?t('補正を適用','Apply correction'):'OK'}>
    <div className="strip">
      <strong className="text">{s.actors[s.actor]?.name||t('モデル未選択','No model')}</strong>
      <span className="spring"/>
    </div>
    <p>{info}</p>
    <section>
      <strong className="section-title">{t('ボーンの軌跡　前後のフレーム数','Bone path · frames on each side')}</strong>
      <Switch value={String(radius)} options={options([0,10,30,60])} change={n=>update({radius:+n})}/>
      <div className="strip">
        <Switch options={[['0',t('関節','Joint')],['1',t('先端','Tip')]]} value={String(+tip)} change={n=>update({tip:n==='1'})}/>
        <span className="spring"/>
        <label><input type="checkbox" checked={numbers} onChange={e=>update({numbers:e.target.checked})}/>{t('フレーム番号','Frame labels')}</label>
      </div>
      {!!radius&&<p>{t('操作ビューで軌跡上の点をクリックすると、対応するキーを選択できます。移動できるボーンは、点をドラッグして位置を調整できます。','Click a point on the path to select its key. For movable bones, drag a point to adjust the position.')}</p>}
    </section>
    <section>
      <strong className="section-title">{t('前後の姿勢　表示間隔','Ghost poses · frame offset')}</strong>
      <Switch value={String(ghost)} options={options([0,1,3,5,10])} change={n=>update({ghost:+n})}/>
      {!!(radius||ghost)&&<div className="strip"><span style={{color:tone(true)}}>●</span> {t('前','Earlier')}　<span style={{color:tone(false)}}>●</span> {t('後','Later')}</div>}
    </section>
    <section>
      <div className="strip"><strong className="section-title">{t('足の接地','Foot contact')}</strong><span className="spring"/>{t('再生範囲','Playback')}　{s.range.join(' – ')} F</div>
      <div className="strip">
        {feet.map(row=><Btn key={row.name} active={equal(row.target,s.target)} tip={row.name} onClick={()=>{enable(false);void send('choose',{target:row.target})}}>{row.name}</Btn>)}
        <span className="spring"/>
        {c.busy?<Btn tip={t('結果を破棄します','Discard the pending result')} onClick={()=>contact('cancel')}>{t('中止','Cancel')}</Btn>:
        <Btn tip={t('区間の先頭からの足のずれを調べます。','Measure foot drift from the first frame of the range.')} disabled={!c.ready} onClick={()=>contact('measure')}>{t('ずれを測定','Measure drift')}</Btn>}
      </div>
      <p>{c.error??(c.busy?t('足首の位置を計算中…','Checking ankle positions…'):!c.peak?
        t('足を固定したい区間に再生範囲を合わせ、左右どちらかの足IKを選びます。','Set the playback range to the contact interval and select a foot IK controller.'):
        t('最大のずれ','Peak drift')+'　'+c.peak[1].toFixed(4)+'  ('+c.peak[0]+' F)')}</p>
      {c.line&&c.peak&&<svg viewBox="0 0 312 48" style={{width:'100%',background:'var(--base)',borderRadius:3}}>
        <polyline points={c.line.map((d,i)=>[2+308*i/Math.max(1,c.line!.length-1),45-42*d/Math.max(0.00001,c.peak![1])].join(',')).join(' ')} fill="none" stroke="var(--accent)" strokeWidth="1.5"/>
      </svg>}
      {c.proposal&&<div className="strip">
        <span>{t('補正後','After')}　{c.proposal[0].toFixed(4)}　+{countLabel(c.proposal[1],'キー','key')}</span>
        <span className="spring"/><label><input type="checkbox" disabled={!c.ready} checked={correct} onChange={e=>enable(e.target.checked)}/>{t('足の滑りを補正','Correct drift')}</label>
      </div>}
      {c.peak&&!c.proposal&&<p>{t('今の設定で足のずれを減らせる補正は見つかりませんでした。','No correction reduced foot drift with these settings.')}</p>}
    </section>
  </PreviewDialog>
}

type Moving={ptr:number,stamp:number,x:number,y:number,frame:number}
export function PathDrawing({data,interactive}:{data:GuideData,interactive:boolean}){
  const drag=useRef<Moving|null>(null)
  const [offset,shift]=useState<XY>([0,0])
  const [hover,setHover]=useState<number|null>(null)
  function cancel(){drag.current=null;shift([0,0]);setHover(null)}
  useEffect(()=>{
    function key(e:KeyboardEvent){if(!composing(e)&&drag.current&&e.key==='Escape'){e.preventDefault();e.stopPropagation();cancel()}}
    addEventListener('blur',cancel)
    addEventListener('keydown',key,true)
    return ()=>{removeEventListener('blur',cancel);removeEventListener('keydown',key,true)}
  },[])
  if(!data.path)return null
  const {points,ghosts,past,numbers,protected:locked}=data.path
  function grab(e:PointerEvent<SVGCircleElement>,frame:number){
    if(!interactive||e.button!==0||drag.current)return
    e.stopPropagation();e.preventDefault()
    e.currentTarget.setPointerCapture(e.pointerId)
    drag.current={stamp:data.stamp,ptr:e.pointerId,x:e.clientX,y:e.clientY,frame}
    setHover(frame);shift([0,0])
  }
  function move(e:PointerEvent<SVGCircleElement>,end=false){
    const g=drag.current
    if(!g||e.pointerId!==g.ptr)return
    e.stopPropagation()
    const r=e.currentTarget.ownerSVGElement!.getBoundingClientRect()
    const delta:XY=[(e.clientX-g.x)*data.size[0]/r.width,(e.clientY-g.y)*data.size[1]/r.height]
    if(!end){if(!locked)shift(delta);return}
    cancel()
    void send('handles',{command:{cmd:'pathKey',frame:g.frame,stamp:g.stamp,delta}},data.tab)
  }
  const labels:XY[]=[]
  const labelAt=(x:number,y:number,important:boolean)=>{
    if(!important&&(!numbers||labels.some(([u,v])=>Math.abs(u-x)<33&&Math.abs(v-y)<14)))return false
    labels.push([x,y]);return true
  }
  const xy=points.map(([f,[x,y]])=>f===drag.current?.frame?[x+offset[0],y+offset[1]]:[x,y])
  const segment=(early:boolean)=>points.map(([f],i)=>i&&((f<=past)===early)&&f===points[i-1][0]+1?'M'+xy[i-1]+'L'+xy[i]:'').join('')
  const skeleton=(early:boolean)=>ghosts.map(([a,b,before])=>before===early?'M'+a+'L'+b:'').join('')
  return <g pointerEvents="none">
    {[true,false].map(before=><g key={+before} fill="none" stroke={tone(before)}>
      <path d={skeleton(before)} strokeWidth={1.3} opacity={.68}/>
      <path d={segment(before)} stroke="#1c2939" strokeWidth={4} opacity={.8}/>
      <path d={segment(before)} strokeWidth={2}/>
    </g>)}
    {ghosts.map(([,b,before,draw],i)=>draw?<circle key={i} cx={b[0]} cy={b[1]} r={2.2} fill={tone(before)} opacity={.82}/>:null)}
    {points.map(([f,,key,selected],i)=>{
      const [x,y]=xy[i],hot=hover===f||drag.current?.frame===f
      if(x< -50||x>data.size[0]+50||y< -50||y>data.size[1]+50)return null
      return <g key={f} transform={'translate('+x+','+y+')'}>
        <circle r={hot?6:key?4.5:f===past?3.5:1.5} fill={hot?'white':selected||f===past?'#ffc059':tone(f<=past)} stroke="#1c2939"/>
        {key&&labelAt(x,y,hot)&&<text y={y>26?-9:21} textAnchor="middle" fill="#fff" fontSize={12} stroke="#182533" strokeWidth="3" paintOrder="stroke">{f}</text>}
        {key&&interactive&&<circle r="7" fill="transparent" pointerEvents="all" style={{cursor:locked?'pointer':hot&&drag.current?'grabbing':'grab'}}
          onPointerEnter={()=>{if(!drag.current)setHover(f)}} onPointerLeave={()=>{if(!drag.current)setHover(null)}}
          onPointerDown={e=>grab(e,f)} onPointerMove={e=>move(e)} onPointerUp={e=>move(e,true)} onPointerCancel={cancel}
          onLostPointerCapture={()=>{if(drag.current)cancel()}} onDoubleClick={e=>e.stopPropagation()}><title>{f} F</title></circle>}
      </g>
    })}
  </g>
}
