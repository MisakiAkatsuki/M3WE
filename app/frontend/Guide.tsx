import {useState,useEffect} from 'react'
import {getVersion} from '@tauri-apps/api/app'
import {invoke} from '@tauri-apps/api/core'
import {versionLabel} from './version'
import {Dialog} from './Panel'
import {Icon,SearchBox,Switch} from './widgets'
import type {Entry} from './widgets'
import {alertMsg,doc,pane,send,t,countLabel} from './store'
import type {Workspace} from './store'
import {platformLabel,shortcutName,shortcutSearch} from './platform'
import './guide.css'

export async function openHelp(topic:string){
  try{
    await invoke('open_help',{topic,english:doc.get()?.english??false})
  }catch{
    alertMsg.set(t('ブラウザーを開けませんでした。既定のブラウザーの設定を確認してください。','Could not open the link. Check your default browser settings.'))
  }
}

function GuideLink({name,topic}:{name:string,topic:string}){
  const label=topic==='guide'?t('操作ガイドをブラウザーで開く','Open the user guide in your browser'):
    t('操作ガイドで「'+name+'」を開く','Open “'+name+'” in the user guide')
  return <button type="button" role="link" className="guide-link" title={label} aria-label={label}
    onClick={()=>void openHelp(topic)}>{name}<Icon name="pop" size={13}/></button>
}

