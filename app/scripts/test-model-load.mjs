// Use a development binary compiled with --cfg m3we_ui_check and the
// studio.m3we.editorcheck identifier. The test never edits the source model.
import assert from 'node:assert/strict'
import {spawnSync} from 'node:child_process'
import {readFileSync,writeFileSync,mkdirSync,mkdtempSync,realpathSync} from 'node:fs'
import {tmpdir} from 'node:os'
import {join} from 'node:path'

function check(exe,file,step){
  assert(['full','early','cancel','axes'].includes(step))
  const windows=process.platform==='win32'
  const root=realpathSync(mkdtempSync(join(realpathSync(tmpdir()),'m3we-check-')))
  const profile=join(root,windows?'':'Library/Application Support','studio.m3we.editor')
  mkdirSync(profile,{recursive:true})
  writeFileSync(join(profile,'desk.json'),JSON.stringify({language:'japanese',theme:step==='axes'&&!windows?2:1}),{flag:'wx'})
  const scene=join(root,'check.m3we')
  const env={...process.env,M3WE_CHECK_DIR:root,M3WE_CHECK_MODEL:realpathSync(file),M3WE_CHECK_STEP:step,
    ...(windows?{APPDATA:root,LOCALAPPDATA:root,WEBVIEW2_USER_DATA_FOLDER:join(root,'WebView2')}:{HOME:root})}
  delete env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS
  console.log(root)
  const run=cmd=>{
    const p=spawnSync(exe,[cmd,scene],{env,cwd:root,windowsHide:true,stdio:'inherit'})
    if(p.error)throw p.error
    assert.equal(p.status,0)
  }
  run('--blank')
  const before=readFileSync(scene)
  run('--windowed')
  const result=JSON.parse(readFileSync(join(root,'result.json'),'utf8'))
  console.log(JSON.stringify(result))
  assert.equal(result.error,undefined,result.error)
  assert.deepEqual(before,readFileSync(scene))
  if(step==='full'){
    assert.deepEqual(result.final.slice(0,2),[960,540])
    assert(result.final[2]>0&&result.enableMs>=0)
  }
  if(step==='early')assert.equal(result.fullMs,undefined)
}
const [cmd,path,model,step='full']=process.argv.slice(2)
if(cmd==='run')check(realpathSync(path),model,step)
else throw Error('run CHECK_EXE MODEL [full|early|cancel|axes]')
