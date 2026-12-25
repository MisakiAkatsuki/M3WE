import {useState,useRef} from 'react'
import {atom,shared,send,t,doc,navigate,selectedMode} from './store'
import type {Workspace,Args} from './store'
import {SearchBox,Btn,Switch,NumberBox,ScrubField} from './widgets'
import './physics.css'

type Source={vector:number[],power:number,frames:number[]}
export type Dynamics={
  models:[number,boolean,boolean,boolean][],bodies:[number,string,boolean,boolean,boolean][],
  mode:number,links:boolean,trace:boolean,
  gpuFrozen:boolean,physicsKeys:boolean,
  seed:number,hz:number,floor:boolean,during:boolean,range:[number,number],frozen:[number,number]|null,
  gravity:Source&{noise:boolean,amount:number},wind:Source&{variation:number,spread:number}
}
export type Section='options'|'gravity'|'wind'|'bodies'
export const physicsSection=shared<Section|null>('physics',null)
export const sections=():[Section,string][]=>[
  ['options',t('計算','Solver')],['gravity',t('重力','Gravity')],['wind',t('風','Wind')],['bodies',t('剛体','Bodies')]
]
function request(s:Workspace,cmd:string,args:Args={}){
  return send('force',{version:s.version,command:{cmd,...args}},s.tab)
}

export function Compass({s,kind,vector:v}:{s:Workspace,kind:'light'|'gravity'|'wind',vector:number[]}){
  const deg=Math.PI/180
  const horizontal=Math.hypot(v[0],v[2])
  const previous=useRef(0)
  const bearing=horizontal<1e-5?previous.current:Math.atan2(v[2],v[0])/deg
  const tilt=Math.atan2(v[1],horizontal)/deg
  const submit=(vector:number[])=>request(s,'direction',{kind,vector})
  const ang=(az:number,el:number)=>{
    previous.current=az
    const r=Math.cos(el*deg)
    const clean=(n:number)=>Math.abs(n)<1e-6?0:n
    submit([clean(r*Math.cos(az*deg)),clean(Math.sin(el*deg)),clean(r*Math.sin(az*deg))])
  }
  const axes=['X','Y','Z']
  return <div className="force-compass">
    <div className="force-poles">{axes.flatMap((k,i)=>[-1,1].map(n=>{
      const label=(n>0?'+':'−')+k
      return <Btn key={label} className={'ch'+i} tip={t('方向を指定  ','Point toward ')+label}
        active={v[i]*n>0&&v.every((x,j)=>i===j||Math.abs(x)<1e-5)}
        onClick={()=>submit(axes.map((_,j)=>i===j?n:0))}>{label}</Btn>
    }))}</div>
    <div className="force-inline">
      <label><span>{t('方位角','Azimuth')}</span><NumberBox label={t('XからZへの角度（°）','Angle from X toward Z (°)')} v={bearing} min={-360} max={360} precision={1} onSet={n=>ang(n,tilt)}/>°</label>
      <label><span>{t('仰角','Elevation')}</span><NumberBox label={t('水平面からの角度（°）','Angle above the XZ plane (°)')} v={tilt} min={-90} max={90} precision={1} onSet={n=>ang(bearing,n)}/>°</label>
      <Btn tip={t('方向を反転','Reverse direction')} onClick={()=>submit(v.map(x=>-x))}>{t('反転','Flip')}</Btn>
    </div>
  </div>
}

function Strength({label,n,max,set,slide=max}:{label:string,n:number,max:number,slide?:number,set:(n:number)=>void}){
  const [scratch,update]=useState<number|null>(null)
  return <label className="power-scale">{label}
    <input type="range" min={0} max={Math.max(slide,n)} step={.1} value={scratch??n} aria-label={label}
      onChange={e=>update(Number(e.target.value))}
      onPointerUp={e=>{set(Number(e.currentTarget.value));update(null)}} onPointerCancel={()=>update(null)}
      onBlur={()=>{if(scratch!==null){set(scratch);update(null)}}}
      onKeyUp={()=>{if(scratch!==null){set(scratch);update(null)}}}/>
    <NumberBox label={label} min={0} max={max} v={scratch??n} step={.1} precision={2} onSet={set}/>
  </label>
}

