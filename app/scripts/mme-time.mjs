// Each resource has red, green and blue frames lasting 100, 200 and 200 ms.
// Create a new directory with both formats and a single timed shader.
import {mkdirSync, writeFileSync} from 'node:fs'
import {join} from 'node:path'

const dir=process.argv[2]
if(!dir)throw new Error('node scripts/mme-time.mjs NEW_DIRECTORY')
mkdirSync(dir)
function put(name, data){writeFileSync(join(dir,name),data,{flag:'wx'})}
put('clock.gif',Buffer.from('R0lGODlhBAAEAIEAAP8AAAAAAAAAAAAAACH/C05FVFNDQVBFMi4wAwEAAAAh+QQACgAAACwAAAAABAAEAAAICQABCBxIsCCAgAAh+QQBFAABACwAAAAABAAEAIEA/wAAAAAAAAAAAAAICQABCBxIsCCAgAAh+QQBFAABACwAAAAABAAEAIEAAP8AAAAAAAAAAAAICQABCBxIsCCAgAA7','base64'))
put('clock.png',Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAQAAAAECAYAAACp8Z5+AAAACGFjVEwAAAADAAAAAM7tusAAAAAaZmNUTAAAAAAAAAAEAAAABAAAAAAAAAAAAAEACgAAV3ID4QAAABVJREFUeJxj/M/A8J8BCTAhc4gTAACD0QIGBLwkRwAAABpmY1RMAAAAAQAAAAQAAAAEAAAAAAAAAAAAAQAFAADHXa4IAAAAGWZkQVQAAAACeJxjZPjP8J8BCTAhc4gTAACC0gIGSlxWuQAAABpmY1RMAAAAAwAAAAQAAAAEAAAAAAAAAAAAAQAFAAAqy33hAAAAGWZkQVQAAAAEeJxjZGD4/58BCTAhc4gTAACB0wIGOH6q4AAAAABJRU5ErkJggg==','base64'))
put('timing.fx',`float Standard : STANDARDSGLOBAL <string ScriptClass="scene";string ScriptOrder="postprocess";> = 0.8;
float t : TIME <bool SyncInEditMode=true;>;
texture2D screen:RENDERCOLORTARGET;
texture first:ANIMATEDTEXTURE <string ResourceName="clock.gif";>;
texture second:ANIMATEDTEXTURE <string ResourceName="clock.png";string SeekVariable="t";float Offset=0.1;float Speed=2.0;>;
sampler GIFsample=sampler_state{Texture=<first>;};
sampler PNGsample=sampler_state{Texture=<second>;};
struct Out{float4 clip:POSITION; float2 uv:TEXCOORD0;};
Out FullVS(float4 p:POSITION,float2 uv:TEXCOORD0){Out o;o.clip=p;o.uv=uv;return o;}
float4 MixPS(Out v):COLOR0{
    float4 a=tex2D(GIFsample,v.uv),b=tex2D(PNGsample,v.uv);
    return v.uv.x<0.5?a:b;
}
technique Animate<string Script="RenderColorTarget0=screen;ScriptExternal=Color;RenderColorTarget0=;Pass=Display;";>{
 pass Display <string Script="Draw=Buffer;";>{
  AlphaBlendEnable=false;ZEnable=false;
  VertexShader=compile vs_3_0 FullVS();
  PixelShader=compile ps_3_0 MixPS();
 }
}
`)

if (process.argv[3] === '--static') put('static.fx', `// A normal texture must read the PNG default image even if it contains
// animation chunks. An explicit Format cannot override the image file.
float Script : STANDARDSGLOBAL <string ScriptClass="scene";string ScriptOrder="postprocess";> = 0.8;
texture sceneColor:RENDERCOLORTARGET;
texture2D still <string ResourceName="clock.png"; string Format="D3DFMT_A8";>;
sampler s=sampler_state{Texture=<still>;};
float4 FullVS(float4 p:POSITION):POSITION{return p;}
float4 StaticPS():COLOR0{return tex2D(s,float2(0.5,0.5));}
technique T<string Script="RenderColorTarget0=sceneColor;ScriptExternal=Color;RenderColorTarget0=;Pass=P;";>{
 pass P <string Script="Draw=Buffer;";>{
  AlphaBlendEnable=false;ZEnable=false;
  VertexShader=compile vs_3_0 FullVS();
  PixelShader=compile ps_3_0 StaticPS();
 }
}`)
