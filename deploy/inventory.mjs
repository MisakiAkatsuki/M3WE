import fs from 'node:fs'
import {createHash} from 'node:crypto'
import {execFileSync} from 'node:child_process'
import assert from 'node:assert/strict'
import {fileURLToPath} from 'node:url'
process.chdir(fileURLToPath(new URL('..',import.meta.url)))
const files=execFileSync('git',['ls-files','-z'],{encoding:'utf8'}).split('\0').filter(Boolean)
// Only these repository-authored tests are FX source. Hash the ordered names
// and LF-normalized texts together so replacements and additions fail closed.
const fixtures=new Set(files.filter(f=>/^app\/scripts\/mme-[a-z-]+\.fx$/.test(f)).sort())
const reviewed=createHash('sha256')
const forbidden=/\.(?:pmx|pmd|vmd|vpd|pmm|m3we|m3preset|fx|x|fbx|glb|gltf|obj|vrm|blend|aep|png|jpe?g|gif|webp|bmp|hdr|tiff?|tga|exr|aac|flac|wav|ogg|mp3|mp4|mkv|webm|mov|avi|exe|dll|aex|prm|zip|7z|pfx|p12|key|dpapi|cer|pem|sig)$/i
for(const file of files){
  assert(!forbidden.test(file)||fixtures.has(file), 'Check repository file type: '+file)
  assert(!/(^|\/)(?:sdk|demo|media|samples?|target|node_modules|\.env[^/]*)(\/|$)/i.test(file),file)
  if(file.endsWith('.svg'))assert(/^app\/assets\/M3WE(-small)?\.svg$/.test(file),file)
  assert(fs.lstatSync(file).isFile(),file)
  const data=fs.readFileSync(file)
  assert(!data.includes(0),'Unexpected binary: '+file)
  const text=data.toString('utf8')
  if(fixtures.has(file))reviewed.update(file+'\0'+text.replaceAll('\r\n','\n')+'\0')
  assert(!/(?:[A-Z]:[\\/]+Users[\\/]+[^<>\s\\/]+|\/Users\/[^<>\s/]+\/|[A-Z]:[\\/]+soft[\\/]+M3WE)/i.test(text),'Personal path in '+file)
  assert(!/(?:BEGIN (?:RSA |OPENSSH |EC )?PRIVATE KEY|gh[pousr]_[a-zA-Z0-9]{32,}|data:(?:image|audio|video)\/[^;]+;base64,[A-Za-z0-9+/]{512})/.test(text),'Embedded data or secret in '+file)
}
assert.equal(reviewed.digest('hex'),'f20fa2d8c58cf31277a87b9994c7f8e9b7e52568fa344e434dca912a95e2f5cd','Review the MME test sources in app/scripts')
console.log('Source inventory checked: '+files.length+' files.')
