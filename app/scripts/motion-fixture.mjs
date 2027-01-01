// Local fixtures for the embedded editor check. No models or motions from disk.
import {writeFileSync} from 'node:fs'
import {join} from 'node:path'

export function motionFixture(directory){
  const bytes=(...values)=>Buffer.from(values)
  const u=n=>{const b=Buffer.alloc(4);b.writeUInt32LE(n);return b}
  const floats=(...values)=>{
    const b=Buffer.alloc(4*values.length)
    values.forEach((v,i)=>b.writeFloatLE(v,i*4))
    return b
  }
  const text=s=>Buffer.concat([u(Buffer.byteLength(s)),Buffer.from(s)])
  const fixed=(s,n)=>{const b=Buffer.alloc(n);b.write(s);return b}
  const save=(file,...parts)=>writeFileSync(join(directory,file),Buffer.concat(parts),{flag:'wx'})
  const point=(x,y)=>Buffer.concat([floats(x,y,0,0,0,-1,0,0),bytes(0,0),floats(1)])
  // A blue PMX triangle skinned to a single movable bone.
  save('preview.pmx',Buffer.from('PMX '),floats(2),bytes(8,1,0,1,1,1,1,1,1),
    text('Triangle'),text('Triangle'),text(''),text(''),u(3),point(-3,0),point(0,10),point(3,0),
    u(3),bytes(0,1,2),u(0),u(1),text('Blue'),text(''),floats(.2,.6,.8,1,0,0,0,1,.1,.3,.5),
    bytes(1),floats(0,0,0,1,1),bytes(255,255,0,1,0),text(''),u(3),
    u(1),text('Move'),text('Move'),floats(0,5,0),bytes(255),u(0),bytes(30,0),floats(0,1,0),
    u(0),u(0),u(0),u(0))
  const header=fixed('Vocaloid Motion Data 0002',30)
  const key=(frame,x)=>Buffer.concat([fixed('Move',15),u(frame),floats(x,0,0,0,0,0,1),Buffer.alloc(64)])
  save('move.vmd',header,fixed('Triangle',20),u(2),key(0,-1),key(90,1),u(0),u(0),u(0),u(0),u(0))
  save('camera.vmd',header,fixed('',20),u(0),u(0),u(1),u(0),floats(-30,0,10,0,0,0,0),Buffer.alloc(24),u(32),bytes(0),u(0),u(0),u(0))
}
