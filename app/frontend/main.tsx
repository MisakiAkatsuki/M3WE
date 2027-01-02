import {composing,editingText} from './typing'
import {showWave} from './AudioTrack'
import {PoseShelf} from './PoseShelf'
import {initOutput,monitorItems} from './Projector'
import {VmdExport} from './VmdExport'
import {ColorInspector} from './ColorInspector'
import {PendingKeys} from './PendingKeys'
import {createRoot} from 'react-dom/client'
import {createPortal} from 'react-dom'
import {toolDialog} from './Panel'
import {MorphGallery} from './MorphGallery'
import {usePlatformMenu} from './platformMenu'
import {Guide,openHelp} from './Guide'
import {LinkDiagnostics} from './LinkDiagnostics'
import {SystemInfo} from './SystemInfo'
import {UpdatePanel,UpdateStatus,openUpdates,updatesSupported} from './Updates'
import {chord,navigationEntries,keysFor} from './navigation'
import {isMac,shortcutName,shortcutSearch} from './platform'
import {AdjustPanel,adjustItems} from './Adjust'
import {PathsPanel} from './Paths'
import {Batch} from './Batch'
import {CollectAssets} from './CollectAssets'
import {AccessPanel,accessName,useAccess} from './Access'
import {SaveDecision} from './SaveDecision'
import {Recovery} from './Recovery'
import {useState,useEffect,useLayoutEffect,useRef,useMemo} from 'react'
import {TrackpadPanel,trackpadItem} from './TrackpadPanel'
import {Preferences} from './Preferences'
import {Panels,Detached,LayoutMenu,LayoutList,detached,enlarged,zoomPanel} from './Dock'
import {equal,panelLabel,selectedMode,audition,doc,scratch,alertMsg,textCopy,navigate,send,boot,t,device,clock,clamp,pane,previewLabel,previewRates,fxDisabled,openFxEditor} from './store'
import type {Workspace} from './store'
import {Icon,Btn,CommandStrip,Menu,divider} from './widgets'
import {endAtCursor} from './SceneEnd'
import type {MenuItem,Entry} from './widgets'
import {Stage} from './Stage'
import {CompositeWorkspace,CompositeToggle,toggleComposite} from './Composite'
import {useComparison,compareItems} from './Compare'
import {BakeStatus} from './Attachment'
import {Assign,ReviewModel,Notes} from './Management'
import {Pmd} from './Pmd'
import {fileEntries} from './FileEntries'
import {Scene,Inspector} from './Scene'
import {ProjectNav,ProjectPanel,SequenceInspector,sceneActions,cutActions} from './Sequence'
import {cameraItems,lightItems} from './Rig'
import {sound} from './AudioTrack'
import {modelMenu,assignMotion,addAssetItems,importMotion} from './Objects'
import {ModelAdd} from './ModelAdd'
import {physicsSection,sections} from './Physics'
import {Timeline} from './Timeline'
import {TimePanel,keyCommands,rangeItems,playItems,openTime,addMarker} from './TimeTools'
import {DialogueList,singingImport,voicevoxImport} from './Dialogue'
import {Library,catalog} from './Library'
import {MouthPanel} from './MouthPanel'
import {Backdrop,WorkBackdrop,openWorkBackground} from './Backdrop'
import {Quality,looks,displayColors,isQualityPage} from './Quality'
import {GroundPanel} from './Ground'
import {Output,RenderStatus,openOutput} from './Output'
import {FxEditor} from './FxEditor'
import {Motion,Staged,transfer} from './Motion'
import type {Mode} from './Timeline'
import {MediaProvider} from './Media'
import {MediaProperties} from './MediaProperties'
import './studio.css'
import './desk.css'
import './dock.css'

