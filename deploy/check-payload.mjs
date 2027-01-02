// Run against the uncompressed payload before packaging, then the installer.
// A detached update proof is separate from the executable's certificate table.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {fileURLToPath} from 'node:url'

const root=path.join(fileURLToPath(new URL('../',import.meta.url)))
const paths=[root,process.env.USERPROFILE,process.env.CARGO_HOME,process.env.TEMP]
  .filter(p=>p&&path.isAbsolute(p)).map(p=>path.resolve(p).replaceAll('\\','/').toLowerCase()+'/')
export function checkPayload(file) {
  const bytes=fs.readFileSync(file)
  const name=path.basename(file)
  assert.equal(bytes.toString('ascii',0,2),'MZ',name)
  const pe=bytes.readUInt32LE(60)
  assert.equal(bytes.readUInt32LE(pe),0x4550,name)
  const header=pe+24
  const magic=bytes.readUInt16LE(header)
  assert([0x10b,0x20b].includes(magic),name)
  const start=header+(magic===0x20b?112:96)
  assert(bytes.readUInt16LE(pe+20)>=start-header+40,name)
  assert.equal(bytes.readBigUInt64LE(start+32),0n,'Unexpected certificate in '+name)
  // UTF-16 resources and ordinary compiler strings may both occur in a PE.
  for(const [enc,shift] of [['latin1',0],['utf16le',0],['utf16le',1]]) {
    const str=bytes.subarray(shift).toString(enc).replaceAll('\\','/').toLowerCase()
    if(name.toLowerCase()==='m3we.exe') {
      for(const marker of ['--mme-d3d9-compare','d3dx9_43.dll','m3we_check_fx','editor-list-shot']){
        assert(!str.includes(marker),'Development-only MME component in '+name+' ('+marker+')')
      }
    }
    assert(!/(?:[a-z]:|\/)\/+users\/+[^/\0\r\n]+\/|[a-z]:\/+[^/\0\r\n]{1,100}\/[^\0\r\n]{0,240}\.pdb\b/.test(str)
      &&!paths.some(p=>str.includes(p)||str.includes(Buffer.from(p).toString('latin1'))),'Local build path in '+name)
  }
  console.log('Executable privacy check passed: '+name)
}
if(process.argv[1]&&path.resolve(process.argv[1])===fileURLToPath(import.meta.url)){
  assert(process.argv.length>2,'Specify one or more Windows binaries')
  process.argv.slice(2).forEach(checkPayload)
}
