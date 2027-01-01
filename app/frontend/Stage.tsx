import {invoke} from '@tauri-apps/api/core'
import {navigation} from './gestures'
import {gestureHint,trackpadItem} from './TrackpadPanel'
import {commandKey} from './platform'
import {monitorItems,Overlay} from './Projector'
import {useEffect,useLayoutEffect,useMemo,useRef,useState} from 'react'
import {Grip} from './Dock'
import {outlineItem} from './Objects'
import {SceneEnd} from './SceneEnd'
import {ProjectNav,SequenceHeading} from './Sequence'
import {pane,clock,playhead,navigate,panelLabel,panelSides,send,t,burst,isLight,timecode,clamp,previewLabel,previewRates} from './store'
import type {Workspace,Args} from './store'
import {Btn,CommandStrip,Menu,NumberBox,Icon,divider,useBounds} from './widgets'
import type {SymbolName} from './widgets'
import {CameraViews,Tracking} from './Rig'
import {BackgroundMenu} from './Backdrop'
import {Handles,ToolsBar} from './Handles'
import {ViewAxes,viewDirections,WorkLabel} from './ViewAxes'
import {Reference,CompareMenu} from './Compare'
import {TitleOverlay} from './Media'
import {looks,shadowTypes} from './Quality'

export function CaptureTools({final=false}:{final?:boolean}){
  const note=final?t('補正後の画像を出力サイズで','Final image at output size · '):t('出力サイズで','At output size · ')
  return <>
    <Btn tip={note+t('コピー','Copy frame')} icon="copy" onClick={()=>send('capture',{method:'copy'})}><span>{t('画像コピー','Copy frame')}</span></Btn>
    <Btn tip={note+t('PNG保存　Ctrl＋クリックでクイック保存','Save PNG · Ctrl+click for quick save')} icon="save"
      onClick={e=>send('capture',{method:commandKey(e)?'quick':'png'})}><span>{t('PNG保存','Save PNG')}</span></Btn>
  </>
}

