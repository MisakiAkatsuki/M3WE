// Measurements always use full-resolution, uncorrected, straight 8-bit RGBA.
// The separately encoded PNG is used only for onscreen color proofing.
export type Pixels={width:number,height:number,pixels:Uint8Array}
export type Point={x:number,y:number}
export type Frame=Pixels&{frame:number,proof:Blob}

export function unpack(data:ArrayBuffer):Frame{
  if(data.byteLength<20)throw Error('Incomplete frame')
  const v=new DataView(data)
  const frame=v.getUint32(0,true),width=v.getUint32(4,true),height=v.getUint32(8,true)
  const count=width*height,offset=12+count*4
  if(!width||!height||width>8192||height>8192||count>33554432||offset+8>v.byteLength
      ||v.getUint32(offset)!==0x89504e47||v.getUint32(offset+4)!==0x0d0a1a0a)throw Error('Invalid frame')
  return {frame,width,height,pixels:new Uint8Array(data,12,count*4),
    proof:new Blob([new Uint8Array(data,offset)],{type:'image/png'})}
}

export function histogram({pixels:p}:Pixels){
  const bins=()=>new Uint32Array(256)
  const red=bins(),green=bins(),blue=bins(),bright=bins(),dark=bins()
  let total=0
  for(let i=0;i<p.length;i+=4){
    if(!p[i+3])continue
    const r=p[i],g=p[i+1],b=p[i+2]
    red[r]++;green[g]++;blue[b]++
    bright[Math.min(r,g,b)]++
    dark[Math.max(r,g,b)]++
    total++
  }
  // Count pixels meeting the threshold in all three channels.
  for(let i=1;i<256;i++){
    dark[i]+=dark[i-1]
    bright[255-i]+=bright[256-i]
  }
  return {channels:[red,green,blue],bright,dark,total}
}

export function difference(a:Pixels,b:Pixels){
  if(a.width!==b.width||a.height!==b.height)return null
  const p=a.pixels,q=b.pixels
  let changed=0,peak=0,index=0
  for(let i=0;i<p.length;i+=4){
    if(!p[i+3]&&!q[i+3])continue
    const diff=Math.max(Math.abs(p[i]-q[i]),Math.abs(p[i+1]-q[i+1]),
      Math.abs(p[i+2]-q[i+2]),Math.abs(p[i+3]-q[i+3]))
    if(diff)changed++
    if(diff>peak){peak=diff;index=i/4}
  }
  const at=changed?{x:index%a.width,y:Math.floor(index/a.width)}:null
  return {changed,peak,at}
}

export function pixel(image:Pixels,at:Point){
  const i=4*(at.y*image.width+at.x)
  return image.pixels.subarray(i,i+4)
}
export function within(image:Pixels,x:number,y:number):Point{
  return {x:Math.max(0,Math.min(image.width-1,Math.floor(x))),
    y:Math.max(0,Math.min(image.height-1,Math.floor(y)))}
}

// The reference uses object-fit:contain. Letterbox bands have no sample.
export function referencePoint(image:Pixels,other:Pixels,at:Point):Point|null{
  if(image.width===other.width&&image.height===other.height)return at
  const scale=Math.min(image.width/other.width,image.height/other.height)
  const x=(at.x+.5-image.width/2)/scale+other.width/2
  const y=(at.y+.5-image.height/2)/scale+other.height/2
  return x<0||y<0||x>=other.width||y>=other.height?null:{x:Math.floor(x),y:Math.floor(y)}
}

// Only the overlay is downscaled. Project every clipped pixel into it so a
// single small highlight is still visible at a reduced preview resolution.
export function warningMask({width,height,pixels:p}:Pixels,limit:number,high:boolean,low:boolean){
  const k=Math.min(1,2048/Math.max(width,height))
  const w=Math.max(1,Math.round(width*k)),h=Math.max(1,Math.round(height*k))
  const data=new Uint8ClampedArray(w*h*4)
  for(let y=0,i=0;y<height;y++){
    const row=Math.floor(y*h/height)*w
    for(let x=0;x<width;x++,i+=4){
      if(!p[i+3])continue
      const white=high&&Math.min(p[i],p[i+1],p[i+2])>=255-limit
      if(!white&&!(low&&Math.max(p[i],p[i+1],p[i+2])<=limit))continue
      const j=(row+Math.floor(x*w/width))*4
      if(!white&&data[j+3])continue
      data[j]=white?255:0;data[j+1]=white?32:213;data[j+2]=white?138:255;data[j+3]=215
    }
  }
  return {width:w,height:h,data}
}
