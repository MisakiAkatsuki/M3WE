import {useEffect,useState} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {Btn} from './widgets'
import {Dialog} from './Panel'
import {pane,send,t} from './store'
import type {Workspace} from './store'

export function accessName(grant:Workspace['access']){
  return grant==='edit'?t('参照と編集','Read and edit'):grant==='read'?t('参照のみ','Read only'):t('停止中','Off')
}
export function useAccess(grant:Workspace['access'],panel:boolean){
  useEffect(()=>{
    if(grant!=='edit')return
    let last=false
    const pointers=new Set<number>()
    function update(){
      const el=document.activeElement
      const busy=panel||pointers.size>0||!!document.querySelector('.popup,dialog[open]')||
        !!el?.matches('input,textarea,select,[contenteditable=true]')
      if(last!==busy){last=busy;void invoke('editing',{busy})}
    }
    const down=(e:PointerEvent)=>{pointers.add(e.pointerId);update()}
    const up=(e:PointerEvent)=>{pointers.delete(e.pointerId);queueMicrotask(update)}
    const blur=()=>{pointers.clear();update()}
    const change=()=>queueMicrotask(update)
    // User editing takes precedence, including detached panels and IME input.
    addEventListener('focusin',update,true);addEventListener('focusout',change,true)
    addEventListener('pointerdown',down,true);addEventListener('pointerup',up,true)
    addEventListener('pointercancel',up,true);addEventListener('blur',blur)
    addEventListener('keyup',change)
    update()
    return ()=>{
      removeEventListener('focusin',update,true);removeEventListener('focusout',change,true)
      removeEventListener('pointerdown',down,true);removeEventListener('pointerup',up,true)
      removeEventListener('pointercancel',up,true);removeEventListener('blur',blur)
      removeEventListener('keyup',change)
      if(last)void invoke('editing',{busy:false})
    }
  },[grant,panel])
}

export function AccessPanel({s}:{s:Workspace}){
  const [choice,select]=useState<'read'|'edit'>(s.access==='read'?'edit':'read')
  const [busy,wait]=useState(false)
  const [command,setCommand]=useState('')
  useEffect(()=>{void invoke<string>('mcp_command').then(setCommand)},[])
  async function change(grant:Workspace['access']){
    if(busy)return
    wait(true)
    if(await send('access',{grant,confirmed:grant!=='off'})){
      if(grant==='off')select('read')
      pane.set(null)
    }
    wait(false)
  }
  return <Dialog title={t('AI連携（MCP）','AI connection (MCP)')} width={382}>
    <div className="strip">
      <b>{accessName(s.access)}</b><span className="spring"/>
      {s.access!=='off'&&<button disabled={busy} onClick={()=>change('off')}>{t('接続を停止','Stop access')}</button>}
    </div>
    <p>{t('このユーザーと同じ権限で動く、同じパソコン上のアプリが、開いているすべての作品にアクセスできます。M3WEを終了すると接続は解除されます。','Apps on this computer running under your account with the same privileges can access all open projects. Access ends when you quit M3WE.')}</p>
    <section>
      <label><input type="radio" name="access" checked={choice==='read'} onChange={()=>select('read')}/><strong>{accessName('read')}</strong></label>
      <p>{t('接続したアプリは、作品名、トラック、キー、セリフ、読み込み済みのプリセット一覧、プレビュー画像を取得できます。','Connected apps can read project names, tracks, keys, dialogue, loaded preset names and previews.')}</p>
      <label><input type="radio" name="access" checked={choice==='edit'} onChange={()=>select('edit')}/><strong>{accessName('edit')}</strong></label>
      <p>{t('参照に加え、タブの切り替えや再生、シーン、動き、表情、カメラ、ライト、物理演算の編集を許可します。取り消せるのはこの接続で行った編集だけです。接続したアプリから作品を保存することはできません。','Connected apps can also switch tabs, control playback, and edit scenes, motion, expressions, cameras, lights and physics. They can undo only edits made during this grant. They cannot save projects.')}</p>
    </section>
    <section>
      <strong>{t('接続コマンド','Client command')}</strong>
      <code style={{userSelect:'text',display:'block',whiteSpace:'pre-wrap',overflowWrap:'anywhere'}}>{command}</code>
      <p>{t('接続先のアプリによっては、取得した内容を外部サービスへ送る場合があります。信頼できるアプリだけを使用してください。','A client may send project data to an external service. Only use clients you trust.')}</p>
      <div className="strip">
        <span className="spring"/><button onClick={()=>pane.set(null)}>{t('閉じる','Close')}</button>
        <Btn tip={accessName(choice)} className="prominent" disabled={busy||s.access===choice} onClick={()=>change(choice)}>
          {choice==='edit'?t('参照と編集を許可','Allow read and edit'):t('参照のみ許可','Allow read only')}
        </Btn>
      </div>
    </section>
  </Dialog>
}