export function Time(){
  const at=playhead.use()
  return <div className="time"><NumberBox label={t('現在のフレーム','Current frame')} min={0} v={Math.floor(at)} onSet={frame=>send('seek',{frame})}/>
    <b>F</b><span>{timecode(at)}</span></div>
}
export function Playback({s,jump}:{s:Workspace,jump?:(forward:boolean)=>void}){
  const tick=clock.use()
  const rate=(hz:number,speed:number)=>send('rate',{hz,speed})
  const step=(n:number)=>send('seek',{frame:clamp(Math.floor(tick.at)+n,0,s.end)})
  return <div className="transport strip">
    <div className="frame-readouts"><Time/>{divider}{s.project.active===0?<span className="sequence-end" title={t('シーケンスの長さは、カットの順序と長さから自動で決まります。','The order and duration of the cuts determine the sequence length.')}><span>{t('最終フレーム','Last frame')}　</span>{s.end} F</span>:<SceneEnd key={s.tab} s={s}/>}</div>
    <div className="buttons">
      <Btn tip={t('再生範囲の先頭  Home','Range start  Home')} icon="first" solid onClick={()=>send('seek',{frame:s.range[0]})}/>
      <Btn tip={s.project.active===0&&!jump?t('前のカット  J','Previous cut  J'):t('前のキー  J','Previous key  J')} icon="prev" onClick={()=>jump?jump(false):send('jump',{forward:false})}/>
      <Btn tip={t('1フレーム戻る  ←','Previous frame  ←')} icon="left" onClick={()=>step(-1)}/>
      <Btn className="run" tip={tick.playing?t('停止  Space','Stop  Space'):t('再生  Space','Play  Space')} active={tick.playing} icon={tick.playing?'stop':'play'} solid onClick={()=>send('play')}/>
      <Btn tip={t('1フレーム進む  →','Next frame  →')} icon="right" onClick={()=>step(1)}/>
      <Btn tip={s.project.active===0&&!jump?t('次のカット  K','Next cut  K'):t('次のキー  K','Next key  K')} icon="next" onClick={()=>jump?jump(true):send('jump',{forward:true})}/>
      <Btn tip={t('再生範囲の末尾  End','Range end  End')} icon="last" solid onClick={()=>send('seek',{frame:s.range[1]})}/>
      <Btn tip={t('ループ再生','Loop')} icon="loop" active={s.looped} onClick={()=>send('loop')}/>
    </div>
    <div className="play-settings">
      {tick.audition&&<Btn icon="fit" tip={t('再生中の区間を表示','Frame preview range')}
        onClick={()=>navigate('audition',tick.audition??undefined)}>
        <span className="preview-span">{tick.audition[0]} – {tick.audition[1]} F</span>
      </Btn>}
      <Menu tip={t('再生速度と表示フレームレート','Playback speed and frame rate')} items={[
        t('速度','Speed'),...[0.25,0.5,1,1.5,2].map(speed=>({label:speed+'×',checked:speed===s.speed,run:()=>rate(s.hz,speed)})),
        t('プレビュー','Preview'),...previewRates.map(hz=>({label:previewLabel(hz),checked:hz===s.hz,run:()=>rate(hz,s.speed)}))
      ]}>{s.speed}×<span className="preview-rate">{previewLabel(s.hz)}</span></Menu>
    </div>
  </div>
}
function cameraOptions(s:Workspace){
  return [viewDirections(s.tab),
    [{label:t('透視投影 / 平行投影','Perspective / orthographic'),run:()=>send('perspective')},
    {label:t('モデル全体','Frame model'),run:()=>send('fit')}]] .flat()
}
function Guides({guide}:{guide:number}){
  return <svg viewBox="0 0 100 100" preserveAspectRatio="none" className="guides">
    {guide&1?<path d="M33.33 0V100 M66.67 0V100 M0 33.33H100 M0 66.67H100"/>:null}
    {guide&2?<path d="M50 0V100 M0 50H100"/>:null}
    {guide&4?<><rect x="5" y="5" width="90" height="90"/><rect x="10" y="10" width="80" height="80" strokeDasharray="4 4"/></>:null}
  </svg>
}
function LensName({s,monitor=false}:{s:Workspace,monitor?:boolean}){
  const tick=clock.use()
  const i=monitor||tick.playing?tick.out??s.rig.out:s.rig.finder??s.rig.out
  return <>{t('カメラ','Camera')} {i+1}</>
}
export function Stage({s,composite,showScope}:{s:Workspace,showScope?:boolean,composite?:{toolbar:React.ReactNode,overlay:React.ReactNode,jump:(forward:boolean)=>void}}){
  const [surface,{w,h}]=useBounds<HTMLDivElement>()
  const light=isLight.use()
  const [tool,toolSet]=useState<'pointer'|'orbit'|'pan'|'zoom'>('pointer')
  useEffect(()=>{if(s.handles.bones)toolSet('pointer')},[s.handles.bones])
  const [guide,setGuide]=useState(0)
  const ratio=s.size[0]/Math.max(1,s.size[1])
  const gh=Math.min(h,w/ratio)*s.drawing.gate
  const fxInputs=(!composite&&s.fxLive&&s.fxInputs)||0
  useEffect(()=>{
    const el=surface.current
    if(!fxInputs||!el||gh<=0||ratio<=0)return
    // Send only the input channels requested by this scene's trusted effect.
    // Keep drag origins in clip space, including when the output gate is inset.
    let raf=0,buttons=0,point=[0,0],pending=false
    const update=(pointer:boolean)=>{
      if(pointer){cancelAnimationFrame(raf);raf=0}
      if(!pointer&&(pending||document.hidden||clock.get().playing))return
      pending=true
      void invoke('edit_fx',{tab:s.tab,request:pointer?{op:'input',point,buttons}:{op:'input'}})
        .catch(()=>{}).finally(()=>{pending=false})
    }
    const read=(e:PointerEvent)=>{
      if(e.pointerType!=='mouse')return
      const r=el.getBoundingClientRect()
      point=[(2*(e.clientX-r.left)-r.width)/(gh*ratio),(r.height-2*(e.clientY-r.top))/gh]
      const mask=e.buttons&7
      if(mask!==buttons){buttons=mask;update(true)}
      else if(!raf)raf=requestAnimationFrame(()=>update(true))
    }
    const up=(e:PointerEvent)=>{if(buttons)read(e)}
    const reset=()=>{if(buttons){buttons=0;update(true)}}
    if(fxInputs&1){
      el.addEventListener('pointerdown',read,true)
      el.addEventListener('pointermove',read,true)
      window.addEventListener('pointerup',up,true)
      window.addEventListener('pointercancel',reset,true)
      window.addEventListener('blur',reset)
    }
    const timer=fxInputs&2?window.setInterval(()=>update(false),1000/30):undefined
    return ()=>{
      clearInterval(timer)
      cancelAnimationFrame(raf)
      reset()
      el.removeEventListener('pointerdown',read,true)
      el.removeEventListener('pointermove',read,true)
      window.removeEventListener('pointerup',up,true)
      window.removeEventListener('pointercancel',reset,true)
      window.removeEventListener('blur',reset)
    }
  },[surface,fxInputs,s.tab,gh,ratio])
  const showMonitor=!composite&&s.prefs.monitor&&!s.projector&&(!s.camera||(s.rig.finder!=null&&s.rig.finder!==s.rig.out)||!!s.dialogue)&&s.library?.preview==null&&!s.startScreen&&w>330&&h>175
  const scale=[.69,1,1.38][s.prefs.overlay.size]??1
  const minBar=182
  const previewW=Math.floor(Math.min(Math.max(minBar,Math.min(350*scale,w*.28*scale)),w-64,h*.58*ratio)),previewH=Math.round(previewW/ratio)
  const moving=useRef<{x:number,y:number,at:[number,number]}|null>(null)
  const [anchor,setAnchor]=useState<[number,number]|null>(null)
  const room=[w-previewW-24,h-previewH-49].map(v=>Math.max(1,v))
  const current=anchor??s.prefs.overlay.anchor
  const mx=12+Math.round(room[0]*current[0]),my=37+Math.round(room[1]*current[1])
  // Portrait previews can be narrower than their controls. Keep the header on the stage.
  const barW=Math.max(minBar,previewW),barX=Math.max(12-mx,previewW-barW)
  const sides=panelSides.use()
  const report=useMemo(()=>burst((rect:Args)=>send('viewport',{rect,detached:panelLabel==="panel-view",scale:devicePixelRatio},null)),[])
  useLayoutEffect(()=>{
    const sync=()=>{
      const element=surface.current
      if(!element||!w||!h||element.clientWidth!==w||element.clientHeight!==h)return
      const rect=element.getBoundingClientRect()
      const px=(x:number)=>Math.round(x*devicePixelRatio)
      const clientW=px(innerWidth),clientH=px(innerHeight)
      const x=Math.max(0,px(rect.left)),y=Math.max(0,px(rect.top))
      const right=Math.min(clientW,px(rect.right)),bottom=Math.min(clientH,px(rect.bottom))
      if(right-x<2||bottom-y<2)return
      // Round both edges together at fractional scale factors.
      const left=px(rect.left+mx),top=px(rect.top+my)
      const iw=px(rect.left+mx+previewW)-left,ih=px(rect.top+my+previewH)-top
      const monitor=showMonitor&&iw>=2&&ih>=2&&left>=x&&top>=y&&left+iw<=right&&top+ih<=bottom?
        [left,top,iw,ih]:null
      void report({x,y,w:right-x,h:bottom-y,clientW,clientH,light,monitor})
    }
    sync()
    window.addEventListener('resize',sync)
    return ()=>{window.removeEventListener('resize',sync)}
  },[w,h,light,surface,report,showMonitor,previewW,previewH,mx,my,s.tab,sides,JSON.stringify(s.prefs.layout.tree),s.prefs.layout.order.join(),s.prefs.layout.detached.join(),s.prefs.layout.tallSides])
  const drag=useRef<{x:number,y:number,middle:boolean,ctrl:boolean,shift:boolean,id:number}|null>(null)
  const orbit=useMemo(()=>{
    let sending=false,dx=0,dy=0
    return async(x:number,y:number,middle:boolean,ctrl:boolean,shift:boolean)=>{
      dx+=x;dy+=y
      if(sending)return
      sending=true
      while(dx||dy){
        const args={dx,dy,middle,ctrl,shift}
        dx=dy=0
        if(!await send('orbit',args,s.tab))break
      }
      sending=false
    }
  },[s.tab])
  const pad=useRef<HTMLDivElement>(null)
  const navigateView=!composite&&s.project.active!==0&&!s.dialogue&&s.library?.preview==null&&!s.startScreen
  // A new snapshot object is sent for unrelated editor changes. Only rebind
  // input when the settings themselves change, including in a detached view.
  const controls=JSON.stringify(s.prefs.trackpad)
  useLayoutEffect(()=>{
    if(pad.current&&navigateView)return navigation(pad.current,s.prefs.scrollMode,(op,args)=>send(op,args,s.tab),s.prefs.trackpad)
  },[navigateView,s.prefs.scrollMode,controls,s.tab])
  const motionHint=gestureHint(s.prefs)
  const objects:[typeof tool,string][]=[['pointer',t('選択','Select')],['orbit',t('視点を回転  右ドラッグ','Orbit  Right drag')],['pan',t('平行移動  中ドラッグ','Pan  Middle drag')],['zoom',t('ズーム  Ctrl＋右ドラッグ','Zoom  Ctrl + right drag')]]
  const sizes=[t('三分割','Thirds'),t('中央','Center'),t('セーフエリア','Safe areas')]
  const styles=looks(),shades=shadowTypes(),dxrUnavailable=!s.quality.dxrAvailable
  const look=styles.find(i=>i.look===s.drawing.look)?.label
  const fallback=s.preview.ready&&!s.quality.busy&&dxrUnavailable&&(s.shadows==='dxr'||s.quality.dxr.reflections)
  if(composite)return <section className="viewer comp-view">
    {composite.toolbar}
    <div className="comp-matte">
      <div className="stage" ref={surface} style={{width:'min(100cqw, '+(ratio*100)+'cqh)',height:'min(100cqh, '+(100/ratio)+'cqw)'}}>
        {composite.overlay}
        <TitleOverlay w={w} h={h}/>
      </div>
    </div>
    <Playback s={s} jump={composite.jump}/>
  </section>
  return <section className="viewer">
    <CommandStrip className="view-menu" grip={<><Grip panel="view"/>{showScope&&<ProjectNav s={s}/>}</>}
      trailing={<div className="viewer-captures" role="group" aria-label={t('現在のフレーム','Current frame')}>{divider}<CaptureTools/></div>}>
      {s.project.active===0?<SequenceHeading s={s}/>:s.library?.preview!=null?<><Icon name="clip"/><strong>{t('プリセットの確認','Preset preview')}</strong>
        <Btn tip={t('プリセットの確認を終了  Esc','End preset preview  Esc')} icon="close" onClick={()=>send('library',{command:{kind:'stop'}})}>{t('確認を終了','End preview')}</Btn></>:
s.dialogue?<><Icon name="morph"/><strong className="text">{s.actors[s.actor]?.name}</strong>{divider}
        {[t('顔 10°','Face 10°'),t('全身','Full body'),t('出力カメラ','Output camera')].map((label,lens)=>
          <Btn tip={label} key={lens} active={s.faceLens===lens} onClick={()=>send('expression',{open:true,lens})}>{label}</Btn>)}
        {s.faceLens<2&&<Btn icon="light" tip={t('顔を正面から照らす確認用のライトを切り替えます。書き出す映像には影響しません。','Toggle a front light to check facial expressions. It does not affect exports.')} active={!s.prefs.sceneFaceLight} onClick={()=>send('faceLight')}>{t('正面ライト','Front light')}</Btn>}
      </>:<>
      <CameraViews s={s}/>
      {divider}
      <Menu items={[...cameraOptions(s),'',
        ...[t('面を表示','Solid'),t('ワイヤーを重ねて表示','Wireframe overlay'),t('ワイヤーのみ','Wireframe only')]
          .map((label,mode)=>({label,checked:mode===s.drawing.wire,disabled:mode>0&&!s.actors.length,run:()=>send('wire',{mode})})),
        '',t('スクロール操作','Scroll controls'),
        ...(['auto','pan','zoom'] as const).map((mode,i)=>({
          label:[t('自動判定','Automatic'),t('常に平行移動','Always pan'),t('常にズーム','Always zoom')][i],
          hint:motionHint,checked:mode===s.prefs.scrollMode,run:()=>send('scrollMode',{mode})
        })),trackpadItem()
      ]} tip={t('視点とモデルの表示','View and model display')}>{t('視点','View')}</Menu>
      <Tracking s={s}/>
      <BackgroundMenu s={s}/>
      <Menu className="viewer-look" tip={t('描画スタイル・輪郭線・影','Rendering style, outlines and shadows')+(look?' · '+look:'')} items={[
        t('描画スタイル','Rendering style'),
        ...styles.map(({look,label,hint})=>({label,hint,checked:s.drawing.look===look,run:()=>send('look',{look})})),
        {label:t('輪郭線を描画','Draw outlines'),checked:s.drawing.edges,run:()=>send('edges')},
        outlineItem(s), '',
        t('影の方式','Shadow mode'),
        ...shades.map(([style,label])=>({label,checked:style===s.shadows,disabled:style==='dxr'&&dxrUnavailable,run:()=>send('shadows',{style})})), '',
        {label:t('スタイルと影の設定…','Style and shadow settings…'),run:()=>pane.set('quality-style')},
        {label:t('高解像度のセルフ影（4096 px）','High-resolution self shadows (4096 px)'),checked:s.drawing.high,disabled:s.shadows==='dxr',run:()=>send('highShadow')},
        {label:t('地面に落ちる影…','Ground shadow settings…'),run:()=>pane.set('ground')}
      ]}><Icon name="image"/><span className="look-title">{t('見た目','Look')}</span><span>{look}</span></Menu>
      {fallback&&<Btn tip={t('DXRを使用できないため、通常の描画でプレビューしています。クリックすると描画方式を変更できます。','DXR is unavailable. The preview uses standard rendering. Click to change the renderer.')} onClick={()=>pane.set('quality-gpu')}>{t('DXR 未使用','DXR inactive')}</Btn>}
      <Menu className="viewer-guides" tip={t('ガイド','Guides')} icon="grid" items={[
        {label:t('操作ビューの床グリッド','Work view grid'),checked:s.grid,run:()=>send('grid')},'',
        ...sizes.map((label,n)=>({label,checked:!!(guide&(1<<n)),run:()=>setGuide(guide^(1<<n))})), '',
        {label:t('枠外を隠す','Hide outside frame'),checked:s.prefs.hideOutside,run:()=>send('mask')},'',
        ...[['fit',t('余白なし','Fit to view')],['narrow',t('余白・小','Small margin')],['standard',t('余白・中','Medium margin')],['wide',t('余白・大','Large margin')]].map(([value,label])=>({
          label,checked:(s.prefs.overscan?s.prefs.margin:'fit')===value,run:()=>send('margin',{value})}))

      ]}><span>{t('ガイド','Guides')}</span></Menu>
      {!s.camera&&<Btn active={!!(s.handles.path.radius||s.handles.path.ghost)} tip={t('ボーンの軌跡、前後の姿勢、足の接地','Motion paths, ghost poses and foot contact')} onClick={()=>pane.set('paths')}>{t('軌跡','Paths')}</Btn>}
      </>}
      <span className="spring"/>
      <CompareMenu s={s}/>
      <Menu className="viewer-monitor" icon="monitor" tip={t('出力モニターの表示方法','Output monitor')} items={[
        {label:t('小窓を表示','Show inset'),checked:showMonitor,disabled:!!s.projector||s.camera&&!s.dialogue&&(s.rig.finder==null||s.rig.finder===s.rig.out),run:()=>send('monitor')},
        {label:t('小窓のサイズを変更','Cycle inset size'),disabled:!showMonitor,run:()=>send('screen',{item:'size'})},'',...monitorItems(s)
      ]}><span>{s.projector?t('別窓','Window'):t('モニター','Monitor')}</span></Menu>
      <Btn className="viewer-fit" tip={t('枠外に余白を表示','Add margin outside frame')} icon="fit" active={s.prefs.overscan} onClick={()=>send('outside')}><span>{s.prefs.overscan?t('余白あり','Overscan'):t('フィット','Fit')}</span></Btn>
    </CommandStrip>
    <div className="stage" ref={surface}>
      {s.project.active!==0&&!s.dialogue&&s.library?.preview==null&&<div className="interaction" ref={pad} data-tool={tool}
        onPointerDown={e=>{
          if(e.button===0&&tool==='pointer')return
          e.preventDefault()
          drag.current={x:e.clientX,y:e.clientY,id:e.pointerId,middle:e.button===1||(e.button===0&&tool==='pan'),ctrl:commandKey(e)||(e.button===0&&tool==='zoom'),shift:e.shiftKey}
          e.currentTarget.setPointerCapture(e.pointerId)
        }}
        onPointerMove={e=>{
          const b=drag.current
          if(!b||b.id!==e.pointerId)return
          void orbit(e.clientX-b.x,e.clientY-b.y,b.middle,b.ctrl,b.shift)
          b.x=e.clientX;b.y=e.clientY
        }}
        onLostPointerCapture={()=>{if(drag.current){drag.current=null;void send('state')}}}
        onDoubleClick={()=>send('fit')}><Handles s={s} interactive={tool==='pointer'}/></div>}
      <div className={'gate '+(s.prefs.hideOutside?'mask':'')} style={{width:gh*ratio,height:gh}}><Reference s={s}/>{!s.dialogue&&<Guides guide={guide}/>}</div>
      {!s.dialogue&&<TitleOverlay w={gh*ratio} h={gh}/>}
      {s.project.active!==0&&!s.dialogue&&s.library?.preview==null&&<div className="view-tools floating">{objects.map(([k,label])=><Btn key={k} icon={k} tip={k==='pointer'?label:label+'\n'+motionHint} active={k===tool} onClick={()=>toolSet(k)}/>)}
        <Btn icon="focus" tip={t('モデル全体を表示','Frame model')} onClick={()=>send('fit')}/>
      </div>}
      <ToolsBar s={s} width={w} interactive={tool==='pointer'} pointer={()=>toolSet("pointer")}/>
      <div className="stage-info">
        <div className="stage-label">{s.project.active===0?t('シーケンス','Sequence'):s.library?.preview!=null?t('プリセット','Preset'):s.dialogue&&s.faceLens!==2?t('表情確認','Expression preview'):s.camera||s.dialogue?<LensName s={s}/>:<WorkLabel s={s}/>} <span>{s.size[0]} × {s.size[1]}</span>
          {s.displayStats&&!s.startScreen&&<Overlay s={s}/>}</div>
        {!s.camera&&!s.dialogue&&s.library?.preview==null&&s.object?.soloSelection&&s.actors[s.actor]&&
          <div className="model-solo floating"><Icon name="model"/><strong className="text" title={s.actors[s.actor].name}>{s.actors[s.actor].name}</strong>
            <span>{t('単独表示','Solo')}</span><Btn tip={t('単独表示を解除','Exit solo view')}
              onClick={()=>send('object',{actor:s.actor,command:{cmd:'soloSelection'}},s.tab)}>{t('解除','Exit')}</Btn>
          </div>}
      </div>
      {showMonitor&&<div className="output-monitor" style={{width:previewW,height:previewH,left:mx,top:my}}>
        <div className="strip" style={{width:barW,left:barX}} title={t('ドラッグで小窓を移動','Drag to move the monitor')}
          onPointerDown={e=>{
            if(e.button!==0||(e.target as Element).closest('button'))return
            moving.current={x:e.clientX,y:e.clientY,at:current};e.currentTarget.setPointerCapture(e.pointerId)
          }}
          onPointerMove={e=>{
            const drag=moving.current
            if(drag)setAnchor([clamp(drag.at[0]+(e.clientX-drag.x)/room[0],0,1),clamp(drag.at[1]+(e.clientY-drag.y)/room[1],0,1)])
          }}
          onPointerUp={()=>{
            if(!moving.current)return
            moving.current=null
            if(anchor)void send('screen',{item:'size',at:anchor}).then(()=>setAnchor(null))
          }}
          onPointerCancel={()=>{moving.current=null;setAnchor(null)}}>
          <button title={s.dialogue&&s.faceLens===2?t('顔の表示に戻る','Return to face view'):t('出力カメラを表示','Show output camera')}
            onClick={()=>s.dialogue?send('expression',{open:true,lens:s.faceLens===2?0:2}):send('camera',{output:true})}>
            {barW>=224&&t('出力　','Output ')}<LensName s={s} monitor/>
          </button>
          <span className="spring"/>
          <Btn icon="fit" size={14} tip={t('小窓のサイズを変更','Cycle inset size')} onClick={()=>send('screen',{item:'size'})}/>
          <Btn icon="pop" size={14} tip={t('別窓で表示','Open in a separate window')} onClick={()=>send('screen',{item:'window'})}/>
          <Btn icon="close" size={14} tip={t('小窓を閉じる','Close monitor')} onClick={()=>send('monitor')}/></div>
      </div>}
      {navigateView&&!s.camera&&<ViewAxes s={s} width={w} height={h} monitor={showMonitor?[mx+barX,my-25,barW,previewH+25]:null}/>}
      {(!s.preview.ready||s.preview.error)&&<div className="render-wait" role="status">
        {s.preview.error?<><strong>{s.preview.error}</strong><Btn tip={t('プレビューを再開','Retry preview')} onClick={()=>send('retryPreview')}>{t('再試行','Retry')}</Btn></>
          :!s.startScreen&&t('プレビューを準備中…','Preparing preview…')}
      </div>}
      {s.startScreen&&<div className="start">
        <Btn tip={t('PMX・PMDモデルを追加','Add a PMX or PMD model')} className="workflow-primary" icon="plus" onClick={()=>send('openModels')}>{t('モデルを追加…','Add model…')}</Btn>
        <Btn tip={t('M3WE・PMM作品を開く','Open an M3WE or PMM project')} icon="open" onClick={()=>send('openProjects')}>{t('作品を開く…','Open project…')}</Btn>
        <Btn tip={t('空のシーンで始める  Ctrl＋N','Start with an empty scene  Ctrl+N')} icon="new" onClick={()=>send('new')}>{t('空のシーン','Empty scene')}</Btn>
      </div>}
    </div>
    <Playback s={s}/>
  </section>
}
