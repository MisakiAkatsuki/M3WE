import {useEffect,useState} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {Btn} from './widgets'
import {Panel} from './Panel'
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
  async function change(grant:Workspace['access']){
    if(busy)return
    wait(true)
    if(await send('access',{grant,confirmed:grant!=='off'})){
      if(grant==='off')select('read')
      pane.set(null)
    }
    wait(false)
  }
  return <Panel title={t('AI連携（MCP）','AI connection (MCP)')} width={382}>
    <div className="strip">
      <b>{accessName(s.access)}</b><span className="spring"/>
      {s.access!=='off'&&<button disabled={busy} onClick={()=>change('off')}>{t('接続を停止','Stop access')}</button>}
    </div>
    <p>{t('同じWindowsユーザー・同じ権限で動くローカルアプリから、開いている全作品に接続できます。次回起動時は停止状態に戻ります。','Local apps running as this Windows user at the same privilege level may connect to all open projects. Access turns off on exit.')}</p>
    <section>
      <label><input type="radio" name="access" checked={choice==='read'} onChange={()=>select('read')}/><strong>{accessName('read')}</strong></label>
      <p>{t('作品名、トラック、キー、マーカー、現在のプレビュー画像を取得できます。','Read project names, tracks, keys, markers and the current preview image.')}</p>
      <label><input type="radio" name="access" checked={choice==='edit'} onChange={()=>select('edit')}/><strong>{accessName('edit')}</strong></label>
      <p>{t('参照に加え、タブの切替、再生、キーやマーカーの変更、元に戻す操作を許可します。ファイルの保存はできません。','Also allow tab switching, playback, editing keys or markers and undo. Clients cannot save files.')}</p>
    </section>
    <section>
      <strong>{t('接続コマンド','Client command')}</strong>
      <code style={{userSelect:'text'}}>M3WE.exe --mcp</code>
      <p>{t('接続先のアプリによっては、取得した内容を外部サービスへ送る場合があります。信頼できるアプリだけを使用してください。','A client may send project data to an external service. Only use clients you trust.')}</p>
      <div className="strip">
        <span className="spring"/><button onClick={()=>pane.set(null)}>{t('閉じる','Close')}</button>
        <Btn tip={accessName(choice)} className="prominent" disabled={busy||s.access===choice} onClick={()=>change(choice)}>
          {choice==='edit'?t('参照と編集を許可','Allow read and edit'):t('参照のみ許可','Allow read only')}
        </Btn>
      </div>
    </section>
  </Panel>
}
