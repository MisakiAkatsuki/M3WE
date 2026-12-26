import {useEffect,useState} from 'react'
import {getVersion} from '@tauri-apps/api/app'
import {invoke} from '@tauri-apps/api/core'
import {Dialog} from './Panel'
import {versionLabel} from './Updates'
import {displayColors} from './Quality'
import {pane,t,type Workspace} from './store'
import './system-info.css'

type SystemReport={
  adapter:{name:string,driver:string|null,backend:string}|null
  os:string|null,webview:string|null,h264:boolean|null,aac:boolean|null
}
type VideoReport={state:string,source:string,prores4444:boolean,prores422hq:boolean}
type Section={name:string,rows:[string,string][]}

function ffmpegSource(video:VideoReport|null,unknown:string){
  if(!video)return unknown
  if(video.state==='missing')return t('見つかりません','Not found')
  if(video.state==='invalid')return t('指定先を確認してください','Check the selected file')
  if(video.state==='timeout')return t('応答がありません','Timed out')
  if(video.state==='failed')return t('起動できません','Could not start')
  if(video.source==='manual')return t('手動で指定','Selected file')
  return video.source==='env'?'M3WE_FFMPEG':'PATH'
}

export function SystemInfo({s}:{s:Workspace}){
  const [result,show]=useState<{version:string,system:SystemReport,video:VideoReport|null}>()
  const [request,refresh]=useState(0),[error,failed]=useState(false)
  const [message,notify]=useState('')
  // Opening Help during startup can precede the first DirectX frame.
  // Refresh the initial snapshot when the viewport publishes its adapter.
  useEffect(()=>{
    let live=true
    show(undefined);failed(false);notify('')
    void Promise.all([
      getVersion(),
      invoke<SystemReport>('perform',{tab:s.tab,action:{op:'environment'},basis:null}),
      invoke<VideoReport>('video_encoder',{action:request?'refresh':'check',english:s.english}).catch(()=>null)
    ]).then(([version,system,video])=>{
      if(live)show({version:versionLabel(version,true),system,video})
    }).catch(()=>{if(live)failed(true)})
    return ()=>{live=false}
  },[request,s.tab,s.english,s.info?.gpu,s.info?.backend])
  const unknown=t('未確認','Not checked')
  const found=(v:boolean|null)=>v==null?unknown:v?t('検出','Detected'):t('未検出','Not detected')
  const sections:Section[]=[]
  if(result){
    const {version,system,video}=result
    const gpu=system.adapter
    const prores=(ok:boolean|undefined)=>!video||!['ready','unsupported'].includes(video.state)
      ?unknown:ok?t('出力テスト成功','Test passed'):t('出力テスト失敗','Test failed')
    sections.push(
      {name:t('システム','System'),rows:[
        ['M3WE',version],['OS',system.os||unknown],['WebView2',system.webview||unknown]
      ]},
      {name:t('プレビュー','Preview'),rows:[
        ['GPU',gpu?.name||unknown],
        [t('ドライバー','Driver'),gpu?.driver||unknown],
        [t('描画API','Graphics API'),gpu?.backend==='Dx12'?'DirectX 12':gpu?.backend||unknown],
        [t('色の確認','Display simulation'),displayColors[s.quality.profile]],
        ['DXR 1.1',!gpu?unknown:s.quality.dxrAvailable?t('使用可能','Available'):t('現在の設定では使用不可','Unavailable with current settings')]
      ]},
      {name:t('動画の書き出し','Video export'),rows:[
        ['MP4 · H.264',found(system.h264)],['MP4 · AAC',found(system.aac)],
        ['FFmpeg',ffmpegSource(video,unknown)],
        ['ProRes 4444',prores(video?.prores4444)],['ProRes 422 HQ',prores(video?.prores422hq)]
      ]}
    )
  }
  const copy=async()=>{
    // Only visible fields belong in the report. Exclude file and directory paths.
    const text=sections.map(section=>section.name+'\n'+section.rows.map(([label,value])=>label+'\t'+value).join('\n')).join('\n\n')
    try{await navigator.clipboard.writeText(text);notify(t('コピーしました','Copied'))}
    catch{notify(t('コピーできませんでした','Could not copy'))}
  }
  return <Dialog title={t('動作環境の確認','System information')} width={480} className="system-info" footer={<>
    <button disabled={!result&&!error} onClick={()=>refresh(n=>n+1)}>{t('再確認','Check again')}</button>
    <button disabled={!result} onClick={()=>void copy()}>{t('結果をコピー','Copy results')}</button>
    <span className="spring"/>
    <button className="prominent" data-dialog-default onClick={()=>pane.set(null)}>{t('閉じる','Close')}</button>
  </>}>
    {error?<p role="alert">{t('動作環境を確認できませんでした。もう一度お試しください。','Could not read system information. Try again.')}</p>
      :!result?<p role="status">{t('描画設定と動画の出力環境を確認しています…','Checking graphics and video export support…')}</p>
      :<>
        {sections.map(section=><section key={section.name}><strong>{section.name}</strong>
          <dl>{section.rows.map(([label,value])=><div key={label}><dt>{label}</dt><dd>{value}</dd></div>)}</dl>
        </section>)}
        <p role="status">{message||t('コピーする内容に作品名やファイルの場所は含まれません。','The copied results exclude project names and file paths.')}</p>
      </>}
  </Dialog>
}