function Force({s,kind}:{s:Workspace,kind:'gravity'|'wind'}){
  const f=s.forces
  const wind=kind==='wind',index=wind?2:1
  const at=Math.floor(s.tick.at)
  const {frames,vector,power}=f[kind]
  const keyed=frames.includes(at)
  const cmd=(name:string,p:Args)=>request(s,name,{wind,...p})
  const exclusions=f.models.filter(m=>m[index]).length
  const fixed=!wind&&at===0&&s.prefs.mmdKeys
  return <>
    <div className="force-scope">
      <strong>{!frames.length?t('シーン全体','Entire scene'):at+' F'}</strong>
      <span>{!frames.length?t('時間に合わせて変化させるには、最初にキーを登録してください。','Set a key to start animating this setting.'):
        keyed?t('このフレームのキーを編集します。','Changes update the key at this frame.'):t('値を変えるとキーが追加されます。','Changing a value adds a key.')}</span>
    </div>
    <div className="force-row">
      <Btn tip={t('前のキー','Previous key')} disabled={!frames.some(k=>k<at)} icon="prev" onClick={()=>cmd('seek',{next:false})}/>
      <Btn tip={t('次のキー','Next key')} disabled={!frames.some(k=>k>at)} icon="next" onClick={()=>cmd('seek',{next:true})}/>
      <Btn className="key-action" tip={t('現在のフレームにキーを登録','Set key on the current frame')} icon="diamond" solid={keyed} onClick={()=>cmd('key',{remove:false})}>{at} F</Btn>
      <Btn disabled={!keyed||fixed} tip={fixed?t('MMDのキー設定では0 Fのキーを削除できません。','MMD key bindings protect the key at frame 0 from deletion.'):t('現在のキーを削除','Remove key')} onClick={()=>cmd('key',{remove:true})}>{t('削除','Delete')}</Btn>
    </div>
    <div className="force-stack">
      <Strength label={wind?t('強さ','Strength'):t('加速度','Acceleration')} n={power} slide={wind?100:20} max={wind?100:1000} set={v=>request(s,kind,wind?{strength:v}:{power:v})}/>
      <div className="force-xyz">{['X','Y','Z'].map((title,i)=>
        <label key={i} className={'ch'+i}>{title}<NumberBox label={title} v={vector[i]} step={.1} precision={3}
          min={-1000} max={1000} onSet={n=>request(s,'direction',{kind,vector:vector.map((x,j)=>i===j?n:x)})}/></label>)}</div>
      <Compass s={s} kind={kind} vector={vector}/>
      {wind?<><div className="faint force-general">{t('風の変化（全区間）','Wind variation (entire scene)')}</div>
        <Strength label={t('強さの変化','Variation')} n={f.wind.variation} max={100} set={variation=>request(s,'wind',{variation})}/>
        <Strength label={t('広がり °','Spread °')} n={f.wind.spread} max={90} set={spread=>request(s,'wind',{spread})}/>
        <Btn tip={t('現在位置から45 Fの突風を作成','Add a 45-frame gust at the playhead')} onClick={()=>request(s,'gust')}>{t('突風を追加','Add gust')}  45 F</Btn></>:
        <><div className="force-row"><label><input type="checkbox" checked={f.gravity.noise} onChange={e=>request(s,'gravity',{noise:e.target.checked})}/>{t('重力を揺らす','Vary gravity')}</label>
          <span className="spring"/><Btn tip={frames.length?t('現在のフレームの重力を初期値に戻す','Reset gravity at this frame'):t('シーン全体の重力を初期値に戻す','Reset gravity for the scene')} onClick={()=>request(s,'gravityReset')}>{t('初期値','Reset')}</Btn></div>
          {f.gravity.noise&&<Strength label={t('揺れ幅','Noise level')} n={f.gravity.amount} slide={20} max={1000} set={amount=>request(s,'gravity',{amount})}/>}</>}
    </div>
    <details open><summary>{t('除外するモデル','Excluded models')}　{exclusions} / {f.models.length}</summary>
      <div className="force-stack">
        <Btn disabled={!exclusions} tip={t('除外を解除','Clear exclusions')} onClick={()=>cmd('exclude',{actor:null})}>{t('全モデルに適用','Apply to all models')}</Btn>
        {f.models.map(m=><label key={m[0]} title={s.actors[m[0]]?.name}><input type="checkbox" disabled={!m[3]} checked={m[index]} onChange={()=>cmd('exclude',{actor:m[0]})}/><span className="text">{m[0]+1} · {s.actors[m[0]]?.name}</span></label>)}
      </div></details>
  </>
}