function Notice(){
  const msg=alertMsg.use(),dialog=toolDialog.use()
  useEffect(()=>{
    if(!msg||!msg.startsWith('PMM 0001'))return
    const id=setTimeout(()=>{if(alertMsg.get()===msg)alertMsg.set('')},3600)
    return ()=>clearTimeout(id)
  },[msg])
  if(!msg)return null
  const notice=<aside className="notice" role="alert"><div>{msg}</div>
    <Btn icon="close" tip={t('閉じる','Dismiss')} onClick={()=>alertMsg.set('')}/></aside>
  return dialog?createPortal(notice,dialog):notice
}
function statusMenus(s:Workspace,change:(m:Mode)=>void,timelineLarge:boolean,mode:Mode):[string,MenuItem[]][]{
  const assembling=s.project.active===0
  // Preserve the native menu order and access keys when switching workspaces.
  const sceneOnly=(items:MenuItem[]):MenuItem[]=>assembling?[]:items
  const preview=audition.get()
  const set=(theme:number,language=s.prefs.language)=>send('appearance',{theme,language})
  const model=[
    ...[t('OSの配色','System colors'),t('ダーク','Dark'),t('ライト','Light')].map((label,theme)=>({label,checked:s.prefs.theme===theme,run:()=>set(theme)})),
    t('言語','Language'),
    ...(['system','japanese','english'] as const).map((lang,i)=>({label:[t('OSの言語','System language'),'日本語','English'][i],checked:s.prefs.language===lang,run:()=>set(s.prefs.theme,lang)}))
  ]
  const renderCommand:Entry={label:t('レンダリング…','Render…'),keywords:'動画 レンダリング 書き出し MP4 MOV AVI ProRes render export movie video',icon:'movie',shortcut:'Ctrl+M',run:()=>openOutput('movie')}
  const fx:Entry={label:t('MMEエフェクト…','MME effects…'),keywords:'MME FX シェーダー shader',disabled:fxDisabled(s),run:()=>openFxEditor()}
  const modes=['Always','Playback','Trace','Off']
  const editing=mode==='list'||mode==='graph'
  const morphsDisabled=!!s.dialogue||s.compositeOpen||!!s.actors[s.actor]?.accessory||!s.actors[s.actor]?.morphs
  const allMorphs=(change:'record'|'reset'|'restore')=>send('allMorphs',{actor:s.actor,change},s.tab)
  const event=s.events.active
  const row=event!=null?s.events.rows.find(r=>equal(r.target,event)):undefined
  const transferReady=!s.motion&&!s.dialogue&&!!s.actors[s.actor]&&!s.actors[s.actor].accessory&&s.actors.some(a=>a.index!==s.actor&&!a.accessory)
  const hasModelKeys=editing&&s.events.count>0&&(
    s.rows.some(r=>r.selected.length&&typeof r.target==='object'&&
      (('Bone'in r.target&&r.target.Bone[0]===s.actor)||('Face'in r.target&&r.target.Face[0]===s.actor)))||
    s.events.rows.some(r=>r.selected.length&&typeof r.target==='object'&&r.target.Switch===s.actor))
  const assets=sceneOnly(addAssetItems())
  const motion:Entry=importMotion(assembling)
  const pose:Entry={label:t('ポーズを読み込む（VPD）…','Import pose (VPD)…'),keywords:'ポーズ 読み込み pose import',disabled:assembling,run:()=>send('pickMotion',{kind:'pose'})}
  const score=singingImport()
  const voicevox=voicevoxImport(s)
  const audio:Entry={label:s.audio.name&&!s.audio.assembled?t('音声を差し替え…','Replace audio…'):t('音声を読み込む…','Open audio…'),
    keywords:'WAV WAVE MP3 FLAC 音声 音楽 読み込み import audio sound',disabled:s.audio.loading,run:()=>sound('open')}
  const key=keyCommands(s),play=playItems(s)
  const shortcuts:Entry={label:t('キー設定とショートカット…','Keyboard shortcuts…'),
    keywords:'MMD キー設定 ショートカット キー割り当て key bindings shortcuts hotkeys',shortcut:'F2',run:()=>pane.set('help-shortcuts')}
  const showMorphs=async()=>{
    enlarged.set(null)
    if(s.display.index)await send('displayFrame',{index:0,actor:s.actor,select:false},s.tab)
    if(doc.get()?.tab===s.tab)navigate('morphs')
  }
  return [
    [t('ファイル','File'),[
      {label:t('新規プロジェクト','New project'),icon:'new',shortcut:'Ctrl+N',run:()=>send('new')},
      {label:t('開く…','Open…'),icon:'open',shortcut:'Ctrl+O',run:()=>send('open')},
      '',
      {label:t('保存','Save'),icon:'save',shortcut:'Ctrl+S',run:()=>send('save')},
      {label:t('名前を付けて保存…','Save as…'),shortcut:'Ctrl+Shift+S',run:()=>send('save',{copy:true})},
      {label:t('すべて保存','Save all'),shortcut:'Ctrl+Alt+S',run:()=>send('saveAll')},
      {label:t('素材をまとめて複製…','Collect project files…'),keywords:'素材 収集 別フォルダー 持ち出し 作品 コピー copy assets gather',run:()=>pane.set('collect-assets')},
      {label:t('保存履歴と復旧…','Save history and recovery…'),run:()=>send('recovery',{command:'history'},null)},
      '',t('作品のサムネイル','Project thumbnail'),
      {label:t('現在のフレームを代表フレームに設定','Set current frame as cover'),keywords:'代表画像 project cover',run:()=>send('coverFrame',{clear:false},s.tab)},
      {label:t('代表フレームを解除','Clear cover frame'),keywords:'代表画像 project cover',disabled:!s.project.cover,run:()=>send('coverFrame',{clear:true},s.tab)},
      '',...assets,...sceneOnly([motion,pose]),audio,...sceneOnly([score,
      {label:s.motion?.from!=null?t('転送内容の確認…','Review transfer…'):t('読み込み内容の確認…','Review import…'),disabled:!s.motion,run:()=>pane.set('motion')},
      '',t('作品の情報','Project information'),
      {label:t('使用素材の一覧…','Scene assets…'),run:()=>pane.set('notes-inventory')},
      {label:t('クレジットを編集…','Edit credits…'),run:()=>pane.set('notes-public')},
      ]),
      '',
      {label:t('ファイル選択時に作品のフォルダーを優先','Start in project folder'),checked:s.prefs.projectFolders,run:()=>send('projectFolders')},
      '',{label:t('タブを閉じる','Close tab'),shortcut:'Ctrl+W',run:()=>send('close',{id:s.tab})},
      {label:t('終了','Exit'),shortcut:'Alt+F4',run:()=>send('quit')}
    ]],
    [t('編集','Edit'),[
      {label:t('元に戻す','Undo'),icon:'undo',shortcut:'Ctrl+Z',disabled:!s.flags.undo,run:()=>send('undo')},
      {label:t('やり直す','Redo'),icon:'redo',shortcut:'Ctrl+Y',disabled:!s.flags.redo,run:()=>send('redo')},
      ...(assembling?cutActions(s):([
      '',{label:t('切り取り','Cut'),shortcut:'Ctrl+X',disabled:!s.events.count,run:()=>send('cut')},
      {label:t('コピー','Copy'),shortcut:'Ctrl+C',icon:'copy',disabled:!s.events.count,run:()=>send('copy')},
      {label:t('貼り付け','Paste'),shortcut:'Ctrl+V',icon:'paste',disabled:!s.flags.paste,run:()=>send('paste')},
      {label:t('左右反転して貼り付け…','Paste mirrored…'),shortcut:'Ctrl+Shift+V',disabled:!editing||!s.flags.paste,run:()=>openTime('paste:mirror')},
      key.paste,
      {label:t('削除','Delete'),shortcut:'Delete',icon:'delete',disabled:!s.events.count,run:()=>send('delete')},
      {label:t('この行の全キーを選択','Select all keys on this track'),shortcut:'Ctrl+A',
        disabled:!editing||!(event!=null?row?.frames.length:s.graph.length),
        run:()=>send('choose',{target:event??s.target,frames:row?row.frames:s.graph.map(k=>k.f)})},
      '',{label:t('ボーン・モーフを検索','Find bone or morph'),icon:'search',shortcut:'Ctrl+F',
        disabled:!s.actors.length||!!s.dialogue,run:()=>navigate('find')},
      ] as MenuItem[])),
      '',shortcuts,
      {label:t('環境設定…','Preferences…'),application:true,shortcut:'Ctrl+,',
        keywords:'環境設定 オプション サムネイル 保存 自動保存 設定 preferences settings options thumbnail cover auto save',run:()=>pane.set('preferences')}
    ]],
    [t('表示','View'),[
      ...sceneOnly([
      {label:t('操作ビュー','Work view'),checked:!s.camera,disabled:s.compositeOpen||!!s.dialogue,run:()=>send('camera',{output:false})},
      {label:t('出力カメラ','Output camera'),checked:s.camera,disabled:s.compositeOpen||!!s.dialogue,run:()=>send('camera',{output:true})},
      {label:t('モデル全体を表示','Frame model'),shortcut:s.prefs.mmdKeys?'Shift+F':'F',disabled:s.compositeOpen||!!s.dialogue,run:()=>send('fit')},
      {label:t('床グリッド','Ground grid'),checked:s.grid,run:()=>send('grid')},
      trackpadItem(),
      ]),
      {label:t('プレビューに情報を表示','Preview information'),checked:s.displayStats,run:()=>send('screen',{item:'show'})},
      ...sceneOnly([t('出力カメラの表示','Output camera display'),
      {label:t('出力カメラの小窓','Camera monitor'),checked:s.prefs.monitor,run:()=>send('monitor')},
      ...monitorItems(s)]),
      t('画像比較','Frame comparison'),...compareItems(s),
      '',...sceneOnly([{label:t('キー一覧','Keys'),run:()=>change('list')},
      {label:t('グラフ','Graph'),run:()=>change('graph')},
      {label:t('表情編集','Expressions'),run:()=>change('expression')},
      {label:t('トラック','Tracks'),run:()=>change('clips')}]),
      {label:t('コンポジット','Compositing'),checked:s.compositeOpen,run:()=>toggleComposite(s,!s.compositeOpen)},
      {label:t('タイムラインを最大化','Maximize timeline'),shortcut:'Ctrl+Space',checked:timelineLarge,disabled:!!detached||s.prefs.layout.detached.includes('timeline'),run:()=>zoomPanel('timeline')},
      '',
      ...sceneOnly([{label:t('操作ビューの背景…','Work view background…'),keywords:'トレース 画像 動画 tracing reference image video',disabled:s.compositeOpen||!!s.dialogue,run:()=>openWorkBackground(s)}]),
      {label:t('プレビューの画質…','Preview quality…'),run:()=>pane.set('quality')},
      {label:t('レイアウトの管理…','Manage layouts…'),run:()=>pane.set('layouts')},
      t('配色','Appearance'),...model
    ]],
    [t('シーン','Scene'),[
      ...sceneOnly([
      ...assets,
      t('カメラを追加','Add camera'),...cameraItems(),
      t('ライトを追加','Add light'),...lightItems(s),
      ...(s.fxAvailable?[fx,'']:[]),
      t('出力の背景','Output background'),
      {label:t('背景画像・動画を開く…','Open background…'),run:()=>send('background',{command:{kind:'open',still:false}})},
      {label:t('画像を追加…','Add overlay image…'),run:()=>send('background',{command:{kind:'open',still:true}})},
      {label:t('背景を表示','Show background'),checked:s.backdrop.active,run:()=>send('background',{command:{kind:'toggle'}})},
      {label:t('出力の背景設定…','Output background settings…'),run:()=>pane.set('backdrop')},
      '']),
      ...sceneActions(s),
      ...sceneOnly(['',...modelMenu(s),
      {label:t('モデルとボーンを英語名で表示','Show English model and bone names'),checked:s.prefs.englishNames,run:()=>send('englishNames')},
      ])
    ]],
    [t('モーション','Motion'),sceneOnly([
      motion,pose,assignMotion(s),'',
      {label:t('一時ポーズ…','Pose shelf…'),icon:'bone',disabled:!s.actors[s.actor]?.bones||s.actors[s.actor]?.accessory||!!s.dialogue,run:()=>scratch(s,'open')},
      {label:t('プリセット一覧','Preset library'),shortcut:'Ctrl+Shift+L',icon:'list',run:()=>catalog('open')},
      {label:t('プリセットを読み込む…','Import presets…'),icon:'open',run:async()=>{if(!s.library)await catalog('open');await catalog('import')}},
      '',t('ボーンとカメラの補正','Adjust bones and cameras'),
      ...adjustItems(s,['layers','bones','center','camera','distance','angle']),
      '',
      {label:t('軌跡と足の接地…','Motion paths and foot contact…'),disabled:assembling||!!s.dialogue,run:()=>pane.set('paths')},
      t('不要なキーを削除','Clean up keys'),...adjustItems(s,['clean','cleanModel']),
      '',
      {label:t('選択キーを別のモデルへ…','Transfer selected keys…'),disabled:!transferReady||!hasModelKeys,run:()=>transfer('selection')},
      {label:t('モーションを別のモデルへ…','Transfer motion…'),disabled:!transferReady,run:()=>transfer('actor')},
    ])],
    [t('表情','Expressions'),sceneOnly([
      {label:t('口パクを編集','Edit lip sync'),alternateLabel:t('Edit lip sync','口パクを編集'),
        keywords:'リップシンク セリフ 表情編集 lipsync dialogue',run:()=>change('expression')},
      {label:t('モーフのサムネイル…','Morph thumbnails…'),icon:'grid',keywords:'一覧 画像 表情 衣装 ステージ preview gallery',
        disabled:morphsDisabled||!!s.library||!!s.shelf,run:()=>pane.set('morph-gallery')},
      {label:t('モーフを調整','Edit morphs'),keywords:'モーフ 表情 morph expression',disabled:!!s.dialogue||!s.actors[s.actor]?.morphs,run:showMorphs},
      '',
      {label:t('全表情を登録','Key all morphs'),keywords:'全モーフ 全表情登録 record all expressions',shortcut:s.prefs.mmdKeys?'H':undefined,disabled:morphsDisabled,run:()=>allMorphs('record')},
      {label:t('全表情をリセット','Reset all morphs'),keywords:'全モーフ 初期化 reset expressions',disabled:morphsDisabled,run:()=>allMorphs('reset')},
      {label:t('表情のリセットを取り消す','Undo morph reset'),disabled:morphsDisabled||!s.flags.morphReset,run:()=>allMorphs('restore')},
      '',
      {label:t('表情キーの一括編集…','Batch edit morph keys…'),disabled:morphsDisabled,run:()=>pane.set('batch')},
      ...adjustItems(s,['face']),
      '',score,voicevox
    ])],
    [t('タイムライン','Timeline'),[
      ...sceneOnly([
      {label:t('キー登録','Set key'),icon:'key',shortcut:'Enter',run:()=>send('recordRow')},
      {label:t('自動キー','Auto key'),keywords:'自動キー 自動登録 自動記録 auto key autokey',shortcut:s.prefs.mmdKeys?']':undefined,
        checked:!s.flags.manual,disabled:!editing,run:()=>send('autoKey')},
      {label:t('未登録の変更を確認…','Review pending changes…'),keywords:'キー 未登録 ボーン モーフ アクセサリ 一括登録 取り消し key selected discard',disabled:!s.flags.pending||!!s.dialogue||s.compositeOpen,run:()=>pane.set('pending-keys')},
      {label:t('未登録の変更をすべて登録','Record all pending edits'),shortcut:'Ctrl+Enter',disabled:!s.flags.pending||!!s.dialogue,run:()=>send('recordAll')},
      '']),
      {label:s.project.active===0?t('前のカットへ','Previous cut'):t('前のキーへ','Previous key'),icon:'prev',shortcut:s.prefs.mmdKeys?'Ctrl+ArrowLeft':'J',run:()=>send('jump',{forward:false})},
      {label:s.project.active===0?t('次のカットへ','Next cut'):t('次のキーへ','Next key'),icon:'next',shortcut:s.prefs.mmdKeys?'Ctrl+ArrowRight':'K',run:()=>send('jump',{forward:true})},
      ...sceneOnly([key.select,key.duplicate,key.columns,t('キーの移動と伸縮','Move and stretch keys'),
        key.timing,key.earlier,key.later,key.reverse,key.fit]),
      '',t('表示範囲','Time view'),
      {label:t('タイムライン全体を表示','Show full timeline'),shortcut:'Shift+Home',
        run:()=>navigate(s.compositeOpen&&detached!=='timeline'?'compositeAll':'all')},
      {label:t('再生範囲を表示','Frame playback range'),shortcut:'Shift+End',run:()=>navigate('range')},
      ...sceneOnly([{label:t('選択キーを表示','Frame selected keys'),shortcut:'Shift+S',disabled:!s.time.span||(mode!=='graph'&&mode!=='list'),run:()=>navigate('selection')}]),
      {label:t('現在位置を中央に表示','Center on playhead'),icon:'focus',run:()=>navigate('center')},
      ...(!assembling&&s.events.rows.length?[t('種類別にキーを表示','Show keys by type')]:[]),
      ...s.events.rows.filter(()=>!assembling).map(r=>({label:r.name+t('のキーを表示',' keys'),run:()=>{change('list');void send('choose',{target:r.target})}})),
      '',
      ...sceneOnly([{label:t('現在位置を最終フレームに設定','Set last frame at playhead'),shortcut:'Shift+N',run:()=>endAtCursor(s)}]),
      {label:t('フレーム番号をコピー','Copy frame number'),icon:'copy',run:()=>textCopy(String(Math.floor(clock.get().at)))},
      '',
      {label:t('マーカーを追加・編集','Add or edit marker'),shortcut:'M',icon:'marker',run:()=>addMarker(s)},
      {label:t('マーカー一覧…','Markers…'),run:()=>openTime('markers')}
    ]],
    [t('再生','Playback'),[
      {label:t('再生・停止','Play / stop'),icon:'play',shortcut:'Space',run:()=>send('play')},
      {label:t('ループ','Loop'),checked:s.looped,run:()=>send('loop')},
      ...sceneOnly([
      play.selection,t('補間区間の再生','Preview curves'),play.interval,play.curves,
      {label:t('再生中の区間を表示','Frame preview range'),disabled:!preview,run:()=>preview&&navigate('audition',preview)},
      ]),
      '',...rangeItems(s,false),
      {label:t('再生範囲の先頭へ','Range start'),icon:'first',shortcut:'Home',run:()=>send('seek',{frame:s.range[0]})},
      {label:t('再生範囲の末尾へ','Range end'),icon:'last',shortcut:'End',run:()=>send('seek',{frame:s.range[1]})},
      '',play.cursor,play.follow,
      {label:t('音声の波形を表示','Show audio waveform'),checked:showWave.get(),disabled:!s.audio.name,run:()=>showWave.set(!showWave.get())},
      t('プレビュー','Preview'),
      ...previewRates.map(hz=>({label:previewLabel(hz),checked:hz===s.hz,run:()=>send('rate',{hz,speed:s.speed})}))
    ]],
    [t('物理演算','Physics'),sceneOnly([
      ...sections().map(([v,label],i)=>({label:[t('物理設定・範囲の固定','Settings and baking'),t('重力','Gravity'),t('風','Wind'),t('剛体・物理キー','Bodies and physics keys')][i]??label,
        run:()=>{enlarged.set(null);if(s.library)void catalog('close');if(s.shelf)void scratch(s,'close');if(s.dialogue)change('list');physicsSection.set(v)}})),
      t('適用','Simulation'),
      ...[t('常時','Always'),t('再生中のみ','During playback'),t('トレース','Trace'),t('無効','Off')].map((label,i)=>({label,checked:s.physics===modes[i],run:()=>send('physics',{mode:modes[i],modern:s.modern})})),
      t('計算方法','Solver'),
      ...[t('MMD互換','MMD'),t('伸びを抑える','Reduced stretch')].map((label,i)=>({label,checked:s.modern===!!i,run:()=>send('physics',{mode:s.physics,modern:!!i})}))
    ])],
    [t('書き出し','Export'),[
      renderCommand,
      {label:t('画像連番…','Image sequence…'),run:()=>openOutput('sequence')},
      {label:t('静止画…','Still image…'),run:()=>openOutput('still')},
      ...sceneOnly(s.fxAvailable?[fx]:[]),
      '',
      {label:t('画像をコピー','Copy frame'),shortcut:'Shift+F12',run:()=>send('capture',{method:'copy'})},
      {label:t('PNG保存…','Save PNG…'),run:()=>send('capture',{method:'png'})},
      {label:t('クイック保存','Quick save PNG'),shortcut:'F12',run:()=>send('capture',{method:'quick'})},
      t('PNGの保存先と履歴','PNG location and history'),
      {label:t('クイック保存先…','Quick save folder…'),run:()=>send('capture',{method:'folder'})},
      {label:t('最後に保存したPNGを表示','Show last PNG in folder'),disabled:!s.savedPng,run:()=>send('capture',{method:'reveal'})},
      ...sceneOnly(['',
      {label:t('After Effects用に書き出し…','Export for After Effects…'),run:()=>openOutput('ae')},
      ...fileEntries(s)])
    ]],
    [t('ヘルプ','Help'),[
      {label:t('クイックヘルプ','Quick Help'),keywords:'クイックヘルプ M3WEの使い方 ヘルプ quick help',shortcut:'F1',run:()=>pane.set('help-guide')},
      {label:t('操作ガイド','User Guide'),keywords:'操作ガイド マニュアル 説明書 user guide manual online',run:()=>openHelp('guide')},
      shortcuts,
      '',
      {label:t('M3WE公式サイト','M3WE Website'),keywords:'公式サイト 配布 ダウンロード website download',run:()=>openHelp('site')},
      {label:'GitHub',keywords:'リポジトリ ソースコード repository source code',run:()=>openHelp('github')},
      '',
      ...(navigator.userAgent.includes('Windows')?[{label:t('動作環境の確認…','System information…'),keywords:'GPU ドライバー FFmpeg 診断 driver environment diagnostics MP4 ProRes',run:()=>pane.set('system-info')}]:[]),
      {label:t('After Effects 連携の確認…','Check After Effects integration…'),keywords:'AE M3WE Link MMD Link プラグイン インストール 診断 重複 plug-ins diagnostics',run:()=>pane.set('link-diagnostics')},
      '',
      ...(!detached&&updatesSupported?[{label:t('更新を確認…','Check for updates…'),run:openUpdates}]:[]),
      {label:t('M3WEについて','About M3WE'),run:()=>pane.set('help-about')}
    ]]
  ]
}
function CommandSearch({entries,close}:{entries:Entry[],close:()=>void}){
  const [query,search]=useState('')
  const [pos,set]=useState(0)
  const normalize=(value:string)=>value.normalize('NFKC').toLowerCase()
    .replace(/読(?:み)?(?:込|こ)[みむ]?/g,'読込').replace(/書き?出[しす]?/g,'書出')
    .replace(/[.](?=[a-z])/g,'')
  const parts=normalize(query).trim().split(/\s+/).filter(Boolean)
  // Prefer direct commands over matches inherited from the menu heading.
  // Preserve menu order for ties, in particular Import before Export.
  const items=parts.length?entries.flatMap(entry=>{
    // The same action in the other UI language outranks related keywords.
    const name=normalize(entry.label+' '+(entry.alternateLabel??''))
    const terms=normalize([entry.keywords,entry.shortcut&&shortcutSearch(entry.shortcut)].join(' '))
    // A format such as .ust should beat a substring in an unrelated label like Adjust.
    const keywords=entry.keywords?.toLowerCase().split(/\s+/)
    const group=normalize(entry.group??'')
    let rank=0
    for(const term of parts){
      if(name.startsWith(term)||keywords?.includes('.'+term)){
        rank--
        continue
      }
      if(name.includes(term))continue
      if(terms.includes(term))rank++
      else if(group.includes(term))rank+=2
      else return []
    }
    return [{entry,rank}]
  }).sort((a,b)=>a.rank-b.rank).map(v=>v.entry):entries
  const run=(m?:Entry)=>{if(!m||m.disabled)return;close();m.run()}
  const modal=useRef<HTMLDialogElement>(null),results=useRef<HTMLDivElement>(null)
  const field=useRef<HTMLInputElement>(null),dismiss=useRef<HTMLButtonElement>(null)
  const index=items[pos]&&!items[pos].disabled?pos:items.findIndex(m=>!m.disabled)
  useLayoutEffect(()=>{
    const box=modal.current!
    box.showModal()
    field.current?.focus({preventScroll:true})
    return ()=>box.close()
  },[])
  useLayoutEffect(()=>{
    if(index===-1){if(results.current)results.current.scrollTop=0;return}
    results.current?.children[index]?.scrollIntoView({block:'nearest'})
  },[index,query])
  return <dialog className="palette" ref={modal} role="dialog" aria-label={t('コマンド検索','Find command')} aria-modal="true"
    onPointerDown={e=>{
      if(e.currentTarget!==e.target)return
      const r=e.currentTarget.getBoundingClientRect()
      if(e.clientX<r.left||e.clientX>r.right||e.clientY<r.top||e.clientY>r.bottom)close()
    }}
    onCancel={e=>{e.preventDefault();close()}} onKeyDown={e=>{
      e.stopPropagation()
      if(composing(e))return
      if(e.key==='Escape'){e.preventDefault();close()}
      if(e.key==='Tab'){
        e.preventDefault()
        const next=document.activeElement===field.current?dismiss.current:field.current
        next?.focus({preventScroll:true})
      }
    }}>
    <div className="find"><Icon name="search"/>
      <input ref={field} role="combobox" aria-expanded="true" aria-controls="commands" aria-label={t('コマンドを検索','Search commands')}
        aria-activedescendant={index>=0?'cmd-'+index:undefined} value={query} placeholder={t('コマンドを検索','Search commands')}
        onChange={e=>{search(e.target.value);set(0)}} onKeyDown={e=>{
          if(composing(e))return
          if(e.key==='Enter'){e.preventDefault();run(items[index]);return}
          const page=Math.max(1,Math.floor((results.current?.clientHeight??0)/30))
          const move=e.key==='PageDown'?page:e.key==='PageUp'?-page:e.key==='ArrowDown'?1:e.key==='ArrowUp'?-1:0
          if(move&&index>=0){
            e.preventDefault()
            let next=index
            for(let i=0;i<Math.abs(move);i++){
              let n=next+Math.sign(move)
              while(items[n]?.disabled)n+=Math.sign(move)
              if(!items[n])break
              next=n
            }
            set(next)
          }
        }}/>
      <button className="icon" type="button" ref={dismiss} title={t('閉じる  Esc','Close  Esc')} aria-label={t('閉じる','Close')} onClick={close}><Icon name="close"/></button>
    </div>
    <div className="results" role="listbox" id="commands" ref={results}>{items.map((m,i)=>
      <button role="option" id={'cmd-'+i} tabIndex={-1} aria-selected={i===index} key={i} disabled={m.disabled} aria-current={i===index}
        onMouseDown={e=>e.preventDefault()} onPointerMove={()=>{if(!m.disabled)set(i)}} onClick={()=>run(m)}>
        <span className="faint">{m.group}</span><span>{m.label}</span><kbd>{m.shortcut&&shortcutName(m.shortcut)}</kbd>
      </button>)}
      {!items.length&&<p className="empty" role="status">{t('該当するコマンドなし','No matching commands')}</p>}
    </div>
    <div className="command-hints"><kbd>↑ ↓</kbd>{t('選択','Select')}<kbd>Enter</kbd>{t('実行','Run')}<kbd>Esc</kbd>{t('閉じる','Close')}</div>
  </dialog>
}
function ProjectTabs({s}:{s:Workspace}){
  const docs=useRef<HTMLDivElement>(null)
  const [focused,focus]=useState<string|null>(null)
  const stop=focused&&s.tabs.some(tab=>tab.id===focused)?focused:s.tab
  const tabs=s.tabs
  const shared=useMemo(()=>{
    const names=new Set<string>(),duplicates=new Set<string>()
    for(const tab of tabs){if(names.has(tab.name))duplicates.add(tab.name);names.add(tab.name)}
    return duplicates
  },[tabs])
  useLayoutEffect(()=>{
    const list=docs.current!
    const active=list.querySelector<HTMLElement>('.tab[aria-current=true]')
    if(!active)return
    const show=(tab:Element)=>tab.scrollIntoView({block:'nearest',inline:'nearest'})
    if(list.querySelector('[role=tab]:focus'))active.querySelector<HTMLElement>('[role=tab]')?.focus({preventScroll:true})
    show(active)
    const observer=new ResizeObserver(()=>show(list.querySelector('[role=tab]:focus')?.parentElement??active))
    observer.observe(list)
    for(const tab of list.children)observer.observe(tab)
    return ()=>observer.disconnect()
  },[s.tab,tabs.length])
  const label=t('開いている作品','Open projects')
  return <nav className="file-tabs" aria-label={label}>
    <div className="docs" ref={docs} role="tablist" aria-label={label}
      onWheel={e=>{if(!e.deltaX&&!e.ctrlKey)e.currentTarget.scrollLeft+=e.deltaY*(e.deltaMode===1?24:1)}}
      onKeyDown={e=>{
        if(e.key==='Tab'){
          e.currentTarget.querySelector('.tab[aria-current=true]')?.scrollIntoView({inline:'nearest',block:'nearest'})
          return
        }
        if(e.altKey||e.shiftKey||e.metaKey||e.ctrlKey||composing(e))return
        const items=Array.from(e.currentTarget.querySelectorAll<HTMLButtonElement>('[role=tab]'))
        const i=items.indexOf(e.target as HTMLButtonElement)
        if(i<0)return
        const next=e.key==='ArrowRight'?(i+1)%items.length:e.key==='ArrowLeft'?(i+items.length-1)%items.length:
          e.key==='Home'?0:e.key==='End'?items.length-1:e.key==='Escape'?tabs.findIndex(tab=>tab.id===s.tab):null
        if(next===null){
          if(['Delete','Backspace'].includes(e.key))e.preventDefault()
          return
        }
        e.preventDefault();e.stopPropagation()
        items[next]?.focus({preventScroll:true})
        items[next]?.parentElement?.scrollIntoView({inline:'nearest',block:'nearest'})
      }}>
      {tabs.map((tab,i)=>{
        const current=tab.id===s.tab
        const number=shared.has(tab.name)?String(i+1):''
        const title=(number?number+'. ':'')+tab.name+(tab.dirty?t('　未保存',' • Unsaved'):'')
        const close=t('「'+title+'」を閉じる','Close '+title)+(current?t('  Ctrl＋W','  Ctrl+W'):'')
        return <div key={tab.id} className="tab" role="presentation" aria-current={current}>
          <button role="tab" id={current?'active-project-tab':undefined} aria-controls={current?'project-desk':undefined}
            aria-selected={current} title={title} aria-label={title} tabIndex={stop===tab.id?0:-1}
            onFocus={()=>focus(tab.id)} onBlur={()=>focus(null)} onClick={()=>{if(!current)void send('tab',{id:tab.id})}}>
            {tab.dirty&&<i/>}{number&&<span className="tab-index">{number}.</span>}<span className="text">{tab.name}</span>
          </button>
          <Btn icon="close" size={14} tabIndex={-1} tip={close} onClick={()=>send('close',{id:tab.id})}/>
        </div>
      })}
    </div>
    <Btn icon="plus" tip={t('新規プロジェクト  Ctrl＋N','New project  Ctrl+N')} onClick={()=>send('new')}/>
    {tabs.length>1&&<Menu tip={t('開いている作品  Ctrl＋Tab','Open projects  Ctrl+Tab')} icon="list" arrow={false}
      items={tabs.map((tab,i)=>({label:(i+1)+'　'+tab.name+(tab.dirty?t('　未保存',' • Unsaved'):''),checked:tab.id===s.tab,run:()=>send('tab',{id:tab.id})}))}/>}
  </nav>
}

