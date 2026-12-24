import {useState} from 'react'
import {Panel} from './Panel'
import {t,send} from './store'
import type {Layer,Workspace,Args} from './store'
import {Btn,NumberBox,Menu,Switch} from './widgets'

function change(kind:string,payload:Args={}){return send('background',{command:{kind,...payload}})}
export function Backdrop({s}:{s:Workspace}){
  const [unit,choose]=useState('px')
  const b=s.backdrop
  const percent=unit==='%'
  const color='#'+b.color.map(n=>n.toString(16).padStart(2,'0')).join('')
  function layer(l:Layer|null,still:boolean){
    const patch=(p:Args)=>change('place',{...l,still,offset:b.offset,...p})
    const title=still?t('追加画像','Overlay image'):t('画像・動画','Image or video')
    return <section>
      <div className="strip">
        <b className="section-title">{title}</b><span className="spring"/>
        <Btn icon="open" tip={t('ファイルを選択','Choose file')} onClick={()=>change('open',{still})}>{l?t('差し替え…','Replace…'):t('開く…','Open…')}</Btn>
        {l&&<Btn icon="delete" tip={t('取り外す','Remove')} onClick={()=>change('clear',{still})}/>}
      </div>
      {l&&<>
        <label title={l.name}><input type="checkbox" checked={l.visible} onChange={()=>patch({visible:!l.visible})}/><span className="text">{l.name}</span></label>
        <div className="pair">
          {([['X','x'],['Y','y'],[t('倍率 %','Scale %'),'scale'],[t('不透明度 %','Opacity %'),'opacity']] as const).map(([title,k])=>{
            const position=k==='x'||k==='y'
            const ratio=position?(percent?100/b.basis[Number(k==='y')]:1):100
            const field=position?title+' '+unit:title
            return <label key={k}>{field}<NumberBox label={field} v={l[k]*ratio} precision={position?percent?2:0:1}
              min={position?percent?-1000:-1e6:k==='scale'?1:0} max={position?percent?1000:1e6:k==='opacity'?100:1e4}
              onSet={n=>patch({[k]:position?Math.round(n/ratio):n/ratio})}/></label>
          })}
        </div>
        <div className="strip">
          <Switch value={l.cover?'fill':'fit'} options={[[ 'fit',t('全体表示','Fit')],['fill',t('枠いっぱい','Fill')]]} change={v=>patch({cover:v==='fill'})}/>
          <label><input type="checkbox" checked={l.flip} onChange={()=>patch({flip:!l.flip})}/>{t('左右反転','Flip')}</label>
          <span className="spring"/>
          <Btn icon="undo" disabled={!l.x&&!l.y&&l.scale===1} tip={t('位置と倍率を初期化','Reset position and scale')}
            onClick={()=>change('reset',{still})}/>
        </div>
        {l.movie&&<div className="strip"><label>{t('開始','Start')}<NumberBox label={t('動画の開始','Movie start')} min={-1e6} max={1e6} v={b.offset} onSet={offset=>patch({offset})}/> F</label>
          <span className="spring"/>
          <Btn tip={t('現在のフレームから動画を開始','Start video at the playhead')} onClick={()=>change('startHere')}>{t('現在位置','Here')}</Btn>
          <Btn tip={t('0 Fから動画を開始','Start video at frame 0')} disabled={!b.offset} onClick={()=>patch({offset:0})}>0 F</Btn>
          <Btn tip={t('動画の開始位置に移動','Go to video start')} disabled={b.offset<0||b.offset>s.end} onClick={()=>change('goToStart')}>{t('開始へ','Go to start')}</Btn>
        </div>}
      </>}
    </section>
  }
  const options=[t('なし','None'),t('カメラ','Camera'),t('カメラの複製','Duplicate view'),t('背景動画','Movie')]
  return <Panel title={t('背景','Background')} width={360}>
    <div className="strip">
      <label><input type="checkbox" checked={b.active} onChange={()=>change('toggle')}/>{t('背景を表示','Show background')}</label>
      <span className="spring"/>
      <label>{t('背景色','Color')}<input type="color" value={color} onChange={e=>change('color',{rgb:e.target.value.slice(1).match(/../g)!.map(v=>parseInt(v,16))})}/></label>
    </div>
    {(b.primary||b.still)&&<div className="strip">
      <span>{t('位置の単位','Position units')}</span>
      <Switch value={unit} options={[['px','px'],['%','%']]} change={choose}/>
      <span className="spring"/><span className="faint" title={t('位置の基準サイズ','Reference size')}>{b.basis.join(' × ')} px</span>
    </div>}
    {layer(b.primary,false)}
    {layer(b.still,true)}
    {b.primary&&b.still&&<label><input type="checkbox" checked={b.top} onChange={()=>change('order')}/>{t('追加画像を手前に表示','Overlay image in front')}</label>}
    <section><div className="strip"><span>{t('ステージのスクリーン','Stage screen')}</span><span className="spring"/>
      <Menu tip={t('映像ソース','Screen source')} items={options.map((label,mode)=>({label,checked:mode===b.screen,run:()=>change('screen',{mode})}))}>{options[b.screen]}</Menu>
    </div></section>
  </Panel>
}