function Bodies({s}:{s:Workspace}){
  const {links,bodies,mode,trace}=s.forces
  const [query,filter]=useState(''),[scope,select]=useState("1")
  const matches=bodies.filter(([,n])=>n.toLowerCase().includes(query.trim().toLowerCase()))
  const any=bodies.some(b=>b[2]),guides=(mode:number,links:boolean)=>request(s,'guides',{mode,links})
  return <>
    <div className="force-stack">
      <strong>{t('操作ビューの剛体表示','Bodies in the work view')}</strong>
      <Switch options={[[ '0',t('なし','Hide')],['2',t('選択モデル','Active model')],['1',t('すべて','All')]]}
        value={String(mode)} change={v=>guides(Number(v),links)}/>
      <label><input type="checkbox" checked={links} onChange={e=>guides(mode||2,e.target.checked)}/>{t('ジョイントを表示','Show joints')}</label>
    </div>
    <div className="force-stack">
      <div className="force-row"><strong className="text">{s.actors[s.actor]?.name??t('モデル未選択','Select a model')}</strong><span className="spring"/>
        <Btn tip={t('物理ボーンをすべて選択','Select all dynamic bones')} disabled={!bodies.length} onClick={()=>request(s,'bodies')}>{t('すべて','Select all')}</Btn></div>
      <SearchBox label={t('物理ボーンを検索','Find a dynamic bone')} value={query} change={filter}/>
      <div className="body-list">{matches.map(([index,name,marked,here,off])=><Btn key={index}
        tip={name+(here?t('  現在位置にキーあり','  Key at playhead'):'')} active={marked} onClick={()=>request(s,'bodies',{index})}>
        <span className="text">{name}</span><span className="spring"/>{here?'◇':''}{off?t('停止','Off'):t('計算','On')}</Btn>)}
        {!matches.length&&<p className="empty">{t('対象のボーンがありません','No matching dynamic bones')}</p>}</div>
      <div className="force-row"><Btn tip={t('前の切り替えキー','Previous switch')} icon="prev" disabled={!any} onClick={()=>request(s,'nextBody',{next:false})}/>
        <Btn tip={t('次の切り替えキー','Next switch')} icon="next" disabled={!any} onClick={()=>request(s,'nextBody',{next:true})}/>
        {[true,false].map(enabled=><Btn key={Number(enabled)} disabled={!any} tip={enabled?t('ここから計算','Enable from here'):t('ここから停止','Disable from here')} icon="diamond"
          onClick={()=>request(s,'bodyKey',{enabled})}>{enabled?t('計算','On'):t('停止','Off')}</Btn>)}</div>
      {trace&&<Btn tip={t('物理演算後のボーンの姿勢をキーに記録','Record the simulated pose')} onClick={()=>request(s,'trace')}>{t('姿勢を記録','Record pose')}</Btn>}
    </div>
    <details><summary>{t('物理キーの一括変更','Batch edit physics keys')}</summary><div className="force-stack">
      <Btn disabled={!bodies.length} tip={t('このモデルの全フレームから、物理演算がオンのキーだけを選びます。','Select keys with physics enabled across the entire timeline of this model.')} onClick={async()=>{
        if(await request(s,'selectEnabled')&&doc.get()?.tab===s.tab){
          select("0");selectedMode.set('list');navigate('boneKeys')
        }
      }}>{t('物理演算がオンのキーを選択','Select keys with physics on')}</Btn>
      <Switch options={[[ '0',t('選択キー','Selection')],['1',t('再生範囲','Range')],['2',t('全区間','All frames')]]} value={scope} change={select}/>
      <div className="force-row">{[t('計算','Enable'),t('停止','Disable'),t('反転','Invert')].map((x,method)=>
        <Btn key={x} tip={x} onClick={()=>request(s,'convert',{scope:Number(scope),method})}>{x}</Btn>)}</div></div></details>
  </>
}

