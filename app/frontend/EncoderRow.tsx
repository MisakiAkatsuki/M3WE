import {useCallback,useEffect,useRef,useState} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {t} from './store'
import {Btn} from './widgets'

export type EncoderSupport={
  source:'manual'|'env'|'path',path:string|null,
  state:'ready'|'missing'|'invalid'|'unsupported'|'timeout'|'failed',
  prores4444:boolean,prores422hq:boolean
}

export function useEncoder(format:string,english:boolean,enabled:boolean){
  const visible=enabled&&navigator.userAgent.includes('Windows')&&format.startsWith('prores')
  const [info,setInfo]=useState<EncoderSupport>()
  const [problem,warn]=useState('')
  const [running,run]=useState(false)
  const counter=useRef(0)
  const check=useCallback(async(action:'check'|'refresh'|'choose'|'auto')=>{
    const id=++counter.current
    run(true);warn('')
    try{
      const data=await invoke<EncoderSupport>('video_encoder',{action,english})
      if(id===counter.current)setInfo(data)
    }catch(e){if(id===counter.current)warn(String(e))}
    finally{if(id===counter.current)run(false)}
  },[english])
  useEffect(()=>{
    if(!visible)return
    void check('check')
    return ()=>{counter.current++}
  },[check,visible])
  const issue=!visible?'':problem?problem:running||!info?t('FFmpegを確認しています…','Checking FFmpeg…'):
    info.state==='missing'||info.state==='invalid'?t('FFmpegが見つかりません。ffmpeg.exeを選択してください。','FFmpeg not found. Choose ffmpeg.exe.'):
    info.state==='timeout'?t('FFmpegが応答しません。実行ファイルを確認してください。','FFmpeg did not respond. Check the executable.'):
    info.state==='failed'?t('FFmpegを起動できませんでした。','Unable to start FFmpeg.'):
    (format==='prores4444'?info.prores4444:info.prores422hq)?'':
      t('この形式に対応するFFmpegを選択してください。','Choose an FFmpeg build that supports this format.')
  return {visible,running,issue,info,check}
}

export function EncoderRow({info,check,running,issue}:ReturnType<typeof useEncoder>){
  const manual=info?.source==='manual'
  const source=manual?t('指定したファイル','Selected file'):info?.source==='env'?'M3WE_FFMPEG':'PATH'
  const profiles=[info?.prores4444&&'4444',info?.prores422hq&&'422 HQ'].filter(Boolean).join(' / ')
  const status=running?t('確認中…','Checking…'):profiles?profiles:info?.state==='unsupported'?t('非対応','Unsupported'):t('要確認','Check setup')
  return <div className="render-row"><span>FFmpeg</span><div className="strip">
    <span role="status" className="text" title={[source,info?.path,issue].filter(Boolean).join('\n')}>{status}</span>
    <Btn disabled={running} tip={t('ffmpeg.exeを選択','Choose ffmpeg.exe')} onClick={()=>check('choose')}>{t('選択…','Choose…')}</Btn>
    <Btn disabled={running} tip={t('ProResの対応形式を再確認','Check ProRes support again')} onClick={()=>check('refresh')}>{t('再確認','Recheck')}</Btn>
    {manual&&<Btn disabled={running} tip={t('指定を解除して自動検出に戻す','Clear selection and detect automatically')} onClick={()=>check('auto')}>{t('自動','Auto')}</Btn>}
  </div></div>
}
