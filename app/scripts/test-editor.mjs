// Opt in to the embedded check only for this development binary. Build and
// launch from app/ with "npm run test:editor". No installed editor is used.
import {spawnSync} from 'node:child_process'
import {readFileSync, writeFileSync, mkdtempSync, mkdirSync, realpathSync} from 'node:fs'
import {rm} from 'node:fs/promises'
import {tmpdir} from 'node:os'
import {join,resolve,dirname,basename} from 'node:path'
import assert from 'node:assert/strict'
import {motionFixture} from './motion-fixture.mjs'
import {fileURLToPath} from 'node:url'

const cwd=fileURLToPath(new URL('..',import.meta.url))
const windows=process.platform==='win32'
assert(windows||process.platform==='darwin','Run on Windows or macOS')
const target=resolve(cwd,process.env.M3WE_CHECK_TARGET||'target/editor-check')
const exe=join(target,'debug',windows?'M3WE.exe':'M3WE')
const read=path=>JSON.parse(readFileSync(path,'utf8'))
const [main]=read(join(cwd,'tauri.conf.json')).app.windows
const override={identifier:'studio.m3we.editorcheck',app:{windows:[{...main,width:1120,height:680}]}}
const build=spawnSync('cargo',['rustc','--locked','--bin','M3WE','--target-dir',target,'--','--cfg','m3we_ui_check'],
  {cwd,stdio:'inherit',env:{...process.env,TAURI_CONFIG:JSON.stringify(override)}})
if(build.error)throw build.error
assert.equal(build.status,0,'Building the editor test failed')

for(const [language,theme] of [['japanese',1],['english',2]]){
  const root=realpathSync(tmpdir())
  const path=realpathSync(mkdtempSync(join(root,'m3we-check-')))
  assert(dirname(path)===root&&basename(path).startsWith('m3we-check-'))
  const profile=join(path,windows?'':'Library/Application Support','studio.m3we.editor')
  const scene=join(path,'check.m3we')
  const env={...process.env,M3WE_CHECK_DIR:path,
    ...(windows?{LOCALAPPDATA:path,WEBVIEW2_USER_DATA_FOLDER:join(path,'WebView2')}:{HOME:path})}
  delete env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS
  function run(...args){
    const result=spawnSync(exe,args,{cwd:path,env,windowsHide:true,timeout:60000,killSignal:'SIGKILL',stdio:'inherit'})
    if(result.error)throw result.error
    assert.equal(result.status,0,'Editor process failed')
  }
  try{
    mkdirSync(profile,{recursive:true})
    writeFileSync(join(profile,'desk.json'),JSON.stringify({language,theme}))
    motionFixture(path)
    run('--blank',scene)
    const bytes=readFileSync(scene)
    run('--windowed',scene)
    const report=read(join(path,'result.json'))
    assert.equal(report.error,undefined,report.error)
    assert.equal(report.language,language)
    assert.equal(report.theme,theme===1?'dark':'light')
    assert.equal(report.frame,455)
    assert.deepEqual(readFileSync(scene),bytes,'The input project changed on disk')
    console.log('Editor checks passed:',process.platform,language,report.theme,report.width+'px',report.frame+'F')
  }finally{
    assert.equal(realpathSync(path),path)
    // WebView2 can still be releasing its cache after the main process exits.
    await rm(path,{recursive:true,force:true,maxRetries:8,retryDelay:200})
  }
}
