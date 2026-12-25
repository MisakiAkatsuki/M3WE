import {useState,useEffect} from 'react'
import {getVersion} from '@tauri-apps/api/app'
import {Panel} from './Panel'
import {SearchBox,Switch} from './widgets'
import type {Entry} from './widgets'
import {pane,send,t} from './store'
import type {Workspace} from './store'
import {shortcutName,shortcutSearch} from './platform'
import './guide.css'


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
      <Switch value={s.prefs.mmdKeys?'mmd':'editor'} options={[[ 'editor',t('編集用','Editor')],['mmd',t('MMDに合わせる','MMD keys')]]}
        change={v=>send('shortcuts',{mmd:v==='mmd'})}/>
      <span className="spring"/><span className="faint">{[...matches.values()].reduce((n,v)=>n+v.size,0)} {t('項目','items')}</span>
    </div>
    {s.prefs.mmdKeys&&<p className="faint">{t('MMD操作では0 Fのキーを残します。上書きは可能です。','MMD mode protects keys at frame 0. Overwriting them is allowed.')}</p>}
    <SearchBox label={t('操作名・キーで絞り込み','Filter by command or key')} value={q} change={set} onEmptyEscape={()=>pane.set(null)}/>
    <div className="guide-keys" tabIndex={0}>
      {[...matches].map(([group,items])=><div key={group}><h4>{group}</h4>
        {[...items].map(([label,keys])=><div key={label}><span>{label}</span><span>{keys.map(k=><kbd key={k}>{k}</kbd>)}</span></div>)}</div>)}
      {!matches.size&&<p>{t('一致する操作がありません','No matching commands')}</p>}
    </div>
    <p>{t('入力中は文字の編集が優先されます。選択内容や編集画面によって使える操作が変わります。','Text entry takes priority. Available shortcuts depend on the current selection and editor.')}</p>
  </>
}
function About({s}:{s:Workspace}){
  const [version,set]=useState('')
  useEffect(()=>{void getVersion().then(set).catch(()=>{})},[])
  return <>
    <section><b>M3WE　{version}</b>
      <p>{t('3Dアニメーションの制作と映像の書き出し','3D animation and rendering')}</p>
      <div>{s.info?.gpu}</div>
      <span>{s.info?.backend==='Dx12'?'DirectX 12':s.info?.backend}</span>
    </section>
    <section>
      <b>{t('作品と制作素材','Projects and assets')}</b>
      <p>{t('作品は独自の .m3we 形式で保存します。参照するモデルや音声は、作品と一緒に保管してください。','Save projects as .m3we and keep referenced models and audio with the project.')}</p>
      <p>{t('モデル・モーションごとの利用条件を確認し、作品の公開時には必要なクレジットを記載してください。','Check each asset’s terms of use and provide the required credits when publishing your work.')}</p>
      <button onClick={()=>pane.set('notes-public')}>{t('素材とクレジット','Assets and credits')}</button>
    </section>
  </>
}
function PhysicsHelp({s}:{s:Workspace}){
  return <>
    <p>{t('現在の計算方法','Current solver')}　<b>{s.modern?t('伸びを抑える','Reduced stretch'):t('MMD互換','MMD')}</b></p>
    <section><b>{t('MMD互換','MMD')}</b><p>{t('軽い計算で髪やスカートの動きを確認できます。1ステップに5回、関節と衝突を補正します。','Quickly check hair and clothing with five constraint and collision passes per step.')}</p></section>
    <section><b>{t('伸びを抑える','Reduced stretch')}</b><p>{t('XPBDで関節の伸びを抑え、1ステップに8回補正します。同じモーションでも揺れ方が変わります。','XPBD uses eight passes per step to reduce stretch. The same animation can produce different motion.')}</p></section>
    <section><b>{t('動きを揃えて再生','Repeatable playback')}</b>
      <p>{t('風と重力を調整し、開始位置から動きを確認します。気に入った動きは物理設定で範囲を固定できます。異なるモデルの剛体同士は衝突しません。','Set wind and gravity and play from the start. Bake a range in Physics to keep that motion. Bodies on different models do not collide.')}</p>
    </section>
  </>
}
function Basics(){
  const topics=[
    [t('プロジェクトとシーンを切り替える','Switch projects and scenes'),t('上部のタブで作品を選びます。プレビュー左上の「シーン」と「シーケンス」で編集対象を切り替えます。シーン名を押すと、別のシーンを開いたり、追加・複製・名前の変更をしたりできます。カメラとライトはシーンごとに設定します。','Use the top tabs to switch projects. Choose Scene or Sequence at the top left of the preview. Click the scene name to switch, add, duplicate or rename scenes. Each scene has its own cameras and lights.')],
    [t('シーンをつないで書き出す','Assemble and render a sequence'),t('「シーケンス」を選び、「プロジェクト」からシーンをトラックにドラッグします。区間の両端で長さを、中央で順番を変えられます。区間をダブルクリックすると元のシーンが開きます。シーン名のメニューから、そのシーンを使っている区間に移動できます。書き出す前に「レンダリング」で出力対象を確認してください。','Choose Sequence and drag a scene from Project onto the track. Drag either edge to trim a cut or drag the middle to reorder it. Double-click a cut to edit the source scene. Open the scene name menu to jump to any use of that scene. Check Source in Render before exporting.')],
    [t('区間ごとに色を変える','Adjust a cut'),t('トラックで区間を選び、「区間エフェクト」で調整します。同じシーンを使った別の区間には影響しません。シーンをまたいで文字や補正を重ねるには、シーケンスの「テキスト」「調整レイヤー」を使います。','Select a cut and use Cut effects. Other uses of the scene stay unchanged. Add text or an adjustment layer on the sequence to span several shots.')],
    [t('作品を始める','Start a scene'),t('「ファイル」から作品やモデルを開きます。VMDを使う場合は対象のモデルを選んで読み込み、割り当てを確認します。','Open a project or model in File. Select its model before importing a VMD and review the track mapping.')],
    [t('表示枠で絞り込む','Use display frames'),t('シーン欄でモデルの表示枠を選ぶと、キー一覧も同じ順番に絞り込めます。「枠内選択」は、その枠に含まれるボーンをすべて選びます。','Choose a model display frame in Scene to see its tracks in the key list. Select picks every bone in the frame.')],
    [t('キーを編集する','Edit keys'),t('行を選び、目盛りで時間を移動します。プレビューでボーンを動かして Enter で登録します。キーの周りをドラッグすると、まとめて選択できます。','Choose a track and move the playhead on the ruler. Pose a bone in the viewer and press Enter. Drag a rectangle to select several keys.')],
    [t('動きに緩急をつける','Shape the motion'),t('キーを選び、F3 でグラフに切り替えます。補間パネルで曲線を調整し、もう一度 F3 で一覧に戻ります。','Select keys and press F3 for the graph. Adjust easing in Curves, then press F3 to return to the list.')],
    [t('セリフを合わせる','Time the dialogue'),t('表情編集で空いている区間をドラッグし、読みを入力します。音を選んで開きや閉じ方を調整します。区間を無効にすると、元の動きを確認できます。','Drag an empty range in Expressions and enter a reading. Select a sound to adjust its strength and release. Disable the phrase to check the original motion.')],
    [t('画面を比較する','Compare frames'),t('Shift＋F5 で比較元を記憶し、時間を移動します。F5 を押している間は比較元が見えます。左右に並べるときは「表示」から左右比較を選びます。','Press Shift+F5 to store the reference, then change frames. Hold F5 to see the reference or choose Split comparison in View.')],
    [t('色や光を調整する','Adjust color and light'),t('右上の「コンポジット」で調整レイヤーを追加し、適用先を選びます。「比較」の境界線を左右に動かすと、補正前後を見比べられます。','Open Compositing at the top right, add an adjustment layer and pick its target. Drag the divider in Split view to compare the original and the result.')],
    [t('文字を入れる','Add text'),t('「トラック」で開始位置に移動し、「テキスト」を押します。プロパティで文章や書体を設定し、画面の文字をドラッグして位置を決めます。区間の上の角をドラッグすると、フェードの長さを変えられます。','In Tracks, move to the start frame and choose Text. Enter a caption and choose its font in Properties. Drag the text in the viewer to position it. Drag the upper corners of its clip to fade in or out.')],
    [t('カメラや文字を切り替える','Dissolve between clips'),t('「トラック」でカメラを切り替えるか、テキストや調整レイヤーを「分割」します。境目で「ディゾルブ」を押し、交差する線の左右の端をドラッグして長さを調整します。0 F で瞬時に切り替わります。','Switch cameras in Tracks, or split a text or adjustment layer. Choose Dissolve at the cut, then drag either edge of the transition to set its length. Set it to 0 F for a hard cut.')],
    [t('作品の長さを変える','Change scene length'),t('再生バーの「最終フレーム」を左右にドラッグするか、クリックして数値を入力します。隣のメニューで最後のキーや音声の末尾に合わせられます。Shift＋N は作品の末尾、N は再生範囲の末尾を現在位置に合わせます。','Drag the last frame on the playback bar or click to type a number. Its menu can match the last key or the end of the audio. Shift+N sets the last scene frame at the playhead. N sets only the playback end.')],
    [t('作品を書き出す','Export a scene'),t('目盛りの再生範囲を調整し、出力カメラに切り替えます。「レンダリング」で画像サイズ、フレームレート、マットを設定します。','Adjust the playback range on the ruler and check the output camera. Set image size, frame rate and mattes in Render.')]
  ]
  return <div className="guide-copy">{topics.map(([name,desc])=><section key={name}><b>{name}</b><p>{desc}</p></section>)}</div>
}
export function Guide({s,page,binds}:{s:Workspace,page:string,binds:Map<string,Entry>}){
  return <Panel title={t('ヘルプ','Help')} center width={496}>
    <Switch options={[[ 'guide',t('基本操作','Guide')],['shortcuts',t('ショートカット','Shortcuts')],['solver',t('物理演算','Physics')],['about',t('製品情報','About')]]}
      value={page} change={v=>pane.set('help-'+v)}/>
    {page==='guide'?<Basics/>:page==='solver'?<PhysicsHelp s={s}/>:page==='shortcuts'?<Shortcuts s={s} binds={binds}/>:<About s={s}/>}
  </Panel>
}