function Editor({s}:{s:Workspace}){
  const baseMode=selectedMode.use()
  const assembling=s.project.active===0
  const mode=assembling?'clips':s.diagnosticMode??(s.dialogue?'expression':baseMode)
  // A second tab press may arrive before the first render reply. Compare it
  // with the requested mode, not the stale snapshot still on screen.
  const transition=useRef<{tab:string,open:boolean}|null>(null)
  const change=(m:Mode)=>{
    if(assembling)return
    if(m!=='expression')selectedMode.set(m)
    const open=m==='expression'
    const pending=transition.current
    if(open===(pending?.tab===s.tab?pending.open:!!doc.get()?.dialogue))return
    const request={tab:s.tab,open}
    transition.current=request
    void send('expression',{open},s.tab).finally(()=>{
      if(transition.current===request)transition.current=null
    })
  }
  const [find,search]=useState(false)
  const gpu=device.use()
  useComparison(s.tab)
  showWave.use()
  audition.use()
  const large=enlarged.use()
  const scopeAbove=!s.compositeOpen&&(s.prefs.layout.detached.includes('view')||!!large&&large!=='view')
  const menus=statusMenus(s,change,large==='timeline',mode)
  // A shared command may appear in several native menus, but only once in search.
  const listed=new Set<Entry>()
  const base=menus.flatMap(([group,items])=>items.flatMap(m=>{
    if(typeof m==='string'||listed.has(m))return []
    listed.add(m)
    return [{...m,group:m.application&&isMac?'M3WE':group}]
  }))
  const extra=navigationEntries(s,mode,()=>search(true),change)
  const binds=keysFor(s,base,extra)
  const commands:Entry[]=find?[
    ...base.filter(e=>!assembling||!e.disabled),...extra.filter(e=>(!assembling||!e.disabled)&&!base.some(f=>f.label===e.label)),
    {group:t('外部連携','Integration'),label:t('AI連携（MCP）…','AI connection (MCP)…'),run:()=>pane.set('access')},
    ...(s.access!=='off'?[{group:t('外部連携','Integration'),label:t('AI連携を停止（MCP）','Stop AI access (MCP)'),run:()=>send('access',{grant:'off'})}]:[]),
    ...(assembling?[]:looks()).map(({label,look})=>({group:t('描画スタイル','Rendering style'),label,run:()=>send('look',{look})}))
  ]:[]
  const tool=pane.use()
  useAccess(s.access,!!tool||find)
  const guide=tool?.startsWith('help-')?<Guide page={tool.slice(5)} s={s} binds={binds}/>:null
  const dialog=toolDialog.use()
  const fallback=usePlatformMenu(menus,s.english,find||!!dialog||!!s.decision||!!s.recovery||!!s.modelAdd||!!s.replacement||!!s.pmd,()=>search(false))
  useEffect(()=>{
    function key(e:KeyboardEvent){
      if(composing(e)||e.defaultPrevented||find||document.querySelector('.popup'))return
      const key=chord(e)
      if(editingText(e.target)||document.querySelector('[role=dialog]'))return
      if(s.compositeOpen&&!['Space','ArrowLeft','ArrowRight','Home','End','Shift+Home','Shift+N','Ctrl+S','Ctrl+Shift+S','Ctrl+N','Ctrl+O','Ctrl+Z','Ctrl+Y','Ctrl+Shift+Z','Ctrl+P','Ctrl+Shift+P','F1','F2','Ctrl+W','Ctrl+Tab','Ctrl+M','F12','Escape'].includes(key))return
      if(key==='Escape'){
        if(enlarged.get()){e.preventDefault();enlarged.set(null)}
        else if(s.library){e.preventDefault();void catalog(s.library.preview!=null?'stop':'close')}
        else if(s.shelf){e.preventDefault();void scratch(s,s.shelf.preview?'stop':'close')}
        else if(alertMsg.get())alertMsg.set('')
        else if(clock.get().playing)void send('play')
        else if(s.compositeOpen)void toggleComposite(s,false)
        else if(!s.dialogue&&s.time.span)void send('choose',{target:s.events.active??s.target,frames:[]})
        else if(!s.dialogue&&!s.camera&&s.handles.bones&&s.handles.picked.length>1){
          e.preventDefault()
          void send('handles',{command:{cmd:'select',mode:'clear'}})
        }
        return
      }
      if((key==='Enter'||key==='Space')&&e.target instanceof HTMLElement&&
        (e.target.matches('summary,a[href]')||e.target.matches('button:focus-visible')))return
      if((s.dialogue||mode==='clips')&&['Enter','S','Ctrl+X','Ctrl+C','Ctrl+V','Ctrl+D','Ctrl+A','Delete','Backspace'].includes(key))return
      const cmd=binds.get(key)
      if(!cmd)return
      e.preventDefault()
      if(!cmd.disabled&&(!e.repeat||/Arrow|^[=.,-]$/.test(key)))cmd.run()
    }
    addEventListener('keydown',key)
    return ()=>removeEventListener('keydown',key)
  })
  // Switching the timeline mode does not change the scene, viewport or
  // inspector. Keep those subtrees mounted without reconciling them again.
  const panels=useMemo(()=>({
    scene:assembling?<ProjectPanel s={s} key={s.tab}/>:s.dialogue?<DialogueList key={'dialogue-tracks:'+s.tab+':'+s.actor} s={s}/>:<Scene s={s}/>,
    view:<Stage s={s} showScope={!detached&&!scopeAbove}/>,
    properties:assembling?<MediaProperties><SequenceInspector s={s}/></MediaProperties>:s.library?<Library s={s} key={'library:'+s.tab+'/'+s.actor}/>:s.dialogue?<MouthPanel key={'mouth:'+s.tab+':'+s.actor} s={s}/>:s.shelf?<PoseShelf s={s} key={'pose:'+s.tab+'/'+s.actor}/>:<MediaProperties><Inspector s={s}/></MediaProperties>,
  }),[s,scopeAbove])
  const content={...panels,
    timeline:<Timeline key={s.tab} s={s} mode={mode} change={change}/>
  }
  if(detached==='view'&&s.compositeOpen)content.view=<div className="comp-detached">
    <p>{t('コンポジットはメインウィンドウで編集できます。','Open the main window to edit the composite.')}</p>
    <Btn icon="arrowBack" tip={t('編集画面に戻る','Return to editing')} onClick={()=>toggleComposite(s,false)}>
      {t('編集画面に戻る','Return to editing')}
    </Btn>
  </div>
  if(detached)return <><MediaProvider key={s.tab} s={s} mode={mode}><Detached panel={detached} content={content}/></MediaProvider>
    {guide}{find&&<CommandSearch entries={commands} close={()=>search(false)}/>}</>
  const rendering=!!tool?.startsWith('output-')
  return <main className={fallback?'fallback':''}>
    {fallback&&<div className="strip menus">
      {menus.filter(([,items])=>items.length).map(([name,items])=><Menu key={name} items={items} tip={name} arrow={false}>{name}</Menu>)}
    </div>}
    <header className="strip tabs">
      <ProjectTabs s={s}/>
      <div className="workspace-actions" role="group" aria-label={t('作業画面とツール','Workspace and tools')}>
      <CompositeToggle s={s}/>{divider}
      {s.access!=='off'&&<Btn active tip={t('AI連携の許可を確認・変更','Review AI access')} onClick={()=>pane.set('access')}>MCP　{accessName(s.access)}</Btn>}
      <CommandStrip className="workspace-options">
        <div className="quick-actions" role="toolbar" aria-label={t('よく使う操作','Quick actions')}>
          <Btn tip={t('元に戻す  Ctrl＋Z','Undo  Ctrl+Z')} icon="undo" disabled={!s.flags.undo} onClick={()=>send('undo')}/>
          <Btn tip={t('やり直す  Ctrl＋Y','Redo  Ctrl+Y')} icon="redo" disabled={!s.flags.redo} onClick={()=>send('redo')}/>
          {divider}
          <Btn tip={t('コマンド検索  Ctrl＋P','Find command  Ctrl+P')} icon="search" onClick={()=>search(true)}/>
          <Btn tip={t('開く  Ctrl＋O','Open  Ctrl+O')} icon="open" onClick={()=>send('open')}/>
          <Btn tip={t('保存  Ctrl＋S','Save  Ctrl+S')} icon="save" onClick={()=>send('save')}/>
        </div>{divider}
        <LayoutMenu s={s}/>{divider}
        <Menu className="theme-switch" tip={t('配色','Appearance')} icon="half" items={[t('OSに合わせる','System'),t('ダーク','Dark'),t('ライト','Light')].map((label,theme)=>({label,checked:s.prefs.theme===theme,run:()=>send('appearance',{theme,language:s.prefs.language})}))}>
          <span>{t('配色','Theme')}</span></Menu>
      </CommandStrip>
      {divider}<Btn className="render-launch" icon="movie" aria-expanded={rendering} aria-controls={rendering?'render-panel':undefined}
        tip={t('レンダリング　Ctrl＋M','Render  Ctrl+M')}
        onClick={()=>openOutput('movie')}><span>{t('レンダリング','Render')}</span></Btn>
      </div>
    </header>
    {scopeAbove&&<div className="strip scope-bar"><ProjectNav s={s}/></div>}
    <MediaProvider key={s.tab} s={s} mode={mode}>
      {s.compositeOpen?<CompositeWorkspace s={s}/>:<Panels s={s} content={content}/>}
    </MediaProvider>
    <footer>
      <Staged s={s}/>
      {updatesSupported&&<UpdateStatus/>}
      {s.bake&&<BakeStatus task={s.bake}/>}
      {!!s.busy.opens&&!s.modelAdd&&<Btn tip={t('読み込みを中止','Stop opening files')} onClick={()=>send('cancelOpen')}>{t('読み込み中　中止','Opening · Stop')}</Btn>}
      {!!(s.busy.writes.length||s.busy.capturing)&&<strong>{t('保存中…','Saving…')}</strong>}
      <RenderStatus s={s}/>
      {s.flags.pending>0&&<Btn className="pending-count" aria-haspopup="dialog" disabled={!!s.dialogue||s.compositeOpen||assembling}
        tip={t('未登録の変更を確認','Review pending changes')+' ('+s.flags.pending+')'} onClick={()=>pane.set('pending-keys')}>
        <strong role="status">{t('未登録','Pending')} {s.flags.pending}</strong></Btn>}
      <span className="text">{s.compositeOpen?t('コンポジット　レイヤー ','Compositing · Layers ')+s.compositing.layers.length:
        assembling?<>{s.project.name}　{t('シーン数 ','Scenes ')}{s.project.scenes.length}　{t('カット数 ','Cuts ')}{s.project.cuts.length}</>:
        <>{s.actors[s.actor]?.name}　{s.dialogue?t('セリフ ','Phrases ')+s.dialogue.tracks.length:(s.events.rows.find(r=>JSON.stringify(r.target)===JSON.stringify(s.events.active))?.name??s.title)+'　'+t('選択','Selected')+' '+s.events.count}</>}</span>
      <span className="spring"/>
      {s.sceneFx&&s.fxAvailable&&!assembling&&!detached&&<button className="preview-info text" id="fx-live"
        disabled={fxDisabled(s)} title={s.sceneFx.file} onClick={()=>openFxEditor()}>
        {s.fxLive?t('MME 適用中','MME on'):t('MME 停止中','MME off')}</button>}
      <button className="preview-info text" title={s.quality.profile!=='srgb'?t('色の確認','Preview color space'):t('描画方式とGPUの設定','Renderer and GPU settings')}
        onClick={()=>pane.set(s.quality.profile!=='srgb'?'quality':'quality-gpu')}>{s.quality.profile!=='srgb'&&displayColors[s.quality.profile]+' · '}{s.info?.gpu||gpu||t('画質','Quality')}</button></footer>
    {guide}{find&&<CommandSearch entries={commands} close={()=>search(false)}/>}
  </main>
}
function Application(){
  const s=doc.use()
  const tool=pane.use()
  return <>{s?<><Editor s={s}/>{tool==='backdrop'&&<Backdrop s={s} key={s.tab}/>}
    {tool?.startsWith('work-background')&&s.project.active!==0&&!s.dialogue&&!s.compositeOpen&&
      <WorkBackdrop s={s} key={s.tab} initial={tool==='work-background-pick'?'pick':tool==='work-background-solid'?'solid':undefined}/>}
    {tool==='updates'&&<UpdatePanel/>}
    {(tool==='mme-fx'||tool==='mme-add')&&s.fxAvailable&&<FxEditor s={s} adding={tool==='mme-add'} key={s.tab+':'+s.project.active}/>}
    {tool==='link-diagnostics'&&<LinkDiagnostics/>}
    {tool==='system-info'&&<SystemInfo s={s}/>}
    {tool==='layouts'&&<LayoutList s={s}/>}
    {tool==='preferences'&&<Preferences key={s.tab} s={s}/>}
    {tool==='trackpad'&&<TrackpadPanel s={s}/>}
    {isQualityPage(tool)&&<Quality s={s} page={tool}/>}
    {tool==='ground'&&<GroundPanel s={s} key={s.tab}/> }
    {tool==='access'&&<AccessPanel s={s}/>}
    {tool==='vmd-review'&&<VmdExport s={s}/>}
    {tool==='pending-keys'&&<PendingKeys s={s} key={s.tab}/>}
    {tool==='color-inspector'&&<ColorInspector s={s} key={s.tab+':'+s.quality.profile}/>}
    {tool==='morph-gallery'&&<MorphGallery s={s}/>}
    {tool==='batch'&&<Batch s={s} key={s.tab+s.actor}/>}
    {tool==='collect-assets'&&<CollectAssets s={s} key={s.tab}/>}
    {tool?.startsWith('output-')&&<Output key={s.tab+':'+s.project.active} s={s} tool={tool}/>}
    {tool==='motion'&&s.motion&&<Motion s={s} m={s.motion} key={s.tab}/>}
    {tool?.startsWith('time-')&&<TimePanel s={s} key={tool+s.tab} page={tool.slice(5)}/>}
    {tool?.startsWith('adjust-')&&<AdjustPanel s={s} key={tool+s.tab+s.actor} kind={tool.slice(7)}/>}
    {tool==='paths'&&<PathsPanel s={s} key={s.tab}/>}
    {tool?.startsWith('notes-')&&<Notes s={s} key={s.tab} initial={tool.slice(6)}/>}
    {tool==='assign'&&<Assign s={s} key={s.tab+'-'+s.actor}/>}
    {!detached&&s.modelAdd&&!s.decision&&<ModelAdd key={s.modelAdd.id} data={s.modelAdd} tab={s.tab}/>}
    {!detached&&s.replacement&&<ReviewModel s={s} plan={s.replacement}/>}
    {!detached&&s.pmd&&<Pmd key={s.tab} d={s.pmd} s={s}/>}
    {!detached&&s.recovery&&!s.modelAdd&&!s.decision&&!s.replacement&&!s.pmd&&<Recovery data={s.recovery}/>}
    {!detached&&s.decision&&<SaveDecision key={s.decision.token} s={s} decision={s.decision}/>}
  </>:<div className="loading">M3WE</div>}<Notice/></>
}
if(panelLabel==='output')initOutput()
else{
  createRoot(document.getElementById('root')!).render(<Application/>)
  void boot()
}
window.addEventListener('contextmenu',e=>{if(!(e.target instanceof HTMLInputElement||e.target instanceof HTMLTextAreaElement))e.preventDefault()})
