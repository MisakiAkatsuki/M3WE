import {isMac} from './platform'
import {DisplayOptions,Overlay} from './Projector'
import {PreviewDialog,useDialogPreview} from './PreviewDialog'
import {Btn,Menu,Switch,NumberBox} from './widgets'
import {send,t,countLabel,pane} from './store'
import {physicsSection,usePreviewToggle} from './Physics'
import {enlarged} from './Dock'
import type {Workspace,Args} from './store'

type Filter='BaseLevel'|'Trilinear'|'Anisotropic'
type Api='auto'|'dx12'|'vulkan'|'software'
type Dxr={reflections:boolean,strength:number,target:'floor'|'stage'|'all',spread:number,samples:number}
export const looks=()=>[
  {look:'mmd',label:t('MMD標準','MMD standard'),hint:t('モデルのトゥーンの色と輪郭線を使います。','Uses the toon colors and outlines defined by the model.')},
  {look:'soft',label:t('ソフト','Soft'),hint:t('影の境目をぼかし、輪郭を淡くします。','Softens shadow edges and lightens outlines.')},
  {look:'realistic',label:t('リアル','Realistic'),hint:t('光の当たる角度に応じて明るさを変え、立体感を出します。','Shading follows the angle of the light to give surfaces more depth.')}]
export function LookSwitch({s,stacked=false,value=s.drawing.look,onChange}:{s:Workspace,stacked?:boolean,value?:string,onChange?:(look:string)=>void}){
  const label=t('描画スタイル','Style')
  const choices=<Switch options={looks().map(({look,label})=>[look,label])} value={value} change={onChange??(look=>send('look',{look}))}/>
  return stacked?<><b className="section-title">{t('描画スタイル','Rendering style')}</b>{choices}</>:
    <div className="strip"><span>{label}</span><span className="spring"/>{choices}</div>
}
export const shadowTypes=()=>[
  ['scene',t('シーン設定','Scene')],['off',t('影なし','No shadows')],['floor',t('接地影','Ground shadows')],
  ['soft',t('柔らかい影','Soft shadows')],['dxr',t('レイトレーシング','Ray tracing')]]
