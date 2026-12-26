// Run with node scripts/test-color.mjs. Does not require a GPU or a WebView.
import {strict as assert} from 'node:assert'
import {readFileSync} from 'node:fs'
import ts from 'typescript'

const source=readFileSync(new URL('../frontend/colorAnalysis.ts',import.meta.url),'utf8')
const js=ts.transpileModule(source,{compilerOptions:{target:ts.ScriptTarget.ES2022,module:ts.ModuleKind.ESNext}}).outputText
const {unpack,histogram,warningMask,difference,pixel,within,referencePoint}=
  await import('data:text/javascript;base64,'+Buffer.from(js).toString('base64'))
const pixels=Uint8Array.of(
  255,255,255,255, 250,250,250,127, 250,249,255,255, 255,0,0,255,
  0,0,0,255, 5,5,5,255, 0,0,6,255, 0,0,0,0)
const frame={width:4,height:2,pixels}
const signature=Uint8Array.of(137,80,78,71,13,10,26,10)
const buffer=new ArrayBuffer(12+pixels.length+signature.length)
const header=new DataView(buffer)
header.setUint32(0,455,true);header.setUint32(4,4,true);header.setUint32(8,2,true)
new Uint8Array(buffer,12).set(pixels)
new Uint8Array(buffer,12+pixels.length).set(signature)
const data=unpack(buffer)
assert.equal(data.frame,455)
assert.deepEqual(data.pixels,pixels)
assert.deepEqual(new Uint8Array(await data.proof.arrayBuffer()),signature)
assert.throws(()=>unpack(buffer.slice(0,-1)))
header.setUint32(4,65535,true)
assert.throws(()=>unpack(buffer))
header.setUint32(4,4,true)
header.setUint32(12+pixels.length,0)
assert.throws(()=>unpack(buffer))

const {channels,bright,dark,total}=histogram(frame)
assert.equal(total,7)
for(const ch of channels)assert.equal(ch.reduce((a,b)=>a+b),total)
assert.deepEqual([bright[255],bright[250],bright[249],dark[0],dark[5],dark[6]],[1,2,3,1,2,3])
assert.deepEqual([channels[0][255],channels[1][255],channels[2][255]],[2,1,2])
const alpha=(high,low)=>Array.from(warningMask(frame,5,high,low).data)
  .filter((_,i)=>i%4===3).map(v=>+(v>0))
assert.deepEqual(alpha(true,false),[1,1,0,0,0,0,0,0])
assert.deepEqual(alpha(false,true),[0,0,0,0,1,1,0,0])
assert.deepEqual(alpha(true,true),[1,1,0,0,1,1,0,0])
const wide={width:4096,height:1,pixels:new Uint8Array(4096*4)}
wide.pixels.set([255,255,255,255],wide.pixels.length-4)
const mask=warningMask(wide,0,true,true)
assert.deepEqual([mask.width,mask.height,mask.data.at(-1)],[2048,1,215])
assert.equal(histogram(wide).bright[255],1)

assert.deepEqual(within(frame,-1,2),{x:0,y:1})
assert.deepEqual(Array.from(pixel(frame,within(frame,2.9,.9))),[250,249,255,255])
const square={width:2,height:2,pixels:new Uint8Array(16)}
assert.equal(referencePoint(frame,square,{x:0,y:0}),null)
assert.deepEqual(referencePoint(frame,square,{x:1,y:1}),{x:0,y:1})
assert.equal(referencePoint(square,frame,{x:0,y:1}),null)
assert.deepEqual(referencePoint(frame,frame,{x:3,y:0}),{x:3,y:0})
assert.equal(difference(frame,square),null)
const other={...frame,pixels:pixels.slice()}
other.pixels[28]=255
assert.deepEqual(difference(frame,other),{changed:0,peak:0,at:null})
other.pixels[0]=253;other.pixels[7]=137
assert.deepEqual(difference(frame,other),{changed:2,peak:10,at:{x:1,y:0}})
other.pixels[31]=255
assert.deepEqual(difference(frame,other),{changed:3,peak:255,at:{x:3,y:1}})
other.pixels[0]=0
assert.deepEqual(difference(frame,other),{changed:3,peak:255,at:{x:0,y:0}})
console.log('PASS: frame format, RGB histograms, clipping, overlay, sampling, fitted PNG and RGBA differences')
