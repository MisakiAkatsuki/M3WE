// Numeric API checks. Supply a private empty working directory. Only these
// generated shaders are trusted. This command does not save or play media.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import assert from "node:assert/strict";

const [binary, input, folder] = process.argv.slice(2);
if (!folder) throw Error("node check-mme-maps.mjs M3WE PROJECT NEW_WORK_DIR");
const dir = resolve(folder);
if (!existsSync(dir)) mkdirSync(dir, { recursive: true });
assert.deepEqual(readdirSync(dir), [], "select an empty directory");
const shader = (name, text) => {
    const file = join(dir, name + ".fx");
    writeFileSync(file, text, { flag: "wx" });
    return file;
};
let dims;
const results = {};
function check(name, file, more = [], frame = 30) {
    const args = ["--mme-check", resolve(input), "--fx", file, ...more, "--frame", String(frame), "--trust-fx"];
    const { stdout, stderr, status, error } = spawnSync(resolve(binary), args, { windowsHide:true, encoding:"utf8", timeout:180000 });
    if (error) throw error;
    if (status !== 0) throw Error(name + " " + stderr + stdout);
    const r = JSON.parse(stdout);
    assert.ok(r.ok && r.authorized && r.applied && r.status === "rendered", name);
    dims ??= [r.width,r.height];
    assert.deepEqual([r.width,r.height], dims);
    const digest = r.rgbaSha256;
    assert.match(digest,/^[a-f0-9]{64}$/);
    results[name] = digest;
    return r;
}
function solid(rgb) {
    return createHash("sha256").update(Buffer.alloc(dims[0]*dims[1]*4, Buffer.from([...rgb,255]))).digest("hex");
}
function screen(declarations, expression) {
    return `
float Script:STANDARDSGLOBAL<string ScriptClass="scene"; string ScriptOrder="postprocess";> = 0.8;
texture source:RENDERCOLORTARGET;
float2 size:VIEWPORTPIXELSIZE;
${declarations}
struct Output {float4 pos:POSITION;float2 uv:TEXCOORD0;};
Output VS(float4 p:POSITION,float2 uv:TEXCOORD0){ Output o; o.pos=p; o.uv=uv+0.5/size; return o; }
float4 PS(float2 uv:TEXCOORD0):COLOR0{return ${expression};}
technique Show<string Script="RenderColorTarget0=source;ScriptExternal=Color;RenderColorTarget0=;Pass=P;";>{
    pass P<string Script="Draw=Buffer;";>{
        AlphaBlendEnable=false; CullMode=None;
        VertexShader=compile vs_3_0 VS();
        PixelShader=compile ps_3_0 PS();
    }
}`;
}

// RGBA8 DDS with one row per face or depth slice. Each surface has a
// unique primary or secondary color so a transposed face fails the check.
function surface(name, cube, colors) {
    const data = Buffer.alloc(128 + 4 * colors.length);
    data.write("DDS ");
    for (const [i,v] of Object.entries({
        4:124, 8:0x100f | (cube?0:0x800000), 12:1, 16:1, 20:4,
        24:cube?0:colors.length, 28:1, 76:32, 80:0x41, 88:32, 92:255,
        96:0xff00, 100:0xff0000, 104:0xff000000, 108:0x1008,
        112:cube?0xfe00:0x200000,
    })) data.writeUInt32LE(v,Number(i));
    colors.forEach((color,i) => data.set([...color,255],128+i*4));
    writeFileSync(join(dir,name),data,{flag:"wx"});
}
const primary = [[255,0,0],[0,255,0],[0,0,255]];
const faces = [...primary,...primary.map(v=>v.map(n=>255-n))];
surface("cube.dds",true,faces);
surface("slices.dds",false,[primary[2],primary[1]]);

