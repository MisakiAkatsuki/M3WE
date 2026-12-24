// Cross-check what users will download. Run from a directory containing only
// the NSIS package, its signature and update metadata.
import fs from 'node:fs'
import {release} from './calendar.mjs'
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
assert.deepEqual(settings.endpoints,[root+'/latest/download/latest.json'])
assert.equal(settings.requireSignedVersion,true)
assert.equal(settings.dangerousInsecureTransportProtocol,undefined)
assert.equal(config.bundle.createUpdaterArtifacts,true)
// The default association macro backs up its own ProgID during an update.
assert.ok(!config.bundle.fileAssociations)
const hooks=read('deploy/windows/hooks.nsh')
assert.ok(hooks.includes('Software\\Classes\\.m3we\\OpenWithProgids'))
assert.ok(hooks.includes('Software\\Classes\\M3WE.Project\\shell\\open\\command'))
assert.equal(config.bundle.windows.allowDowngrades,false)
assert.ok(read('app/src/desktop/updates.rs').includes(root+'/download'))
const name='M3WE_'+label+'_x64-setup.exe'
const url=root+'/download/v'+label+'/'+name
const note=read('CHANGELOG.md').split(/^## /m).find(s=>s.startsWith(label+'\n')||s.startsWith(label+'\r\n'))
assert.ok(note,'Missing release notes')
const notes=note.slice(label.length).trim()
assert(notes.length>0 && notes.length<=5000)
if (process.argv[2]==='version') {
  console.log(version)
} else if(process.argv[2]==='label'){
  console.log(label)
} else {
  const dir=path.resolve(process.argv[3]||path.join(base,'app/target/release/bundle/windows'))
  const file=path.join(dir,name)
  checkPayload(file)
  const bytes=fs.readFileSync(file)
  assert(bytes.length>1024*1024 && bytes.toString('ascii',0,2)==='MZ','Missing Windows installer')
  const sha=buf=>createHash('sha256').update(buf).digest('hex')
  if (process.argv[2]==='candidate'){
    fs.writeFileSync(path.join(dir,'SHA256SUMS'),sha(bytes)+'  '+name+'\n')
    console.log('Windows x64 candidate '+version+'  '+sha(bytes))
  }else{
    assert(['manifest','verify'].includes(process.argv[2]))
    const signature=fs.readFileSync(file+'.sig','utf8').trim()
    const lines=data=>Buffer.from(data,'base64').toString('utf8').trimEnd().split(/\r?\n/)
    const pub=Buffer.from(lines(settings.pubkey)[1],'base64')
    const [infoText,encoded,comment,globalSig,...rest]=lines(signature)
    assert.equal(infoText,'untrusted comment: signature from tauri secret key')
    assert.deepEqual(rest,[],'Unexpected lines in detached update proof')
    const [stamp,filename,releaseVersion,...extra]=comment.split('\t')
    assert(/^trusted comment: timestamp:\d+$/.test(stamp))
    assert(['file:'+name,'file:M3WE_'+version+'_x64-setup.exe'].includes(filename),'Unexpected package filename in update proof')
    assert.equal(releaseVersion,'version:'+version)
    assert.deepEqual(extra,[])
    const sig=Buffer.from(encoded,'base64')
    // Tauri's prehashed minisign format. Node/OpenSSL verifies both detached
    // signatures. The trusted comment also binds the signed installer version.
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
    const manifest=path.join(dir,'latest.json')
    const info={version,notes,platforms:{'windows-x86_64':{signature,url}}}
    if(process.argv[2]==='manifest'){
      fs.writeFileSync(manifest,JSON.stringify({...info,pub_date:new Date().toISOString()},null,2)+'\n')
    }
    const {pub_date,...actual}=JSON.parse(fs.readFileSync(manifest,'utf8'))
    assert(Number.isFinite(Date.parse(pub_date)))
    assert.deepEqual(actual,info)
    const sums=[name,name+'.sig','latest.json'].map(f=>sha(fs.readFileSync(path.join(dir,f)))+'  '+f+'\n').join('')
    if(process.argv[2]==='manifest')fs.writeFileSync(path.join(dir,'SHA256SUMS'),sums)
    assert.equal(fs.readFileSync(path.join(dir,'SHA256SUMS'),'utf8'),sums)
    console.log('Verified version, URL, package, signing key, signature and SHA-256  '+version)
  }
}