export const displayColors={srgb:'sRGB',displayP3:'Display P3',rec709:'Rec.709'} as const
export type QualityState={
  profile:keyof typeof displayColors,
  dxrAvailable:boolean,dxr:Dxr,
  device:Api,busy:boolean,toon:string|null,autoToon:boolean,
  deform:boolean,models:number,accelerated:number,
  memoryCap:number|null,
  support:{msaa:boolean,aniso:boolean,active:{msaa:boolean,filter:Filter}}|null
  springs:boolean,preparingSprings:boolean,gpuBake:boolean,springCount:number,springUpdates:number,springStatus:string,
  rays:boolean,rayModels:number,rayTriangles:number,
}
function update(kind:string,args:Args={}){return send('quality',{change:{kind,...args}})}
type QualityPage='quality'|'quality-style'|'quality-gpu'
export function isQualityPage(tool:string|null):tool is QualityPage{
  return tool==='quality'||tool==='quality-style'||tool==='quality-gpu'
}
function SolverLink(){
  const {commit}=useDialogPreview()
  return <Btn tip={t('物理パネルで計算のタイミングと固定範囲を設定','Set simulation timing and bake range in Physics')}
    onClick={()=>commit(()=>{pane.set(null);enlarged.set(null);physicsSection.set('options')})}>{t('適用して物理設定へ','Apply and open Physics')}</Btn>
}
export function Quality({s,page}:{s:Workspace,page:QualityPage}){
  const q=s.quality,p=s.preview,a=q.support?.active
  const {pending,toggle}=usePreviewToggle(s)
  const lock=q.busy||!p.ready||!q.support
  const dxr=q.dxr,shadow=s.shadows==='dxr',shades=shadowTypes()
  const rays=(changes:Partial<Dxr>)=>update('dxr',{style:{...dxr,...changes}})
  const devices:[Api,string][]=isMac?[['auto','Metal']]:[['auto',t('自動','Auto')],['dx12','DirectX 12'],['vulkan','Vulkan'],['software','CPU']]
  const filters:[Filter,string,string][]=[
    ['BaseLevel',t('なし','None'),t('原寸の画像を使います','Use original texture size')],
    ['Trilinear',t('標準','Trilinear'),t('遠くの模様のちらつきを抑えます。','Reduces shimmer in distant textures.')],
    ['Anisotropic',t('異方性 16×','Anisotropic 16×'),t('斜めから見た床などの模様を鮮明に表示します。','Keeps patterns sharp on surfaces viewed at an angle, such as floors.')]]
  const caps=[960,1440,1920,4096,0]
  const sections:[string,string][]=[
    ['quality',t('画質と表示','Display')],['quality-style',t('スタイルと影','Style and shadows')],['quality-gpu',t('GPU・物理','GPU and physics')]
  ]
  return <PreviewDialog tool="quality" s={s} title={t('プレビューの画質','Preview quality')} disabled={q.busy||!!pending}
    overlay={s.displayStats&&<Overlay s={s}/>} compare={page==='quality-style'}
    tabs={{prefix:'preview',options:sections,value:page,change:id=>pane.set(id)}}>
    <div className="quality-settings">
      {page==='quality'&&<>
        <section>
          <div className="strip"><b className="section-title">{t('プレビューの長辺（px）','Longest preview edge (px)')}</b>
            {!caps.includes(s.prefs.previewCap)&&<><span className="spring"/><span>{s.prefs.previewCap} px</span></>}</div>
          <div className="quality-choice">{caps.map(pixels=>
            <Btn key={pixels} active={s.prefs.previewCap===pixels} disabled={lock}
              tip={pixels===960?t('省電力プレビュー（長辺960 px）','Power saver (960 px)'):pixels?pixels+' px':t('表示欄と同じ解像度で描画','Render at native resolution')}
              onClick={()=>update('cap',{pixels})}>{pixels||t('等倍','Native')}</Btn>)}</div>
          <p>{q.memoryCap
            ?t(`空きメモリが少ないため、プレビューの長辺を最大${q.memoryCap} pxに制限しています。空きが増えると元の設定に戻ります。書き出しの画質は変わりません。`,
               `Low memory. Preview limited to ${q.memoryCap} px until memory recovers. Export quality is unchanged.`)
            :t('空きメモリが少なくなると、プレビューの解像度を下げます。書き出しの画質は変わりません。',
               'Preview resolution drops temporarily when memory is low. Export quality is unchanged.')}</p>
        </section>
        <section>
          <b className="section-title">{t('テクスチャの縮小補間','Texture filtering')}</b>
          <div className="quality-choice">{filters.map(([filter,label,tip])=><Btn key={filter} disabled={lock||(filter==='Anisotropic'&&!q.support?.aniso)}
            tip={tip} onClick={()=>update('filter',{filter})} active={a?.filter===filter}>{label}</Btn>)}</div>
          <label><input type="checkbox" checked={!!a?.msaa} disabled={lock||!q.support?.msaa}
            onChange={e=>update('msaa',{enable:e.target.checked})}/>{t('輪郭を滑らかに','Smooth edges')}　MSAA 4×</label>
        </section>
        <section>
          <b className="section-title">{t('色の確認','Preview color space')}</b>
          <div className="quality-choice">{Object.entries(displayColors).map(([profile,label])=>
            <Btn key={profile} tip={t(`${label}で表示を確認`, `Proof the display in ${label}`)} active={q.profile===profile} disabled={lock}
              onClick={()=>update('color',{profile})}>{label}</Btn>)}</div>
          <p>{t('編集画面と出力モニターで色の見え方を確認できます。書き出す映像やAfter Effectsに渡す映像の色は変わりません。','Preview the colors in the editor and output monitor. This setting does not affect exports or footage sent to After Effects.')}</p>
          {!isMac&&q.profile==='displayP3'&&<p>{t('この画面では、sRGBで表示できる範囲で色を再現します。','This display approximates colors within the sRGB gamut.')}</p>}
        </section>
        <DisplayOptions s={s}/>
      </>}
      {page==='quality-style'&&<>
        <section>
          <LookSwitch s={s} stacked/>
          <p>{t('作品に保存され、書き出しにも反映されます。','Saved with the project and used for export.')}</p>
        </section>
        <section>
          <div className="strip"><b className="section-title">{t('影と反射','Shadows and reflections')}</b>
            <span className="spring"/>{q.dxrAvailable&&<span>DXR 1.1</span>}</div>
          <div className="strip">{t('影の方式','Shadow mode')}<span className="spring"/>
            <Menu tip={t('影の方式','Shadow mode')} items={shades.map(([style,label])=>({
              label,checked:style===s.shadows,disabled:lock||style==='dxr'&&!q.dxrAvailable,run:()=>send('shadows',{style})}))}>
              {shades.find(([style])=>s.shadows===style)?.[1]}</Menu>
          </div>
          {shadow&&q.dxrAvailable&&<>
            <div className="strip">{t('影の縁','Edges')}<span className="spring"/>
              <Switch value={dxr.spread<=0?'hard':dxr.spread<.03?'normal':'soft'}
                options={[[ 'hard',t('くっきり','Hard')],['normal',t('標準','Medium')],['soft',t('柔らかめ','Soft')]]}
                change={v=>rays({spread:v==='hard'?0:v==='normal' ? 0.015 : 0.045})}/>
            </div>
            {dxr.spread>0&&<div className="strip">{t('出力時のサンプル数','Export samples')}<span className="spring"/>
              <Switch value={String(dxr.samples)} options={[['2','2'],['4','4'],['8','8'],['16','16']]}
                change={v=>rays({samples:Number(v)})}/></div>}
          </>}
          <label><input type="checkbox" checked={dxr.reflections} disabled={lock||!q.dxrAvailable&&!dxr.reflections}
            onChange={e=>rays({reflections:e.target.checked})}/>{t('反射','Reflections')}</label>
          {dxr.reflections&&q.dxrAvailable&&<>
            <div className="quality-choice">{(['floor','stage','all'] as const).map((target,i)=>
              <Btn key={target} disabled={lock} active={target===dxr.target}
                tip={[t('ステージの上向きの面','Upward-facing stage surfaces'),t('壁などを含むステージ全体','All stage surfaces, including walls'),t('モデルの表面も含む','Include model surfaces')][i]}
                onClick={()=>rays({target})}>
                {[t('床面','Floor'),t('ステージ全体','Stage'),t('すべての面','All surfaces')][i]}</Btn>)}</div>
            <div className="strip">{t('反射の強さ','Strength')}<span className="spring"/>
              <NumberBox label={t('反射の強さ','Strength')} v={Math.round(dxr.strength*100)} min={0} max={100} onSet={n=>rays({strength:n/100})}/>%
            </div>
            {dxr.target==='floor'&&<p>{t('床など、ステージの上を向いた面に反射が映ります。','Reflections appear on upward-facing surfaces such as the stage floor.')}</p>}
          </>}
          <p>{!q.support||q.busy?t('描画方式を確認中…','Checking renderer…'):q.dxrAvailable?t('作品に保存され、プレビューと書き出しに反映されます。','Saved in the project. Used for preview and export.'):
            isMac?t('Macでは通常の影を表示します。レイトレーシングを使うには、WindowsとDXR 1.1対応のGPUが必要です。','Mac previews use standard shadows. Ray tracing requires Windows and a GPU that supports DXR 1.1.'):
            shadow||dxr.reflections?t('現在は通常の影を表示しています。レイトレーシングを使うには、DXR 1.1対応のGPUで「DirectX 12」を選んでください。','The preview uses standard shadows. For ray tracing, select DirectX 12 on a GPU that supports DXR 1.1.'):
            t('レイトレーシングにはDirectX 12とDXR 1.1対応のGPUが必要です。','Ray tracing requires DirectX 12 and a DXR 1.1 GPU.')}</p>
          {!isMac&&!q.dxrAvailable&&q.device!=='dx12'&&<div className="strip">
            <Btn tip={t('GPUと描画方式の設定を開く','Open GPU and renderer settings')} onClick={()=>pane.set('quality-gpu')}>
              {t('描画方式の設定…','Renderer settings…')}</Btn>
          </div>}
        </section>
        <section>
          <div className="strip">
            <b className="section-title">{t('共通トゥーン','Shared toon textures')}</b>
            <span className="spring"/>
            <span>{q.autoToon?t('自動検出','Automatic'):q.toon?t('手動指定','Manual'):t('オフ','Off')}</span>
          </div>
          <div title={q.toon??''} className="text">{q.toon??(q.autoToon?t('共通トゥーンは未検出です','No shared toon textures found'):t('モデル固有の設定のみ','Model textures only'))}</div>
          <div className="strip">
            <Btn icon="open" disabled={lock} tip={t('toon01.bmp などのあるフォルダーを選択','Locate a folder containing toon01.bmp and related files')} onClick={()=>update('toon')}>{t('フォルダー…','Folder…')}</Btn>
            {q.autoToon
              ?<Btn tip={t('作品とモデルの場所から Data を探し直す','Search again near the project and models')} disabled={lock} onClick={()=>update('refresh')}>{t('再検出','Rescan')}</Btn>
              :<Btn tip={t('作品とモデルの場所から Data を探す','Find Data near the project and models')} disabled={lock} onClick={()=>update('autoToon')}>{t('自動検出','Auto-detect')}</Btn>}
            {!q.autoToon&&q.toon&&<Btn tip={t('指定したフォルダーから読み直す','Reload the selected folder')} disabled={lock} onClick={()=>update('refresh')}>{t('再読込','Reload')}</Btn>}
            <Btn tip={t('共通トゥーンを使わない','Turn off shared toon textures')} disabled={lock||(!q.autoToon&&!q.toon)} onClick={()=>update('clear')}>{t('オフ','Off')}</Btn>
          </div>
        </section>
      </>}
      {page==='quality-gpu'&&<>
        <section>
          <div className="strip"><b className="section-title">{t('描画方式','Renderer')}</b>
            <span className="spring"/><span>{q.busy&&!q.preparingSprings?t('変更中…','Updating…'):s.info?.backend==='Dx12'?'DirectX 12':s.info?.backend}</span></div>
          {!isMac&&<div className="quality-choice">{devices.map(([device,name])=><Btn key={device} disabled={q.busy}
            tip={device==='software'?t('CPUによる描画を試します','Use software rendering'):name} active={q.device===device}
            onClick={()=>update('device',{device})}>{name}</Btn>)}</div>}
          <p>{s.info?.gpu}</p>
          {!isMac&&<p>{t('選んだ描画方式が使えない場合は、利用できる方式に自動で切り替えます。','If the selected renderer is unavailable, M3WE switches to an available renderer.')}</p>}
        </section>
        <section>
          <label><input type="checkbox" checked={q.deform&&q.models>0} disabled={lock||!q.models}
            onChange={e=>update('deform',{enable:e.target.checked})}/>{t('GPUでモデルを変形','GPU deformation')}
            <span>{q.models>0?t('使用中','Active')+' '+q.accelerated+' / '+q.models:
              q.device==='software'?t('CPU描画中','Software rendering'):
              s.actors.length?t('対応モデルなし','No supported model'):t('モデルなし','No model')}</span></label>
          {q.deform&&q.models>q.accelerated&&<p>{t('この環境では接地影を使う一部のモデルをCPUで変形します。','This device uses CPU deformation for some ground shadow casters.')}</p>}
        </section>
        <section>
          <b className="section-title">{t('試験機能','Experiments')}</b>
          <label aria-busy={pending?.kind==='springs'}><input type="checkbox" checked={pending?.kind==='springs'?pending.enable:q.springs} disabled={lock||!!pending||!q.springs&&(!q.deform||!q.accelerated)}
            onChange={e=>void toggle('springs',e.target.checked)}/>{t('髪と衣装のGPU物理演算','GPU hair and clothing physics')}
            {pending?.kind==='springs'?<span>{t('切り替え中…','Switching…')}</span>:q.springs&&q.springStatus==='active'&&<span>{countLabel(q.springCount,'本','bone')}</span>}</label>
          <label aria-busy={pending?.kind==='rays'}><input type="checkbox" checked={pending?.kind==='rays'?pending.enable:q.rays} disabled={lock||!!pending||!q.rays&&(!q.deform||!q.accelerated)}
            onChange={e=>void toggle('rays',e.target.checked)}/>{t('モデル内の陰影','Model occlusion')}
            {pending?.kind==='rays'?<span>{t('切り替え中…','Switching…')}</span>:q.rays&&q.rayModels>0&&<span>{countLabel(q.rayModels,'体','model')}</span>}</label>
          {!q.deform||!q.accelerated
            ? <p>{!q.deform?t('「GPUでモデルを変形」をオンにすると使えます。','Enable GPU deformation to use these options.'):
              t('GPU変形に対応したモデルを開くと使えます。','Open a model that supports GPU deformation.')}</p>
            : <>
              {q.springs&&<p>{q.springStatus==='unsupported'?t('このシーンではGPU物理演算を利用できないため、CPUで計算します。','GPU physics is unavailable for this scene. M3WE uses the CPU instead.'):
                q.springStatus==='authored'?(s.forces.frozen?t('固定した範囲では保存済みの動きを使います。','Saved motion plays within the baked range.'):t('物理キーがあるため、CPUで物理演算を行います。','Physics keys are present, so this scene uses CPU physics.')):
                q.springStatus==='preparing'?t('GPUの準備中も、CPUで物理演算を行いながら再生できます。','You can play the scene with CPU physics while the GPU is getting ready.'):
                q.springStatus==='next'?t('今回はCPUで計算を続けます。次の再生からGPUに切り替わります。','M3WE uses CPU physics until you stop playback. GPU physics starts the next time you play.'):
                q.springStatus==='edit'?t('ポーズの編集中はCPUで物理演算を行います。','M3WE uses CPU physics while you edit poses.'):
                q.springStatus==='paused'?(s.physics==='Playback'?t('再生中にGPUで計算します。','GPU physics runs during playback.'):
                t('物理演算が無効です。物理パネルの「計算のタイミング」で有効にできます。','Physics is off. Choose when to run the simulation in the Physics panel.')):
                t('GPUで計算した動きを保存して書き出すには、物理パネルで使いたい範囲の動きを固定してください。','To save and export GPU motion, bake the range you want in the Physics panel.')}</p>}
              {q.springs&&!s.dialogue&&!s.library&&!s.shelf&&<div className="strip">
                <SolverLink/>
              </div>}
              {q.rays&&<p>{!q.rayModels?t('このシーンには「モデル内の陰影」に対応するモデルがありません。','None of the models in this scene support model occlusion.'):
                t('モデル内の陰影はプレビューにだけ反映されます。','Model occlusion applies to the preview only.')}</p>}
            </>}
        </section>
        {p.ms!=null&&<section>
          <div className="strip"><b className="section-title">{t('初回の描画まで','First draw')}</b>
            <span className="spring"/><span>{p.ms.toFixed(1)} ms</span></div>
          <p>{p.reused?t('前回の表示データを再利用','Reused the previous scene on the GPU'):t('表示データを準備して描画','Prepared the scene on the GPU')}</p>
        </section>}
      </>}
    </div>
  </PreviewDialog>
}