const dib=Buffer.alloc(44);
dib.writeUInt32LE(40,0);
dib.writeUInt32LE(1,4);
dib.writeUInt32LE(1,8);
dib.writeUInt16LE(1,12);
dib.writeUInt16LE(24,14);
dib.writeUInt32LE(4,20);
dib[42]=255;
writeFileSync(join(dir,"red.dib"),dib,{flag:"wx"});
const dirs = [[1,0,0],[-1,0,0],[0,1,0],[0,-1,0],[0,0,1],[0,0,-1]];
const facesOK = dirs.map((v,i)=>"all(abs(texCUBE(cubeS,float3("+v+")).rgb-float3("+faces[i].map(x=>x/255)+")) < 0.001)").join(" && ");
const files = check("files",shader("files",screen(`
    textureCUBE sky < string ResourceName="cube.dds"; >;
    texture layers < string ResourceType="3D"; string ResourceName="slices.dds"; int MipLevels=1; >;
    texture2D rgbMap < string ResourceName="red.dib"; int Width=4; int Height=4; string Format="R16F"; >;
    samplerCUBE cubeS=sampler_state{Texture=<sky>;};
    sampler3D volumeS=sampler_state{Texture=<layers>;AddressW=Wrap;MinFilter=Point;MagFilter=Point;};
    sampler2D flatS=sampler_state{Texture=<rgbMap>;};
`, "float4(("+facesOK+")?1:0,tex3D(volumeS,float3(.5,.5,1.75)).g,tex3Dlod(volumeS,float4(.5,.5,.25,0)).b,1)*tex2Dlod(flatS,float4(.5,.5,0,1)).r")));
assert.equal(files.rgbaSha256,solid([255,255,255]));
const blank = check("blank",shader("blank",screen(`
    texture implicitMap;
    texture3D filled <int3 Dimensions={1,2,3};int Levels=1;>;
    textureCUBE box <int Width=2;>;
    texture2D scaled:Unrelated <float2 ViewportRatio={0.5,0.25};string Format="FMT_G16R16F";>;
    sampler2D one=sampler_state{Texture=<implicitMap>;};
    sampler3D two=sampler_state{Texture=<filled>;};
    samplerCUBE three=sampler_state{Texture=<box>;};
    sampler2D four=sampler_state{Texture=<scaled>;};
`, "float4((tex2D(one,uv)+tex3D(two,float3(uv,.2))+texCUBE(three,float3(uv,1))+tex2D(four,uv)).rgb,1)")));
// The uninitialized R and G are zero, while the D3D9 sampler supplies
// one for the missing B, as it does for a rendered two-channel map.
assert.equal(blank.rgbaSha256,solid([0,0,255]));
const metadata = Object.fromEntries(blank.programs[0].imageTextures.map(m=>[m.name,m]));
assert.deepEqual(metadata.implicitMap.dimensions,[64,64,1]);
assert.deepEqual(metadata.filled.dimensions,[1,2,3]);
assert.equal(metadata.filled.levels,1);
assert.deepEqual(metadata.box.dimensions,[2,2,6]);
assert.deepEqual(metadata.scaled.dimensions,[Math.floor(dims[0]/2),Math.floor(dims[1]/4),1]);

// Write zero into both absent components. D3D9 returns one for both
// (also measured on the native host by d3d9_float_defaults).
// The second pass uses the same viewport size after a target switch.
const target = check("targets",shader("targets",`
float Script:STANDARDSGLOBAL<string ScriptClass="scene"; string ScriptOrder="postprocess";> = 0.8;
texture source:RENDERCOLORTARGET;
texture2D firstColor:RENDERCOLORTARGET<int2 Dimensions={8,8};string Format="D3DFMT_G16R16F";int Levels=0;>;
texture2D firstDepth:RENDERDEPTHSTENCILTARGET<int Width=8;int Height=8;string Format="FMT_D16";>;
texture secondDepth:RENDERDEPTHSTENCILTARGET;
float2 size:VIEWPORTPIXELSIZE;
sampler2D readColor=sampler_state{Texture=<firstColor>;MinFilter=Point;MagFilter=Point;MipFilter=Point;};
float4 VS(float4 p:POSITION):POSITION{return p;}
float4 RG():COLOR0{return float4(size.x > 8 ? 1 : 0, 1, 0, 0);}
float4 SampleRG():COLOR0{float4 t=tex2Dlod(readColor,float4(.5,.5,0,2));return all(t==float4(1,1,1,1))?float4(0,1,0,1):float4(1,0,0,1);}
technique T<string Script="RenderColorTarget0=source;ScriptExternal=Color;"
    "RenderColorTarget0=firstColor;RenderDepthStencilTarget=firstDepth;ClearSetDepth=1;Clear=Depth;Pass=DrawRG;"
    "RenderColorTarget0=;RenderDepthStencilTarget=secondDepth;Clear=Depth;Pass=ReadRG;";> {
    pass DrawRG<string Script="Draw=Buffer;";>{
        ZEnable=true; ZWriteEnable=true; ZFunc=Always; CullMode=None; AlphaBlendEnable=false;
        VertexShader=compile vs_3_0 VS(); PixelShader=compile ps_3_0 RG();
    }
    pass ReadRG<string Script="Draw=Buffer;";>{
        ZEnable=true; ZWriteEnable=false; ZFunc=Always; CullMode=None; AlphaBlendEnable=false;
        VertexShader=compile vs_3_0 VS(); PixelShader=compile ps_3_0 SampleRG();
    }
}
`));
const targets = Object.fromEntries(target.programs[0].renderTargets.map(m=>[m.name,m]));
const depth = Object.fromEntries(target.programs[0].depthTargets.map(m=>[m.name,m]));
assert.equal(targets.source.actual, "Bgra8Unorm");
assert.equal(targets.source.levels,1);
assert.equal(targets.firstColor.actual, "Rg16Float");
assert.equal(targets.firstColor.levels,4);
assert.equal(depth.firstDepth.format, "Depth16Unorm");
assert.equal(depth.secondDepth.format, "Depth24PlusStencil8");
assert.equal(target.rgbaSha256,solid([0,255,0]));
console.log(JSON.stringify(results));
