// Executed in the native editor (WebView2 or WKWebView). The runner
// creates all fixtures in its temporary profile. Never load external assets.
void (async()=>{
  const {invoke}=window.__TAURI_INTERNALS__
  const emit=(event,payload)=>invoke('plugin:event|emit',{event,payload})
  const action=(op,args={})=>invoke('perform',{tab:null,basis:null,action:{op,...args}})
  const state=()=>action('state')
  const get=selector=>document.querySelector(selector)
  const all=selector=>Array.from(document.querySelectorAll(selector))
  const expect=(ok,label)=>{if(!ok)throw Error(label)}
  const wait=async(label,check)=>{
    const deadline=performance.now()+8000
    do {
      const result=await check()
      if(result)return result
      await new Promise(resolve=>setTimeout(resolve,40))
    }while(performance.now()<deadline)
    throw Error('Timed out: '+label)
  }
  const key=(el,key,extra={})=>el.dispatchEvent(new KeyboardEvent('keydown',{key,bubbles:true,cancelable:true,...extra}))
  const onScreen=node=>{
    const r=node.getBoundingClientRect()
    return r.width>0&&r.height>0&&r.top>=0&&r.left>=0&&r.right<=innerWidth+1&&r.bottom<=innerHeight+1&&
      node.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2))
  }
  const atFrame=s=>[...s.rows,...s.events.rows].filter(row=>row.frames.includes(455)).map(r=>r.name).sort()
  const scope=async sequence=>{
    const s=await state()
    return (s.project.active===0)===sequence&&s.tick.at===455&&
      get(sequence?'.scope-switch button:last-child[aria-pressed=true]':'.scope-switch button:first-child[aria-pressed=true]')
  }
  let step='load'
  try{
    await wait(step,async()=>get('.scope-switch')&&get('.timeline')&&!(await state()).busy.opens)
    const start=await state()
    expect(!start.startScreen&&start.tabs.length===1&&!start.actors.length,'Expected one blank project')
    // Prepare a realistic timeline using the same IPC as the normal length field.
    await action('length',{end:720})
    await action('seek',{frame:455})
    await emit('workspace',await state())
    await wait('visible 455F',()=>get('.frame-readouts .time input')?.value==='455')

    step='preferences'
    const openPreferences=async()=>{
      key(document.body,',',/Mac/.test(navigator.platform)?{metaKey:true}:{ctrlKey:true})
      return wait(step,()=>get('dialog.preferences:modal'))
    }
    const panel=await openPreferences()
    const prefTab=id=>get('#pref-'+id)
    const choices=()=>all('.pref-choice input[name=thumbnail]')
    const toggle=()=>get('.pref-main [role=switch]')
    const setMode=async mode=>{
      const input=choices().find(input=>input.value===mode)
      input.click()
      await wait('choose '+mode,()=>input.checked)
    }
    expect(panel.getAttribute('aria-label')===(start.english?'Preferences':'環境設定'),'Preferences not localized')
    expect(all('.preferences [role=tab]').length===6&&document.activeElement===prefTab('save'),'Preferences navigation')
    expect(toggle().checked&&choices().length===3&&choices()[0].checked&&
      all('svg.pref-picture').every(onScreen),'Default thumbnail choices')
    await setMode('cover')
    const pin=await wait('pin button',()=>get('.pref-cover button'))
    pin.click()
    await wait('pending cover',()=>get('.pref-cover span').textContent.includes('455 F'))
    panel.querySelector('.tool-actions button').click()
    await wait('cancel preferences',()=>!panel.isConnected)
    const cancelled=await state()
    expect(!cancelled.project.cover&&cancelled.prefs.thumbnail.mode==='current','Cancel changed project or settings')
    const prefs=await openPreferences()
    key(document.activeElement,'ArrowDown')
    await wait('updates page',()=>get('#pref-panel')?.getAttribute('aria-labelledby')==='pref-update')
    for(const id of ['general','look','input','preview','save']){
      prefTab(id).click()
      await wait('preferences page '+id,()=>get('#pref-panel')?.getAttribute('aria-labelledby')==='pref-'+id)
      expect(get('#pref-panel').scrollWidth<=get('#pref-panel').clientWidth+1,'Horizontal overflow on '+id)
    }
    await setMode('scenes')
    toggle().click()
    await wait('disabled preview',()=>get('.pref-none')&&!choices().length)
    prefs.querySelector('.tool-actions .prominent').click()
    await wait('commit preferences',()=>!prefs.isConnected)
    const changed=await state()
    expect(!changed.prefs.thumbnail.enabled&&changed.prefs.thumbnail.mode==='scenes','Preferences not applied')
    expect(!changed.project.cover&&changed.tick.at===455,'Preferences moved playhead or changed cover')
    const again=await openPreferences()
    expect(!toggle().checked,'Thumbnail setting was lost')
    toggle().click()
    await wait('restore choices',()=>choices()[2]?.checked)
    await setMode('current')
    again.querySelector('.tool-actions .prominent').click()
    await wait('restore preferences',()=>!again.isConnected)

    step='narrow toolbar'
    expect(innerWidth<=1280,'Test requires a narrow window')
    const ranges=all('.timeline-navigation .range input')
    const zoom=all('.timeline-navigation .tl-group:last-child button')
    const captures=all('.viewer-captures button')
    expect(ranges.length===2&&zoom.length===3&&captures.length>=2,'Range, zoom and capture controls must be present')
    await wait(step,()=>[...ranges,...zoom,...captures].every(onScreen))

    step='render tabs'
    get('.render-launch').click()
    const first=await wait(step,()=>get('.render-modes [role=tab][aria-selected=true]'))
    first.focus()
    key(first,'ArrowRight')
    await wait('render tab selection',()=>get('.render-modes [aria-selected=true]')!==first&&document.activeElement?.matches('.render-modes [aria-selected=true]'))
    key(document.activeElement,'Escape')
    await wait('render focus return',()=>!get('#render-panel')&&document.activeElement===get('.render-launch'))
    expect((await state()).tick.at===455,'Render tabs moved the playhead')

    step='fixed help dialog'
    const helpOpener=document.activeElement
    key(helpOpener,'F1')
    const help=await wait(step,()=>get('dialog:modal [role=tab][aria-selected=true]')?.closest('dialog'))
    const rect=help.getBoundingClientRect()
    expect(Math.abs(rect.left+rect.right-innerWidth)<2&&Math.abs(rect.top+rect.bottom-innerHeight)<2,'Help is not centered')
    expect(help.contains(document.activeElement),'Help did not take focus')
    const guide=help.querySelector('.strip [role=link]')
    expect(guide?.textContent===(start.english?'User Guide':'操作ガイド'),'Guide link is missing')
    const links=[...help.querySelectorAll('.guide-copy [role=link]')]
    for(const topic of (start.english?['Adjust easing','Edit lip sync']:['補間を調整','口パクを作る'])){
      expect(links.some(link=>link.textContent===topic&&link.getAttribute('aria-label')?.includes(topic)),'Missing guide link: '+topic)
    }
    const modelLink=links.find(link=>link.textContent===(start.english?'Add a model':'モデルを追加'))
    const labelRange=document.createRange()
    labelRange.selectNodeContents(modelLink.firstChild)
    const labelRect=labelRange.getBoundingClientRect()
    const arrow=modelLink.querySelector('svg').getBoundingClientRect()
    expect(arrow.left>=labelRect.right-1&&arrow.top<labelRect.bottom&&arrow.bottom>labelRect.top,'Guide arrow wrapped below the label')
    helpOpener.focus()
    expect(help.contains(document.activeElement),'Focus left the modal dialog')
    const closeHelp=help.querySelector('header button')
    closeHelp.focus()
    key(closeHelp,'Tab',{shiftKey:true})
    expect(help.contains(document.activeElement)&&document.activeElement!==closeHelp,'Shift+Tab did not wrap')
    key(document.activeElement,'Tab')
    expect(document.activeElement===closeHelp,'Tab did not wrap')
    help.dispatchEvent(new Event('cancel',{cancelable:true}))
    await wait('help focus return',()=>!help.isConnected&&document.activeElement===helpOpener)
    expect((await state()).tick.at===455,'Opening help moved the playhead')

    step='find commands'
    const findCommands=async()=>{
      key(document.body,'p',/Mac/.test(navigator.platform)?{metaKey:true}:{ctrlKey:true})
      return wait('command search',()=>get('.palette input[aria-controls=commands]'))
    }
    const query=async(input,text,expected)=>{
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(input,text)
      input.dispatchEvent(new Event('input',{bubbles:true}))
      await wait('search: '+text,()=>{
        const item=get('#commands [aria-selected=true]')
        return item&&!item.disabled&&expected.test(item.textContent)
      })
    }
    const search=await findCommands()
    for(const [text,pattern] of [
      ['環境設定',/環境設定|Preferences/],['thumbnail',/環境設定|Preferences/],['サムネイル',/環境設定|Preferences/],
      ['VMD',/モーションを読み込む|Import motion/],['.vpd',/ポーズを読み込む|Import pose/],
      ['ＷＡＶ',/音声を読み込む|Open audio/],['口パク',/口パクを編集|Edit lip sync/i],['自動キー',/自動キー|Auto key/],
      ['lip sync',/口パクを編集|Edit lip sync/i],['口パク　読込',/歌唱データ|Import vocal track/],
      ['lip sync import',/歌唱データ|Import vocal track/],['歌唱データ',/歌唱データ|Import vocal track/],
      ['キー設定',/ショートカット|shortcuts/i],['モーション　読込',/モーションを読み込む|Import motion/],
      ['import motion',/モーションを読み込む|Import motion/],
      ['.VSQX',/歌唱データ|Import vocal track/],
      ['VPR',/歌唱データ|Import vocal track/],['.vprx',/歌唱データ|Import vocal track/],
      ['.ust',/歌唱データ|Import vocal track/],['.ustx',/歌唱データ|Import vocal track/],
      ['OpenUtau',/歌唱データ|Import vocal track/],
      ['.svp',/歌唱データ|Import vocal track/],['MusicXML',/歌唱データ|Import vocal track/],
      ['.mxl',/歌唱データ|Import vocal track/],['.vvproj',/VOICEVOX|歌唱データ|Import vocal track/],
      ['VOICEVOX',/VOICEVOX/],['.lab',/VOICEVOX/],
      ['カメラ 統合',/カメラを統合してVMD|Combined camera VMD/],['combined camera',/カメラを統合してVMD|Combined camera VMD/],
      ['クイックヘルプ',/クイックヘルプ|Quick Help/],['manual',/操作ガイド|User Guide/],
      ['公式サイト',/M3WE公式サイト|M3WE Website/],['GitHub',/GitHub/],
    ])await query(search,text,pattern)
    key(search,'Escape')
    await wait(step,()=>!get('.palette'))
    expect((await state()).tick.at===455,'Searching moved the playhead')

    step='switch shortcuts'
    key(document.body,'F2')
    const switcher=await wait(step,()=>get('dialog:modal .strip .switch'))
    const options=switcher.querySelectorAll('button')
    expect(options.length===2&&options[1].textContent==='MMD','MMD key bindings unavailable')
    for(const mmd of [!start.prefs.mmdKeys,start.prefs.mmdKeys]){
      options[Number(mmd)].click()
      await wait(step,async()=>{
        const s=await state()
        return s.prefs.mmdKeys===mmd&&s.flags.manual===start.flags.manual&&s.tick.at===455&&
          get('.binding-summary')?.textContent.includes(mmd?'Z':'Space')
      })
    }
    switcher.closest('dialog').dispatchEvent(new Event('cancel',{cancelable:true}))
    await wait(step,()=>!get('.binding-summary'))

    step='browse and open sequence'
    const [scene,sequence]=all('.scope-switch button')
    scene.focus()
    key(scene,'ArrowRight',{isComposing:true})
    expect(document.activeElement===scene,'IME input moved focus')
    key(scene,'ArrowRight')
    expect(document.activeElement===sequence&&await scope(false),'Browsing moved the playhead or changed scope')
    key(sequence,'Escape')
    expect(document.activeElement===scene,'Esc did not return to the current item')
    sequence.click()
    await wait('sequence at 455F',()=>scope(true))
    const details=await wait('scene summary',()=>get('.project-details .scene-summary'))
    const row=(await state()).project.scenes[0]
    const camera=start.english?row.cameras+(row.cameras===1?' camera':' cameras'):'カメラ '+row.cameras
    expect(row.cameras===1&&details.children[1].textContent===camera,'Unexpected camera count')
    expect(details.children[0].textContent.includes(String(row.models))&&
      details.children[2].textContent===(start.english?(row.audio?'Audio':'No audio'):(row.audio?'音声あり':'音声なし')),'Scene summary mismatch')
    const cutSearch=await findCommands()
    if(!start.english)await query(cutSearch,'区間を分割',/カットを分割/)
    await query(cutSearch,start.english?'Split scene cut':'カットを分割',/カットを分割|Split scene cut/)
    expect(!get('#commands [aria-selected=true]').disabled,'Cannot split an interior frame')
    key(cutSearch,'Escape')
    await wait('dismiss cut search',()=>!get('.palette'))
    step='split and show cut list'
    const split=all('.tl-tools button').find(b=>b.title===(start.english?'Split scene at playhead':'現在位置でカットを分割'))
    expect(split&&!split.disabled,'Split unavailable at 455F')
    split.click()
    await wait('two cuts',async()=>(await state()).project.cuts.length===2)
    get('.cut-view button:last-child').click()
    const tiles=()=>all('.cut-tile')
    await wait('two visible thumbnails',()=>tiles().length===2&&tiles().every(b=>onScreen(b)&&b.querySelector('img')?.naturalWidth>0))
    const [left,right]=tiles()
    expect(left.textContent.includes('455 F')&&right.textContent.includes('266 F'),'Unexpected cut durations')
    const frameBox=get('.cut-frame input')
    expect(frameBox.value==='455'&&onScreen(frameBox),'Missing source frame control')
    step='choose a source frame'
    frameBox.focus()
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(frameBox,'466')
    frameBox.dispatchEvent(new Event('input',{bubbles:true}))
    key(frameBox,'Enter')
    await wait(step,()=>right.dataset.frame==='466'&&right.querySelector('img')?.naturalWidth>0)
    step='reorder from cut list'
    const pointer=(el,type,at,ratio)=>{
      const rect=at.getBoundingClientRect()
      el.dispatchEvent(new PointerEvent(type,{pointerId:7,pointerType:'mouse',button:0,bubbles:true,cancelable:true,
        clientX:rect.left+rect.width*ratio,clientY:rect.top+rect.height/2}))
    }
    pointer(right,'pointerdown',right,.5)
    pointer(left,'pointermove',left,.2)
    await wait('insertion marker',()=>get('.cut-insert'))
    pointer(left,'pointerup',left,.2)
    await wait(step,()=>tiles()[0]===right&&right.dataset.frame==='466'&&!get('.cut-insert'))
    step='jump from thumbnail to cut start'
    left.dispatchEvent(new MouseEvent('dblclick',{bubbles:true,cancelable:true,detail:2}))
    await wait(step,async()=>get('.cut-view button:first-child[aria-pressed=true]')&&
      (await state()).tick.at===266&&get('.assembly-cut[data-selected=true]')?.dataset.cut===left.dataset.id)
    for(let i=0;i<3;i++)await action('undo')
    await emit('workspace',await state())
    await wait('restore original cut',async()=>await scope(true)&&(await state()).project.cuts.length===1)
    get('.scope-switch button:first-child').click()
    await wait('scene at 455F',()=>scope(false))

    step='fit the compositing timeline without slider focus'
    const playback=(await state()).range
    get('.comp-toggle button:last-child').click()
    const slider=await wait(step,()=>get('.comp-layers .time-zoom input'))
    expect(slider.valueAsNumber>0,'Expected a zoomed layer sheet')
    // Releasing a pointer drag returns keyboard input to the document.
    document.activeElement?.blur()
    key(document.body,'Home',{shiftKey:true})
    await wait(step,()=>slider.valueAsNumber===0)
    const fitted=await state()
    expect(fitted.tick.at===455&&JSON.stringify(fitted.range)===JSON.stringify(playback),'Fit changed the frame or range')
    get('.comp-toggle button:first-child').click()
    await wait('back to keys',()=>get('.timeline .record-options'))

    step='set three keys and undo'
    const before=await state()
    expect(!atFrame(before).length,'Unexpected keys in blank project')
    get('.timeline .record-options').click()
    await wait('recording targets',()=>get('.record-picker[open] .record-choices input'))
    for(let i=0;i<2;i++){
      all('.record-choices input')[i].click()
      await wait('additional target '+i,()=>all('.record-choices input:checked').length===i+1)
    }
    const armed=await state()
    expect(armed.events.armed===3&&!atFrame(armed).length,'Arming wrote keys or lost a selection')
    const expected=armed.events.choices.filter(r=>r.owner||r.active).map(r=>r.label).sort()
    step='dismiss recording targets'
    const opener=get('.timeline .record-options')
    const last=all('.record-choices input').at(-1)
    last.focus()
    key(last,'Escape')
    await wait(step,()=>!get('.record-picker')&&document.activeElement===opener)
    expect(!atFrame(await state()).length,'Closing the picker wrote keys')
    opener.click()
    await wait('reopen recording targets',()=>all('.record-choices input:checked').length===2)
    step='register and undo'
    get('.record-picker footer .record-now').click()
    await wait('registered tracks',async()=>JSON.stringify(atFrame(await state()))===JSON.stringify(expected))
    const selectedAtFrame=s=>[...s.rows,...s.events.rows].filter(row=>row.selected.includes(455)).map(r=>r.name).sort()
    const checkSelection=(s,names)=>{
      expect(s.events.count===names.length&&JSON.stringify(selectedAtFrame(s))===JSON.stringify(names),'Selection and recorded keys differ')
      expect(JSON.stringify(s.time.span)===JSON.stringify(names.length?[455,455]:null),'Selected time range is stale')
    }
    checkSelection(await state(),expected)
    await action('undo')
    const after=await state()
    expect(!atFrame(after).length&&after.tick.at===455,'A single undo must remove all three keys')
    checkSelection(after,[])
    await action('redo')
    const restored=await state()
    expect(JSON.stringify(atFrame(restored))===JSON.stringify(expected),'Redo lost a recorded track')
    checkSelection(restored,expected)
    await action('undo')
    checkSelection(await state(),[])
    step='preview model'
    await emit('editor-check-motion',{})
    const add=await wait(step,()=>get('.model-add-actions .workflow-primary:enabled'))
    add.click()
    step='VMD preview'
    const transport=()=>get('.motion-controls button[aria-pressed]:enabled')
    const scrub=()=>get('.motion-controls input')
    const cancelMotion=()=>get('.motion-import .tool-actions button:first-child')
    const importMotion=()=>get('.motion-import .tool-actions .prominent:enabled')
    const movie=await wait(step,async()=>{
      const s=await state()
      return s.motion?.total===3&&transport()&&importMotion()&&s
    })
    const canvas=get('.motion-preview canvas')
    const ja=movie.prefs.language==='japanese'
    expect(transport().textContent===(ja?'再生':'Play')&&importMotion().textContent===(ja?'読み込む':'Import'),'Wrong preview language')
    expect([canvas,transport(),scrub(),importMotion(),cancelMotion()].every(onScreen),'Preview controls out of view')
    const rows=s=>s.rows.filter(r=>r.target?.Bone?.[1]==='Move').flatMap(r=>r.frames)
    const unchanged=s=>s.revision===movie.revision&&s.tick.at===movie.tick.at&&s.flags.pending===movie.flags.pending&&
      s.flags.undo===movie.flags.undo&&s.flags.redo===movie.flags.redo&&JSON.stringify(rows(s))===JSON.stringify(rows(movie))
    const image=canvas.toDataURL()
    transport().click()
    await wait('VMD playing',()=>transport()?.getAttribute('aria-pressed')==='true'&&scrub().valueAsNumber>=2)
    transport().click()
    await wait('VMD paused',()=>transport()?.getAttribute('aria-pressed')==='false')
    const setFrame=Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set
    for(const f of [15,60,90]){
      setFrame.call(scrub(),String(f))
      scrub().dispatchEvent(new Event('input',{bubbles:true}))
    }
    await wait('VMD seek',()=>scrub().valueAsNumber===90&&canvas.dataset.frame==='90'&&canvas.toDataURL()!==image)
    get('.motion-controls button:first-child').click()
    await wait('VMD rewind',()=>scrub().valueAsNumber===0&&canvas.dataset.frame==='0'&&canvas.toDataURL()===image)
    expect(unchanged(await state()),'Preview altered the project')
    step='VMD cancel'
    cancelMotion().click()
    await wait(step,async()=>get('.motion-preview canvas')!==canvas&&transport()&&(await state()).motion?.total===2)
    expect(unchanged(await state())&&scrub().valueAsNumber===0,'Cancel changed the project or reused the old playhead')
    step='VMD import'
    const applyMotion=await wait(step,importMotion)
    applyMotion.click()
    await wait('camera only',async()=>!get('.motion-preview')&&get('.motion-import [role=status]')&&(await state()).motion?.name==='camera.vmd')
    expect(rows(await state()).includes(90),'Import did not apply the motion')
    cancelMotion().click()
    await wait('close preview',async()=>!(await state()).motion&&!get('.motion-import'))
    await action('undo')
    expect(!rows(await state()).includes(90),'A single Undo did not remove the imported motion')
    await emit('editor-check-finished',{language:after.prefs.language,theme:document.documentElement.dataset.theme,
      frame:after.tick.at,width:innerWidth})
  }catch(error){
    await emit('editor-check-finished',{error:step+' / '+String(error)})
  }
})()
