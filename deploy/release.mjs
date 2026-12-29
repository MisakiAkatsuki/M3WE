// Verify a local Windows build or an offline two-platform feed. No network I/O.
import fs from 'node:fs'
import {release} from './calendar.mjs'
import {publishedChanges,dailyNotes,compatibleNotes,historyPage,manifestLimit} from './changes.mjs'
import {checkPayload} from './check-payload.mjs'
import path from 'node:path'
import assert from 'node:assert/strict'
import {createHash,createPublicKey,verify} from 'node:crypto'
import {fileURLToPath} from 'node:url'

const base=fileURLToPath(new URL('..',import.meta.url))
const read=file=>fs.readFileSync(path.join(base,file),'utf8').trim()
const version=JSON.parse(read('app/tauri.conf.json')).version
const {label}=release(version)
assert.equal(JSON.parse(read('app/package-lock.json')).version,version)
assert.equal(read('app/Cargo.lock').match(/^name = "m3we"\r?\nversion = "([^"]+)"/m)?.[1],version)
assert.equal(JSON.parse(read('app/package.json')).version,version)
assert.equal(JSON.parse(read('app/package-lock.json')).packages[''].version,version)
assert.equal(read('app/Cargo.toml').match(/^version\s*=\s*"([^"]+)"/m)?.[1],version)
const config=JSON.parse(read('app/tauri.windows.conf.json'))
const settings=config.plugins.updater
const root='https://github.com/MisakiAkatsuki/M3WE/releases'
const legacy='https://sunrisemoon.net/program/m3we/updates'
const apple=JSON.parse(read('app/tauri.macos.conf.json')).plugins.updater
for(const target of [settings,apple]){
  assert.deepEqual(target.endpoints,[root+'/latest/download/latest.json'])
  assert.equal(target.requireSignedVersion,true)
  assert.equal(target.dangerousInsecureTransportProtocol,undefined)
  assert.equal(target.pubkey,settings.pubkey)
}
assert.equal(config.bundle.createUpdaterArtifacts,true)
// The default association macro backs up its own ProgID during an update.
assert.ok(!config.bundle.fileAssociations)
const hooks=read('deploy/windows/hooks.nsh')
assert.ok(hooks.includes('Software\\Classes\\.m3we\\OpenWithProgids'))
assert.ok(hooks.includes('Software\\Classes\\M3WE.Project\\shell\\open\\command'))
assert.equal(config.bundle.windows.allowDowngrades,false)
assert.ok(read('app/src/desktop/updates.rs').includes('RELEASES: &str = "'+root+'"'))
const win='M3WE_'+label+'_x64-setup.exe'
const mac='M3WE_'+label+'_aarch64.app.tar.gz'
const folder='v'+label
const sha=buf=>createHash('sha256').update(buf).digest('hex')
const command=process.argv[2]
const changes=publishedChanges(read('CHANGELOG.md'),command==='notes' ? process.argv[3]??label : label)
const dir=path.resolve(process.argv[3]||path.join(base,'app/target/release/bundle/windows'))
function regular(file,max){
  const st=fs.lstatSync(file)
  assert(st.isFile()&&st.size>0&&st.size<=max,'Invalid update file '+path.basename(file))
  return fs.readFileSync(file)
}
function update(packages,name){
  const file=path.join(packages,name)
  const bytes=regular(file,512*1024**2)
  assert(bytes.length>1024*1024,'Missing or incomplete update')
  const proofNames=[name]
  if(name===win){
    checkPayload(file)
    // Tauri can attach the internal build number before the public rename.
    proofNames.push('M3WE_'+version+'_x64-setup.exe')
  }else{
    assert.equal(name,mac)
    assert.equal(bytes.readUInt16BE(0),0x1f8b,'Expected a gzip archive')
  }
  const signature=regular(file+'.sig',8192).toString('utf8').trim()
  const lines=data=>Buffer.from(data,'base64').toString('utf8').trimEnd().split(/\r?\n/)
  const pub=Buffer.from(lines(settings.pubkey)[1],'base64')
  const [infoText,encoded,comment,globalSig,...rest]=lines(signature)
  assert.equal(infoText,'untrusted comment: signature from tauri secret key')
  assert.deepEqual(rest,[],'Unexpected lines in detached update proof')
  const [stamp,filename,releaseVersion,...extra]=comment.split('\t')
  assert(/^trusted comment: timestamp:\d+$/.test(stamp))
  assert(proofNames.map(n=>'file:'+n).includes(filename),'Unexpected package filename in update proof')
  assert.equal(releaseVersion,'version:'+version)
  assert.deepEqual(extra,[])
  const sig=Buffer.from(encoded,'base64')
  // Tauri's prehashed minisign format. Node/OpenSSL verifies both detached
  // signatures. The trusted comment also binds the signed package version.
  assert.equal(sig.length,74)
  assert.equal(pub.length,42)
  assert.equal(sig.subarray(0,2).toString(),'ED')
  assert(pub.subarray(2,10).equals(sig.subarray(2,10)),'Unexpected signing key')
  const key=createPublicKey({key:Buffer.concat([Buffer.from('302a300506032b6570032100','hex'),pub.subarray(10)]),format:'der',type:'spki'})
  const detached=sig.subarray(10)
  assert(verify(null,createHash('blake2b512').update(bytes).digest(),key,detached),'Invalid package signature')
  assert(comment.startsWith('trusted comment: '))
  const trusted=comment.slice('trusted comment: '.length)
  assert(verify(null,Buffer.concat([detached,Buffer.from(trusted)]),key,Buffer.from(globalSig,'base64')),'Invalid version signature')
  assert(trusted.split('\t').includes('version:'+version),'Expected signed version '+version)
  const source=['legacy','verify-legacy'].includes(command)?legacy:root+'/download'
  return {signature,url:source+'/'+folder+'/'+name}
}
function metadata(combined,write){
  const packages=combined?path.join(dir,folder):dir
  const files=[win,win+'.sig']
  if(combined){
    files.push(mac,mac+'.sig')
    assert(fs.lstatSync(packages).isDirectory())
    assert.deepEqual(fs.readdirSync(packages).sort(),[...files].sort(),'Unexpected update files')
    const targets=write?[folder]:[folder,'latest.json','SHA256SUMS']
    assert.deepEqual(fs.readdirSync(dir).sort(),targets.sort(),'Use an isolated update directory')
  }
  const platforms={'windows-x86_64':update(packages,win)}
  if(combined)platforms['darwin-aarch64']=update(packages,mac)
  const info={version,notes:compatibleNotes(changes[0]),platforms,...historyPage(changes)}
  const manifest=path.join(dir,'latest.json')
  if(write){
    const data=JSON.stringify({...info,pub_date:new Date().toISOString()})+'\n'
    assert(Buffer.byteLength(data)<=manifestLimit,'Update metadata is too large')
    fs.writeFileSync(manifest,data)
  }
  const {pub_date,...actual}=JSON.parse(regular(manifest,manifestLimit).toString('utf8'))
  assert.equal(new Date(pub_date).toISOString(),pub_date)
  // Earlier, already published manifests did not carry a history.
  const {date,build}=changes[0]
  if(!write && !('history' in actual) && (date<'20261229'||(date==='20261229' && build<=5))){
    delete info.history
  }
  assert.deepEqual(actual,info)
  const paths=files.map(f=>combined?folder+'/'+f:f).concat('latest.json')
  const sums=paths.map(f=>sha(fs.readFileSync(path.join(dir,f)))+'  '+f+'\n').join('')
  const checksums=path.join(dir,'SHA256SUMS')
  if(write)fs.writeFileSync(checksums,sums)
  assert.equal(regular(checksums,8192).toString('utf8'),sums)
  console.log('Verified '+Object.keys(platforms).join(' + ')+'  '+version+'  '+label)
}
switch(command){
  case 'version': console.log(version); break
  case 'label': console.log(label); break
  case 'notes': console.log(dailyNotes(changes)); break
  case 'candidate': {
    const file=path.join(dir,win)
    checkPayload(file)
    const bytes=regular(file,512*1024**2)
    assert(bytes.length>1024*1024,'Missing Windows installer')
    const digest=sha(bytes)
    fs.writeFileSync(path.join(dir,'SHA256SUMS'),digest+'  '+win+'\n')
    console.log('Windows x64 candidate '+version+'  '+digest)
    break
  }
  case 'manifest': case 'verify': metadata(false,command==='manifest'); break
  case 'stage': case 'verify-stage': case 'legacy': case 'verify-legacy':
    assert(process.argv[3],'Expected a dedicated update directory')
    metadata(true,command==='stage'||command==='legacy')
    break
  default: throw Error('Expected version, label, notes, candidate, manifest, verify, stage, verify-stage, legacy or verify-legacy')
}