// The first compute pipeline can take longer than a frame. Reflect the
// request immediately in either panel and release it even on failure.
const pendingGPU=atom<{kind:'springs'|'rays',enable:boolean}|null>(null)
export function usePreviewToggle(s:Workspace){
  const pending=pendingGPU.use()??(s.quality.preparingSprings?{kind:'springs',enable:true}:null)
  const toggle=async(kind:'springs'|'rays',enable:boolean)=>{
    if(pendingGPU.get())return
    pendingGPU.set({kind,enable})
    try{await send('quality',{change:{kind,enable}},s.tab)}
    finally{pendingGPU.set(null)}
  }
  return {pending,toggle}
}

function Solver({s}:{s:Workspace}){
  const {pending,toggle}=usePreviewToggle(s)
  const {seed,hz,floor,during,range:[start,end],frozen}=s.forces
  const [confirm,set]=useState('')
  const options=(a:Args)=>request(s,'options',a)
  const range=(start:number,end:number)=>request(s,'range',{start,end})
  const locked=!!s.bake||pending?.kind==='springs'
  const q=s.quality,gpu=(q.gpuBake||q.preparingSprings)&&!s.forces.physicsKeys
  const bake=()=>send('bake',{kind:gpu?'gpuPhysics':'physics'},s.tab)
  return <>
    <div className="force-stack">
      <label>{t('計算のタイミング','Simulation')}<select value={s.physics} onChange={e=>send('physics',{mode:e.target.value,modern:s.modern})}>
        <option value="Always">{t('常時','Always')}</option><option value="Playback">{t('再生中のみ','Playback')}</option>
        <option value="Trace">{t('トレース','Trace')}</option><option value="Off">{t('無効','Off')}</option></select></label>
      <Switch label={t('計算方法','Solver')} options={[['0',t('MMD互換','MMD')],['1',t('伸びを抑える','Reduced stretch')]]} value={s.modern?'1':'0'}
        change={v=>send('physics',{mode:s.physics,modern:v==='1'})}/>
      <p className="solver-hint">{s.modern
        ?t('髪や衣装の伸びを抑えます。「MMD互換」とは揺れ方が異なります。','This reduces stretching in hair and clothing. The motion differs from MMD compatible mode.')
        :t('髪や衣装が伸びすぎるときは「伸びを抑える」を試してください。','If hair or clothing stretches too far, try Reduced stretch.')}</p>
      <div className="force-inline frequency"><span>{t('計算頻度','Frequency')}</span>
        <Switch options={[30,60,120].map(n=>[String(n),n+' Hz'])} value={String(hz)} change={v=>options({hz:Number(v)})}/>
      </div>
      <div className="force-inline"><ScrubField className="seed-field" label={t('シード値','Random seed')} v={seed}
        min={-2147483648} max={2147483647} onSet={seed=>options({seed})}/>
        <Btn tip={t('シード値を1に戻す','Reset seed to 1')} disabled={seed===1} onClick={()=>options({seed:1})}>{t('初期値','Reset')}</Btn></div>
      <label><input type="checkbox" checked={floor} onChange={e=>options({floor:e.target.checked})}/>{t('床との衝突','Ground collision')}</label>
      <label><input type="checkbox" checked={during} onChange={e=>options({during:e.target.checked})}/>{t('再生時に物理キーを使用','Use physics keys during playback')}</label>
      <Btn tip={t('現在のフレームで剛体を初期位置に戻す','Reset bodies at the current frame')} onClick={()=>request(s,'restart')}>{t('剛体の位置をリセット','Reset body positions')}</Btn>
    </div>
    <details open><summary>{t('物理演算の固定','Bake simulation')}</summary>
      <div className="force-stack">
        <label aria-busy={pending?.kind==='springs'}><input type="checkbox" checked={pending?.kind==='springs'?pending.enable:gpu}
          disabled={locked||!!pending||q.busy||s.forces.physicsKeys||!q.deform||!q.accelerated||q.springs&&!q.gpuBake}
          onChange={e=>{set('');void toggle('springs',e.target.checked)}}/>
          {t('髪と衣装のGPU物理演算','GPU hair and clothing physics')}</label>
        {pending?.kind==='springs'?<span>{t('GPUを準備中…','Preparing GPU…')}</span>:s.forces.physicsKeys?<span>{t('物理キーがあるため、CPUで物理演算を行います。','Physics keys are present, so this scene uses CPU physics.')}</span>:
          q.springStatus==='next'?<span>{t('次の再生からGPUを使います。','GPU physics starts on the next playback.')}</span>:
          q.springs&&!gpu?<span>{t('このシーンの物理演算にはCPUを使います。','This scene uses CPU physics.')}</span>:
          gpu&&<span>{t('固定した範囲の動きは作品に保存され、書き出す映像にも反映されます。','Baked motion is saved with the project and included in exports.')}</span>}
        <div className="force-row"><span>{t('範囲','Range')}</span><span className="spring"/>
          <Btn tip={t('再生範囲に合わせる','Use playback range')} disabled={locked} onClick={()=>range(...s.range)}>{t('再生範囲','Playback')}</Btn>
          <Btn tip={t('全区間に合わせる','Use entire scene')} disabled={locked} onClick={()=>range(0,s.end)}>{t('全区間','All')}</Btn></div>
        <div className="force-inline"><NumberBox label={t('固定の開始','Bake start')} v={start} min={0} max={end} disabled={locked} onSet={v=>range(v,end)}/>–
          <NumberBox label={t('固定の終了','Bake end')} v={end} min={start} max={s.end} disabled={locked} onSet={v=>range(start,v)}/> F</div>
        {frozen&&<span className="baked-range">{s.forces.gpuFrozen?t('GPUで固定済み','GPU bake'):t('固定済み','Baked')}　{frozen.join(' – ')} F</span>}
        <div className="force-row">
          <Btn disabled={locked||!s.actors.length||gpu&&q.busy} tip={t('指定した範囲の物理演算を計算して固定','Bake the simulation in this range')} className="main-force"
            onClick={()=>{if(frozen)set('bake');else void bake()}}>{gpu?(frozen?t('GPUで再計算','Rebake on GPU'):t('GPUで固定','Bake on GPU')):frozen?t('再計算','Bake again'):t('計算して固定','Bake range')}</Btn>
          {frozen&&<Btn disabled={locked} tip={t('固定を解除','Release bake')} onClick={()=>set('thaw')}>{t('固定を解除','Release')}</Btn>}
        </div>
        {(confirm==='bake'||confirm==='thaw')&&frozen&&<div className="force-verify">
          {confirm==='bake'?t('固定済みの結果を置き換えますか？','Replace the existing bake?'):t('固定した計算結果を破棄しますか？','Discard the baked simulation?')}
          <div className="force-row"><Btn tip={t('キャンセル','Cancel')} onClick={()=>set('')}>{t('キャンセル','Cancel')}</Btn>
          <Btn tip={t('続行','Continue')} onClick={()=>{if(confirm==='thaw')void request(s,'thaw',{range:frozen});else void bake();set('')}}>{t('続行','Continue')}</Btn></div></div>}
      </div></details>
    <details><summary>{t('物理設定の初期化','Reset simulation settings')}</summary><div className="force-stack">
      <span>{t('重力と風のキーも削除されます。','This also clears gravity and wind keys.')}</span>
      <Btn disabled={locked} tip={t('物理設定を初期化','Reset simulation settings')} onClick={()=>request(s,'reset')}>{t('初期化','Reset')}</Btn></div></details>
  </>
}
export function Physics({s,part}:{s:Workspace,part:Section}){
  return <div className="ins-content force-panel">
    <div className="force-nav"><Switch options={sections()} value={part} change={v=>physicsSection.set(v as Section)}/></div>
    {part==='options'?<Solver s={s}/>:part==='bodies'?<Bodies s={s}/>:<Force s={s} kind={part}/>}
  </div>
}
