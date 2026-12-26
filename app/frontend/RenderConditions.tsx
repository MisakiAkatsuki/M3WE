import {t,type SampleDevice,type Workspace} from './store'
import {displayColors,looks} from './Quality'
import './render-conditions.css'

type Inputs={
  s:Workspace,sample?:SampleDevice[],exact:boolean,width:number,height:number,
  start:number,end:number,scale:number,look?:string,composite:boolean
}

const apiName=(api:string)=>api==='Dx12'?'DirectX 12':api

export function RenderConditions({s,sample,exact,width,height,start,end,scale,look,composite}:Inputs){
  const q=s.quality,scene=s.project.active!==0,active=q.support?.active
  const entries:[string,string][]=[]
  const add=(name:string,detail:string)=>entries.push([name,detail])
  const hardware=sample?.filter(d=>s.info&&(d.gpu!==s.info.gpu||d.backend!==s.info.backend))
  if(hardware?.length&&s.info){
    const label=({backend,gpu}:{backend:string,gpu:string})=>apiName(backend)+' · '+gpu
    add(t('描画方式','Renderer'),label(s.info)+' → '+[...new Set(hardware.map(label))].join(', '))
  }
  const baked=s.forces.frozen
  if(scene&&q.springs&&q.deform&&q.accelerated>0&&!s.forces.physicsKeys&&
      q.springStatus!=='unsupported'&&(!baked||start<baked[0]||end>baked[1])){
    add(t('髪と衣装の物理演算','Hair and clothing'),
      t('GPUで計算した動きを使うには、物理パネルで出力範囲の動きを固定してください。',
        'To export the GPU simulation, bake the output range in Physics.'))
  }
  if(scene&&q.rays&&q.rayModels>0)add(t('モデル内の陰影','Model occlusion'),
    t('編集画面にだけ表示されます。','Visible only in the editor.'))
  if(q.profile!=='srgb')add(t('色の確認','Display proof'),
    t(displayColors[q.profile]+'の表示補正は出力に含まれません。',displayColors[q.profile]+' proofing is for display only.'))
  if(scene&&look&&look!==s.drawing.look){
    const style=(name:string)=>looks().find(v=>v.look===name)?.label??name
    add(t('描画スタイル','Style'),style(s.drawing.look)+' → '+style(look))
  }
  if(!composite&&s.compositing.layers.some(l=>l.enabled))add(t('コンポジット','Composite'),
    t('書き出しでは無効です。','Disabled for export.'))
  if(q.memoryCap&&q.memoryCap<Math.max(width,height))add(t('解像度','Resolution'),
    t('編集中は長辺を最大'+q.memoryCap+' pxに制限しています。出力は'+width+' × '+height+' pxです。',
      'The editor limits the long edge to '+q.memoryCap+' px. Export is '+width+' × '+height+' px.'))
  if(scene&&s.actors.length&&sample?.length){
    if(q.deform&&q.accelerated>0)add(t('モデルの変形','Deformation'),
      t('編集中はGPUを使用し、書き出し時はCPUで計算します。','The editor uses GPU deformation. Export uses the CPU.'))
    if(active&&sample.some(d=>(d.samples>1)!==active.msaa))add(t('輪郭の補間','Edge smoothing'),
      (active.msaa?'MSAA 4×':t('なし','Off'))+' → '+(sample[0].samples>1?'MSAA '+sample[0].samples+'×':t('なし','Off')))
    if(active&&sample.some(d=>d.mipmaps!==(active.filter!=='BaseLevel')))add(t('テクスチャ','Texture filtering'),
      sample[0].mipmaps?t('書き出し時だけミップマップを使用します。','Only export uses mipmaps.'):
        t('編集画面と同じ縮小補間を使うには、ミップマップをオンにしてください。','Enable mipmaps for filtered textures in the export.'))
  }
  if(scale>1)add(t('輪郭補正','Supersampling'),
    t('書き出し時は縦横'+scale+'倍で描画して縮小します。','Export renders at '+scale+'× in each dimension before reducing the image.'))
  if(!entries.length)return null
  return <details className="render-conditions">
    <summary>{t('編集画面と出力の違い','Preview and export differences')} ({entries.length})</summary>
    <dl>{entries.map(([label,note])=><div key={label}><dt>{label}</dt><dd>{note}</dd></div>)}</dl>
    <p>{exact&&sample?t('出力画質で表示しています。','Showing the full-quality sample.'):
      t('「出力画質で確認」で書き出す前に仕上がりを確認できます。','Choose Full quality to check a frame before exporting.')}</p>
  </details>
}