function Shortcuts({s,binds}:{s:Workspace,binds:Map<string,Entry>}){
  const [q,set]=useState('')
  const matches=new Map<string,Map<string,string[]>>()
  function add(group:string,label:string,binding:string){
    if(![group,label,shortcutSearch(binding)].join(' ').normalize('NFKC').toLowerCase().includes(q.trim().normalize('NFKC').toLowerCase()))return
    if(!matches.has(group))matches.set(group,new Map())
    const rows=matches.get(group)!
    if(!rows.has(label))rows.set(label,[])
    const names=rows.get(label)!,name=shortcutName(binding)
    if(!names.includes(name))names.push(name)
  }
  for(const [key,item] of binds)add(item.group??'',item.label,key)
  add(t('表示','View'),t('押している間だけ比較元を表示','Hold to compare with reference'),'F5')
  add(t('タイムライン','Timeline'),t('時間軸を左右に移動','Scroll horizontally'),t('ホイール','Wheel'))
  add(t('タイムライン','Timeline'),t('時間軸を拡大・縮小','Zoom timeline'),t('Alt＋ホイール','Alt+Wheel'))
  add(t('コンポジット','Compositing'),t('選択レイヤーの前のキーへ','Previous key on the selected layer'),'J')
  add(t('コンポジット','Compositing'),t('選択レイヤーの次のキーへ','Next key on the selected layer'),'K')
  add(t('グラフ','Graph'),t('縦軸を拡大・縮小','Zoom vertically'),t('Shift＋ホイール','Shift+Wheel'))
  add(t('キー一覧','Keys'),t('行の全キーを選択','Select row keys'),t('行名を右クリック','Right-click track'))
  add(t('キー一覧','Keys'),t('行を追加・解除','Toggle row keys'),t('Shift＋右クリック','Shift+right-click'))
  add(t('タイムライン','Timeline'),t('行を上下にスクロール','Scroll tracks'),t('Shift＋ホイール','Shift+Wheel'))
  add(t('表情編集','Expressions'),t('口パクの仕切りを範囲選択','Select several sound boundaries'),t('Shift＋ドラッグ','Shift+Drag'))
  add(t('グラフ','Graph'),t('選択したキーの時刻を移動','Move selected keys in time'),t('横ドラッグ','Drag horizontally'))
  add(t('グラフ','Graph'),t('つかんだ軸の値をまとめて調整','Adjust values on the grabbed axis'),t('縦ドラッグ','Drag vertically'))
  add(t('グラフ','Graph'),t('選択から外す','Subtract from selection'),t('Ctrl＋Shift＋ドラッグ','Ctrl+Shift+drag'))
  add(t('操作ビュー','Work view'),t('視点を回転','Orbit'),t('右ドラッグ','Right drag'))
  add(t('操作ビュー','Work view'),t('平行移動','Pan'),t('中ドラッグ','Middle drag'))
  return <>
    <div className="strip">
      <span>{t('キー設定','Key bindings')}</span>
      <Switch label={t('キー設定','Key bindings')} value={s.prefs.mmdKeys?'mmd':'editor'} options={[[ 'editor','M3WE'],['mmd','MMD']]}
        change={v=>send('shortcuts',{mmd:v==='mmd'})}/>
      <span className="spring"/><span className="faint">{countLabel([...matches.values()].reduce((n,v)=>n+v.size,0),'項目','item')}</span>
    </div>
    <div className="binding-summary" aria-live="polite">
      {s.prefs.mmdKeys?
        t('Pで再生と停止を切り替えます。Zで移動、Xで回転に切り替え、Sで未登録のボーンを選択できます。','Press P to play or stop, Z to move, X to rotate, or S to select bones with pending edits.'):
        t('Spaceで再生と停止を切り替えます。Gで移動、Rで回転に切り替え、Sでキーを登録できます。','Press Space to play or stop, G to move, R to rotate, or S to set a key.')}
      <div className="faint">{s.prefs.mmdKeys?
        t('Rでボーンの一括補正を開き、Hで全表情を登録できます。JとKでフレーム列の削除を開きます。0 Fのキーは上書きできますが、削除はできません。','Press R for bone adjustments, H to key all morphs, or J or K to open Remove frames. You can overwrite keys at frame 0 but cannot delete them.'):
        t('J・K で前後のキーやカットに移動できます。','Use J and K to jump to the previous or next key or cut.')}</div>
    </div>
    <SearchBox label={t('操作名・キーで絞り込み','Filter by command or key')} value={q} change={set} onEmptyEscape={()=>pane.set(null)}/>
    <div className="guide-keys" tabIndex={0}>
      {[...matches].map(([group,items])=><div key={group}><h4>{group}</h4>
        {[...items].map(([label,keys])=><div key={label}><span>{label}</span><span>{keys.map(k=><kbd key={k}>{k}</kbd>)}</span></div>)}</div>)}
      {!matches.size&&<p>{t('一致する操作がありません','No matching commands')}</p>}
    </div>
  </>
}
function About({s}:{s:Workspace}){
  const [version,set]=useState('')
  useEffect(()=>{void getVersion().then(set).catch(()=>{})},[])
  const backend=s.info?.backend
  return <Dialog title={t('M3WEについて','About M3WE')} width={392}>
    <dl className="about-info">
      <dt>{t('バージョン','Version')}</dt><dd>{versionLabel(version)}</dd>
      {s.info?.gpu&&<><dt>GPU</dt><dd>{s.info.gpu}</dd></>}
      {backend&&<><dt>{t('描画API','Graphics API')}</dt><dd>{backend==='Dx12'?'DirectX 12':backend}</dd></>}
    </dl>
    <div className="about-actions"><button className="prominent" data-dialog-default onClick={()=>pane.set(null)}>OK</button></div>
  </Dialog>
}

function Basics(){
  const [query,search]=useState('')
  const groups:[string,[name:string,detail:string,topic?:string][]][]=[
    [t('作品と素材','Projects and assets'),[
      [t('モデルを追加','Add a model'),t('「シーン」→「モデルを追加」で PMX または PMD を選び、プレビューを確認して「追加」を押します。','Choose Scene → Add model, select a PMX or PMD file, check the preview and click Add.'),'model'],
      [t('モーションを読み込む','Import a motion'),t('モデルを選び、「モーション」→「モーションを読み込む（VMD）」または Ctrl＋I でファイルを開きます。対象モデルでVMDを再生し、スライダーで動きを確認します。「読み込む」で適用し、「キャンセル」で取り消せます。','Select a model and choose Motion → Import motion (VMD), or press Ctrl+I. Play the VMD on the target model or scrub through it. Choose Import to apply it or Cancel to discard it.'),'motion'],
      [t('歌唱データから口パクを作る','Create lip sync from a vocal track'),t('「表情」→「歌唱データを読み込む」で VOCALOID（VSQ・VSQX・VPR・VPRX）、UTAU（UST）、OpenUtau（USTX）、Synthesizer V（SVP）、VOICEVOX（VVPROJ）、歌詞付きの MusicXML（XML・MXL）を開けます。セリフ一覧でモデルと歌唱トラックを選び、「最初の音」か「曲の先頭」を現在位置に合わせて「口パクを配置」を押します。歌声の音声は別途読み込んでください。','Choose Expressions → Import vocal track for VOCALOID (VSQ, VSQX, VPR, VPRX), UTAU (UST), OpenUtau (USTX), Synthesizer V (SVP), VOICEVOX (VVPROJ) or MusicXML (XML, MXL) with lyrics. In Dialogue, select a model and track. Align the first note or the song start to the playhead and click Insert lip sync. Load the audio separately.'),'vocaloid'],
      [t('VOICEVOXのセリフから口パクを作る','Create lip sync from VOICEVOX speech'),t('「表情」→「VOICEVOXデータから口パクを作成」で LAB を選ぶと口パクだけを作成します。音声も配置する場合は同名の WAV を選びます。同名の TXT があれば字幕も追加できます。VVPROJ を開いた場合はセリフ一覧でトーク全体または個別のセリフを選び、「口パクを配置」を押します。','Choose Expressions → Create lip sync from VOICEVOX. Select a LAB file for lip sync alone or its matching WAV to include audio. A matching TXT can supply subtitles. For a VVPROJ file, select all talk lines or an individual line in Dialogue and click Insert lip sync.')],
      [t('作品を保存','Save a project'),t('Ctrl＋S で作品を .m3we に保存します。モデルや音声は元のファイルを参照するため、作品と一緒に保管してください。','Press Ctrl+S to save a .m3we project. Keep the original model and audio files with it so they remain available.'),'save'],
      [t('作品のサムネイルを選ぶ','Choose a project thumbnail'),t('「環境設定」→「ファイルと保存」で、保存時のフレーム、作品ごとの代表フレーム、最大4シーンの一覧から選びます。画像を含めずに渡すには、サムネイルをオフにして保存し直します。','In Preferences → Files & Saving, choose the current frame, a cover frame for this project, or a grid of up to four scenes. To share a file without a thumbnail, turn it off and save again.'),'save'],
      [t('保存した時点に戻る','Recover a project'),t('「ファイル」→「保存履歴と復旧」で日時を選び、「コピーを開く」を押します。元の作品を残すには、内容を確認した後、別の名前で保存してください。','Choose File → Save history and recovery, select a date and time, then click Open copy. Review the result and save it under a new name to keep the original.'),'history'],
      [t('テクスチャを再読み込み','Reload textures'),t('外部で編集した画像を保存し、「シーン」→「すべてのテクスチャを再読み込み」を選びます。読み込めない画像がある場合は、再読み込み前の表示が保たれます。','Save the edited images, then choose Scene → Reload all textures. If any image fails to load, the scene keeps its previous textures.'),'textures'],
      [t('使用素材を調べる','Find scene assets'),t('シーンを開き、「ファイル」→「作品の情報」→「使用素材の一覧」を選びます。名前で検索し、素材を選ぶと詳細を確認できます。','Open a scene and choose File → Project information → Scene assets. Search by name and select an asset to see its details.')],
      [t('クレジットを作る','Credit the creators'),t('「ファイル」→「作品の情報」→「クレジットを編集」で「素材名を挿入」を押し、作者名を書き足します。「反映」を押すと作品に残せます。別のファイルにするには「テキストで保存」を選びます。','Choose File → Project information → Edit credits, click Insert names and add the creators’ names. Click Apply to keep the credits in the project. Choose Save as text to create a separate file.')]
    ]],
    [t('タイムライン','Timeline'),[
      [t('ズームと横移動','Zoom and scroll'),t('「−」と「＋」の間のつまみで拡大・縮小できます。「表示範囲」の帯は中央をドラッグすると左右に移動し、両端で幅を調整できます。Shift＋Home で全体表示に戻ります。','Drag the zoom slider between − and +. Drag the middle of the Visible range bar to scroll or either end to resize the view. Press Shift+Home to show the full timeline.'),'range'],
      [t('再生範囲を決める','Set the playback range'),t('目盛りの下の帯で、再生する区間を指定します。両端で開始と終了を変え、中央で区間ごと移動できます。','Use the strip under the time ruler. Drag its ends to set the in and out points or its middle to move the entire range.'),'range'],
      [t('再生の開始位置と停止後の動作','Playback start and stop'),t('「再生」→「現在位置を再生の起点にする」をオンにすると、範囲内では現在位置から再生できます。範囲外と末尾では先頭から再生します。「停止した位置を保持」をオフにすると、停止時に再生前の位置に戻ります。','Enable Playback → Start at playhead to start inside the range. At the end or outside the range, playback starts at the beginning of the range. Turn off Stay at stop position to restore the previous playhead position when you stop.'),'range'],
      [t('シーンの長さを変える','Change scene length'),t('「最終フレーム」をドラッグするか、クリックして数値を入力します。Shift＋N で現在のフレームを末尾にできます。','Drag Last frame or click it to type a value. Press Shift+N to end the scene at the playhead.'),'range'],
      [t('キーを登録・選択','Set and select keys'),t('目盛りをクリックして時刻を決めます。ボーンを動かし、Enterでキーを登録します。複数のキーを選ぶには、空いている場所からドラッグして囲みます。','Click the ruler to set the time. Pose a bone and press Enter to set a key. Drag from an empty area to select several keys.'),'move-keys'],
      [t('未登録の変更を確認','Review pending changes'),t('「自動キー」がオフのときは「タイムライン」→「未登録の変更を確認」で変更前後の値を見比べられます。「選択分を登録」または「選択分を破棄」を選ぶと、チェックを付けた行だけが対象になります。','When Auto key is off, choose Timeline → Review pending changes to compare values. Key selected and Discard selected affect only the rows you check.'),'pending'],
      [t('未登録の変更をまとめて登録','Key all pending edits'),t('シーン内の全モデルとアクセサリの変更を登録するには、Ctrl＋Enterを押します。ボーンだけを選ぶ場合は「キー登録」横のメニューから「未登録のボーンを選択」を選び、対象を確認してから登録します。','Press Ctrl+Enter to key pending changes for all models and accessories in the scene. To review just the bones of the active model, choose Select pending bones from the menu next to the key button. Check the selection before setting keys.'),'multiple'],
      [t('全表情の登録とリセット','Key or reset all morphs'),t('モデルを選び、「表情」→「全表情を登録」で現在の強さをまとめて記録できます。「全表情をリセット」で強さをゼロにした直後は「表情のリセットを取り消す」で戻せます。','Select a model and choose Expressions → Key all morphs to record its current weights. Reset all morphs sets them to zero. Choose Undo morph reset immediately afterwards to restore them.'),'all-morphs'],
      [t('MMDのキー設定','MMD shortcuts'),t('F2でMMDのキー設定に切り替えると、Sで未登録のボーンを選択し、Hで全表情を登録できます。Rで「ボーンの一括補正」が開きます。M3WEのキー設定ではSでキーを登録します。','Press F2 and select the MMD shortcuts. Use S to select pending bones, H to key all morphs and R to open Adjust bones. With the M3WE shortcuts, S sets a key.'),'shortcuts'],
      [t('操作ビューでボーンを選ぶ','Pick bones in the work view'),platformLabel(t('「ボーン選択」で関節の印や線をクリックします。Shift＋クリックで選択を追加・解除でき、ドラッグで囲むとまとめて選べます。重なった場所は繰り返しクリックするか、Alt＋クリックで名前を選べます。','In Select bones mode, click a joint or link. Shift+click toggles a bone. Drag a box to select several. Click repeatedly to cycle through overlapping bones or Alt+click to pick by name.')),'bones'],
      [t('ボーンの見分け方','Bone markers'),t('移動できるボーンは四角、IKで連動する関節は黄色の丸で表示されます。選択したボーンはオレンジになります。','Squares mark movable bones. Yellow circles mark joints in an IK chain. Selected bones are orange.'),'bones'],
      [t('ボーンの表示と操作','Show and pose bones'),t('「すべて」では補助ボーンや末端も選べます。「操作用ボーンのみ」に切り替えると、補助ボーンは選択からも外れます。選択後に「移動」「回転」で軸を表示できます。操作ビューの何もない場所をダブルクリックすると、選択を保ったままボーンと軸の表示が切り替わります。','All includes helper bones and end points. Controls only hides and deselects helpers. Choose Move or Rotate to show the axes. Double-click the background to switch between the skeleton and the axes without losing the selection.'),'pose'],
      [t('ボーンを絞り込む','Filter bones'),t('シーンパネルで表示枠を選ぶと、キー一覧の行を絞り込めます。「枠内選択」で枠内のボーンをまとめて選べます。','Choose a display frame in the Scene panel to filter the key list. Use Select to pick all bones in that frame.'),'bones'],
      [t('補間を調整','Adjust easing'),t('キーを選んでF3を押すと、グラフが開きます。「補間」で曲線を調整し、もう一度F3を押すとキー一覧に戻ります。','Select keys and press F3 to open the graph. Edit the curve in the interpolation panel, then press F3 to return to Keys.'),'curves'],
      [t('口パクを作る','Edit lip sync'),t('「表情編集」で空いている範囲をドラッグし、読みを入力します。音を選ぶと、口の開きや閉じ方を調整できます。','In Expressions, drag across an empty range and enter the phonetic reading. Select a sound to adjust how the mouth opens and closes.'),'dialogue'],
      [t('物理演算がオンのキーを選択','Select keys with physics on'),t('対象のモデルを選び、「物理演算」→「剛体・物理キー」を開きます。「物理キーの一括変更」で「物理演算がオンのキーを選択」を押すと、全区間から該当するキーを選べます。','Select a model and choose Physics → Bodies and physics keys. Under Batch edit physics keys, click Select keys with physics on to select matching keys across the entire scene.'),'physics-keys'],
      [t('髪や衣装の揺れを固定','Bake hair and clothing motion'),t('「物理演算」→「物理設定・範囲の固定」で開始と終了を指定し、「計算して固定」を押します。別のモデル同士は衝突しません。','Choose Physics → Settings and baking. Set the start and end frames and click Bake range. Collisions apply within each model.'),'physics']
    ]],
    [t('シーンとシーケンス','Scenes and sequences'),[
      [t('編集するシーンを選ぶ','Choose a scene'),t('プレビューの「シーン」でシーン名をクリックすると、シーンの切り替え、追加、複製、名前の変更ができます。カメラとライトはシーンごとに設定できます。','Choose Scene above the preview. Click the name to switch, add, duplicate or rename scenes. Each scene has its own cameras and lights.'),'cuts'],
      [t('モーションをトレースする','Trace motion'),t('「表示」→「操作ビューの背景」で「画像・動画」を選び、位置や不透明度を調整できます。動画の「現在位置」を押すと、そのフレームから動画が始まります。トレース素材は書き出しに含まれません。「出力と同じ」で出力用の背景に戻せます。','Choose View → Work view background → Image or video. Adjust the position and opacity. For videos, choose Here to start at the current frame. Tracing media is excluded from exports. Choose Match output to see the scene background again.'),'reference'],
      [t('シーンをつなぐ','Arrange scenes'),t('「シーケンス」で「プロジェクト」からシーンをトラックへドラッグします。カットの両端で長さを、中央で位置を変えられます。ダブルクリックで元のシーンを開けます。','Choose Sequence and drag a scene from Project to a track. Drag the ends to trim it or the middle to move it. Double-click to edit the source scene.'),'sequence'],
      [t('文字を入れる','Add text'),t('「トラック」で開始位置を選び、「テキスト」を押します。プロパティで文字と書体を設定し、プレビュー上で位置を調整できます。','In Tracks, move to the first frame of the title and choose Text. Enter the text and choose a font in Properties, then drag the title in the preview.'),'text'],
      [t('ディゾルブを調整','Adjust a dissolve'),t('カメラの切り替え位置やレイヤーの分割位置で「ディゾルブ」を選び、交差する線の端をドラッグします。長さを0 Fにすると、一瞬で切り替わります。','Choose Dissolve at a camera cut or a layer split and drag the ends of the crossing lines. Use 0 F for an instant cut.'),'cameras'],
      [t('色や光を調整','Adjust color and light'),t('「コンポジット」で調整レイヤーを加えて適用先を選びます。シーケンスの一部だけにかける場合は、カットを選び「カットエフェクト」で調整します。','Add an adjustment layer in Compositing and choose its target. To affect just one cut, select it in the sequence and use Cut effects.'),'color'],
      [t('フレームを比較','Compare frames'),t('Shift＋F5 で比較元を記憶し、別のフレームで F5 を押し続けると比較元が表示されます。「表示」→「画像比較」→「左右比較」で並べて確認できます。','Press Shift+F5 to remember a frame. Move to another frame and hold F5 to see the reference, or use View → Frame comparison → Split comparison.'),'color']
    ]],
    [t('書き出し','Export'),[
      [t('動画・画像連番','Movie or image sequence'),t('出力するシーンかシーケンスを開き、「書き出し」→「レンダリング」または Ctrl＋M で設定を開きます。形式、フレーム範囲、サイズを確認して「レンダリング開始」を押します。','Open the scene or sequence to export and choose Export → Render, or press Ctrl+M. Check the format, frame range and size, then click Start render.'),'render'],
      [t('現在のフレーム','Current frame'),t('現在の画像を出力サイズでコピーするにはShift＋F12を押します。「書き出し」→「PNG保存」でファイル名を指定できます。F12を押すと前回のフォルダーに保存します。','Press Shift+F12 to copy the frame at the output size. Choose Export → Save PNG to specify a file name. Press F12 to save in the last folder.'),'png']
    ]],
    [t('M3WEの更新','M3WE updates'),[
      [t('更新を確認','Check for updates'),t('「ヘルプ」→「更新を確認…」で、未適用の更新内容を確認できます。最新版では、最近の変更点を最大5版分表示します。初期設定では、前回の確認から24時間以上たっていれば起動時にも確認します。','Choose Help → Check for updates… to see what’s new in pending updates. If you’re up to date, you can review the last five releases. By default, M3WE also checks at startup if at least 24 hours have passed since the last check.'),'updates'],
      [t('更新をインストール','Install an update'),t('「ダウンロード」を押し、検証が終わったら作品をすべて保存します。ほかのM3WEと連携中のAfter Effectsを閉じ、「再起動して更新」を押します。After Effects用プラグインは個別に更新してください。','Click Download. Once M3WE has verified the file, save your projects and close other copies of M3WE and any linked After Effects sessions. Select Restart and update. Update After Effects plug-ins separately.'),'updates']
    ]]
  ]
  const words=query.normalize('NFKC').trim().toLowerCase().split(/\s+/)
  const filtered=groups.map(([title,rows])=>({title,rows:rows.filter(([name,detail])=>{
    const text=[title,name,detail].join(' ').normalize('NFKC').toLowerCase()
    return words.every(word=>text.includes(word))
  })})).filter(group=>group.rows.length)
  return <>
    <div className="strip">
      <SearchBox label={t('使い方を検索','Search help')} value={query} change={search} onEmptyEscape={()=>pane.set(null)}/>
      <GuideLink name={t('操作ガイド','User Guide')} topic="guide"/>
    </div>
    <div className="guide-copy" key={query} tabIndex={0}>
      {filtered.map(({title,rows})=><div key={title}><h4>{title}</h4><dl>
        {rows.map(([name,detail,topic])=><div key={name}>
          <dt>{topic?<GuideLink name={name} topic={topic}/>:name}</dt><dd>{detail}</dd>
        </div>)}
      </dl></div>)}
      {!filtered.length&&<p>{t('一致する項目がありません。','No matching topics.')}</p>}
    </div>
  </>
}

export function Guide({s,page,binds}:{s:Workspace,page:string,binds:Map<string,Entry>}){
  if(page==='about')return <About s={s}/>
  return <Dialog title={t('M3WE ヘルプ','M3WE Help')} width={528} tabs={{
    prefix:'help',value:page,options:[['guide',t('クイックヘルプ','Quick Help')],['shortcuts',t('ショートカット','Shortcuts')]],
    change:value=>pane.set('help-'+value)
  }}>
    {page==='shortcuts'?<Shortcuts s={s} binds={binds}/>:<Basics/>}
  </Dialog>
}
