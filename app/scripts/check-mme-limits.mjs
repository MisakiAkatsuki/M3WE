// Probe former host-side cutoffs without saving scene frames or reading any
// external shaders. Run with M3WE, a local project and an empty working folder.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import assert from "node:assert/strict";

const [binary, input, folder] = process.argv.slice(2);
if (!folder) throw Error("node check-mme-limits.mjs M3WE PROJECT NEW_WORK_DIR");
const dir = resolve(folder);
if (!existsSync(dir)) mkdirSync(dir);
assert.deepEqual(readdirSync(dir), []);
function put(name, data) {
    const file = join(dir, name);
    writeFileSync(file, data, { flag: "wx" });
    return file;
}
const range = (n, f) => Array.from({length:n}, (_,i) => f(i)).join("\n");
const results = {};
function check(name, source, more = [], draws) {
    const file = put(name+".fx", source);
    const args = ["--mme-check",resolve(input),"--fx",file,...more,"--frame","30","--trust-fx"];
    const r = spawnSync(resolve(binary),args,{windowsHide:true,encoding:"utf8",maxBuffer:Infinity});
    if (r.error) throw r.error;
    assert.equal(r.status,0,name+" "+r.stderr+" "+r.stdout);
    const report=JSON.parse(r.stdout);
    assert.ok(report.ok && report.authorized && report.applied && report.status==="rendered");
    const p=report.programs[0];
    assert.deepEqual(p.skippedTechniques,[],name);
    if (draws !== undefined) assert.equal(report.execution.effectDraws,draws,name);
    const digest=createHash("sha256");
    const row=Buffer.alloc(report.width*4,Buffer.of(0,255,0,255));
    for(let i=0;i<report.height;i++)digest.update(row);
    assert.equal(report.rgbaSha256,digest.digest("hex"),name);
    results[name]={hash:report.rgbaSha256,passes:p.passCount,offscreen:p.offscreenCount};
    return p;
}
function pass(name, shader) {
    return `pass ${name}<string Script="Draw=Buffer;";>{
        AlphaBlendEnable=false; CullMode=None; ZEnable=false;
        VertexShader=compile vs_3_0 VS();
        PixelShader=compile ps_3_0 ${shader}();
    }`;
}
function screen(globals, commands, passes) {
    return `
float Script:STANDARDSGLOBAL<string ScriptClass="scene"; string ScriptOrder="postprocess";> = 0.8;
texture sceneColor:RENDERCOLORTARGET;
struct Quad {float4 p:POSITION;float2 uv:TEXCOORD0;};
Quad VS(float4 p:POSITION,float2 uv:TEXCOORD0){Quad v;v.p=p;v.uv=uv;return v;}
${globals}
technique T<string Script="RenderColorTarget0=sceneColor;ScriptExternal=Color;RenderColorTarget0=;${commands}";>{
${passes}
}`;
}
// The two loop bodies draw to a single pixel. Both the first and the
// deepest counter must be read in the shader, including on the last draw.
const nesting=12;
const varName="loop_"+"x".repeat(150);
const loopNames=Array.from({length:nesting},(_,i)=>i===nesting-1?varName:"idx"+i);
const loopScript=n=>loopNames.map((name,i)=>`LoopByCount=${i===0?2:i===nesting-1?n:1};LoopGetIndex=${name};`).join("")+
    "Pass=Write;"+ "LoopEnd=;".repeat(nesting);
// More native passes than one Metal queue can keep pending. Check both
// the total number of draws and the pixel written by the last iteration.
for (const [name,n,expected] of [["constant","65",64],["dynamic","loops",65],["queue","1536",1535]]) {
    const code=screen(`
texture result:RENDERCOLORTARGET<int Width=1;int Height=1;>;
sampler resultS=sampler_state{Texture=<result>;MinFilter=POINT;MagFilter=POINT;};
float loops:CONTROLOBJECT<string name="(self)";string item="Si";>;
${loopNames.map(v=>"int "+v+"=-1;").join("\n")}
float4 Paint(float2 uv:TEXCOORD0):COLOR0 {
    return idx0==1 && idx9==0 && ${varName}==${expected} ? float4(0,1,0,1) : float4(1,0,0,1);
}
float4 Read(float2 uv:TEXCOORD0):COLOR0 {return tex2D(resultS,float2(0.5,0.5));}`,
    "RenderColorTarget0=result;"+loopScript(n)+"RenderColorTarget0=;Pass=Present;",
    pass("Write","Paint")+pass("Present","Read"));
    const p=check(name,code,["--scale","6.6"],2*(expected+1)+1);
    assert.equal(p.passCount,2);
}

// Color is read back from the last of 65 offscreen targets. The image and
// depth target widths exceed the former per-axis cutoff.
const resources=check("surfaces",screen(`
${range(65,i=>`texture extra${i}:OFFSCREENRENDERTARGET<int Width=${i===64?4097:1};int Height=1;string DefaultEffect="*=hide;";float4 ClearColor={0,1,0,1};>;`)}
${range(65,i=>`texture depth${i}:RENDERDEPTHSTENCILTARGET<int Width=${i===64?4097:1};int Height=1;>;`)}
sampler lastS=sampler_state{Texture=<extra64>;MinFilter=POINT;MagFilter=POINT;};
float4 Read(float2 uv:TEXCOORD0):COLOR0 {return tex2D(lastS,float2(0.99,0.5));}`,
    "Pass=Show;",pass("Show","Read")));
assert.equal(resources.offscreenCount,65);
assert.equal(resources.depthTargets.length,65);
assert.equal(resources.renderTargets.find(t=>t.name==="extra64").width,4097);

// Exercise nontrivial include depth, input variables and parameter text.
for (let i=0;i<25;i++) {
    put("inc"+i+".fxsub",i<24?`#include "inc${i+1}.fxsub"\n`:"float viaInclude=1;\n");
}
const sets=Array.from({length:135},(_,i)=>"controlParam"+i);
check("parameters",screen(`
#include "inc0.fxsub"
${range(135,i=>`float c${i}:CONTROLOBJECT<string name="absent${i}.x";string item="Tr";>;`)}
float own:CONTROLOBJECT<string name="(self)";string item="Si";>;
float tr:CONTROLOBJECT<string name="(self)";string item="Tr";>;
${sets.map(s=>`float ${s}=0;`).join("\n")}
float4 Read(float2 uv:TEXCOORD0):COLOR0 {
    return (c134==0 && own==10010 && tr==1.25 && viaInclude==1 && controlParam134==1)
        ? float4(0,1,0,1) : float4(1,0,0,1);
}`,"Pass=Show;",pass("Show","Read")),
    ["--scale","1001","--opacity","1.25",...sets.flatMap(s=>["--set",s+"=1"])]);

// A non-square, bottom-up BMP. Test both forms of TEXTUREVALUE beyond
// element 256, and a sampler declared after 64 unused samplers.
const pitch=772, bmp=Buffer.alloc(54+pitch*2);
bmp.write("BM");
for(const [i,v] of [[2,bmp.length],[10,54],[14,40],[18,257],[22,2],[34,pitch*2]])bmp.writeUInt32LE(v,i);
bmp.writeUInt16LE(1,26);bmp.writeUInt16LE(24,28);
bmp[54+256*3+1]=255;
put("texels.bmp",bmp);
check("texels",screen(`
texture2D picture<string ResourceName="texels.bmp";>;
float4 flatData[514]:TEXTUREVALUE<string TextureName="picture";>;
float4 imageData[2][257]:TEXTUREVALUE<string TextureName="picture";>;
${range(65,i=>`sampler sample${i}=sampler_state{Texture=<picture>;MinFilter=POINT;MagFilter=POINT;};`)}
float4 Read(float2 uv:TEXCOORD0):COLOR0 {
    float g=flatData[513].g*imageData[1][256].g*tex2D(sample64,float2(256.5/257.0,0.75)).g;
    return float4(1-g,g,0,1);
}`,"Pass=Show;",pass("Show","Read")));
// First is read while Second is live. Third can reuse First after that
// read. A surface read before clearing can hold data from the prior frame.
// The oversized, unused declaration should never reach the GPU.
const reuse=check("reuse", screen(`
texture First:RENDERCOLORTARGET<int Width=4;int Height=4;>;
texture Second:RENDERCOLORTARGET<int Width=4;int Height=4;>;
texture Third:RENDERCOLORTARGET<int Width=4;int Height=4;>;
texture History:RENDERCOLORTARGET<int Width=4;int Height=4;>;
texture Unused:RENDERCOLORTARGET<int Width=1048576;int Height=1;>;
float4 fillRed={1,0,0,1};
float4 fillBlack={0,0,0,1};
float4 fillGreen={0,1,0,1};
sampler ReadFirst=sampler_state{Texture=<First>;MinFilter=POINT;MagFilter=POINT;};
sampler ReadSecond=sampler_state{Texture=<Second>;MinFilter=POINT;MagFilter=POINT;};
sampler ReadThird=sampler_state{Texture=<Third>;MinFilter=POINT;MagFilter=POINT;};
sampler ReadHistory=sampler_state{Texture=<History>;MinFilter=POINT;MagFilter=POINT;};
float4 CopyFirst(float2 uv:TEXCOORD0):COLOR0{return tex2D(ReadFirst,float2(0.5,0.5));}
float4 Inspect(float2 uv:TEXCOORD0):COLOR0 {
    float2 p=float2(0.5,0.5);
    return (tex2D(ReadSecond,p).r>.9 && tex2D(ReadThird,p).g>.9 && tex2D(ReadHistory,p).r==0)
        ? float4(0,1,0,1) : float4(1,0,0,1);
}`,
"RenderColorTarget0=First;ClearSetColor=fillRed;Clear=Color;"+
"RenderColorTarget0=Second;ClearSetColor=fillBlack;Clear=Color;Pass=CopyFirstPass;"+
"RenderColorTarget0=Third;ClearSetColor=fillGreen;Clear=Color;RenderColorTarget0=;Pass=FinalPass;",
pass("CopyFirstPass","CopyFirst")+pass("FinalPass","Inspect")));
const info=Object.fromEntries(reuse.renderTargets.map(t=>[t.name,t]));
assert.equal(info.Third.reusedFrom,"First");
assert.equal(info.Second.reusedFrom,null);
assert.equal(info.History.reusedFrom,null);
assert.equal(info.History.allocated,true);
assert.equal(info.Unused.allocated,false);
assert.equal(info.Unused.actual,null);
results.reuse.reusedFrom=info.Third.reusedFrom;
results.reuse.unusedAllocated=info.Unused.allocated;

// The same size is invalid for an actual attachment on the test devices.
// Verify that the diagnostic identifies both the asset and the GPU limit.
const unsupported=put("capacity.fx",screen(`
texture Oversize:RENDERCOLORTARGET<int Width=1048576;int Height=1;>;
float4 fill={0,1,0,1};
float4 Show(float2 uv:TEXCOORD0):COLOR0{return fill;}`,
"RenderColorTarget0=Oversize;ClearSetColor=fill;Clear=Color;RenderColorTarget0=;Pass=ShowResult;",
pass("ShowResult","Show")));
const limited=spawnSync(resolve(binary),["--mme-check",resolve(input),"--fx",unsupported,
    "--frame","30","--trust-fx"],{windowsHide:true,encoding:"utf8",maxBuffer:Infinity});
if(limited.error)throw limited.error;
assert.notEqual(limited.status,0);
const failure=JSON.parse(limited.stdout);
assert.equal(failure.ok,false);
assert.match(failure.error.message,/Oversize.*1048576.*GPU.*一辺 (\d+)/);
results.capacity={maxDimension:Number(/一辺 (\d+)/.exec(failure.error.message)[1])};
// Each logical image needs three physical pages, the last one shorter.
// Test both orientations, the two seams, clamp, wrap, buffer copy, and a
// depth-only clear. Losing even one record turns the output red.
const n=results.capacity.maxDimension*2+1;
const part=Math.ceil(n/3);
const probes=[0,part-1,part,2*part-1,2*part,n-1];
const sampled=probes.map(j=>`ok = ok && round(tex2Dlod(resultRead,float4((${j}.0+0.5)/${n}.0,0.5,0,1)).r)==${j}.0;`).join("\n");
const buffers=check("paged",screen(`
texture A:RENDERCOLORTARGET<int Width=1;int Height=${n};string Format="A32B32G32R32F";>;
texture B:RENDERCOLORTARGET<int Width=${n};int Height=1;string Format="A32B32G32R32F";>;
texture Z:RENDERDEPTHSTENCILTARGET<int Width=1;int Height=${n};string Format="D24S8";>;
sampler readA=sampler_state{Texture=<A>;AddressV=CLAMP;MinFilter=POINT;MagFilter=POINT;MipFilter=NONE;};
sampler resultRead=sampler_state{Texture=<B>;AddressU=WRAP;MinFilter=POINT;MagFilter=POINT;MipFilter=NONE;};
float4 WriteRows(float2 uv:TEXCOORD0):COLOR0{
    return float4(round(uv.y*${n}.0),1,0,1);
}
float4 CopyCols(float2 uv:TEXCOORD0):COLOR0{
    return tex2D(readA,float2(0.5,uv.x+0.5/${n}.0));
}
float4 TestCols(float2 uv:TEXCOORD0):COLOR0{
    bool ok=tex2D(readA,float2(0.5,-0.1)).r==0.0
        && tex2D(readA,float2(0.5,1.5)).r==${n-1}.0
        && tex2D(resultRead,float2(-0.5/${n}.0,0.5)).r==${n-1}.0;
    ${sampled}
    return ok ? float4(0,1,0,1) : float4(1,0,0,1);
}`, "RenderColorTarget0=A;RenderDepthStencilTarget=Z;ClearSetDepth=1;Clear=Depth;Pass=Rows;"+
    "RenderDepthStencilTarget=;RenderColorTarget0=B;Pass=Cols;RenderColorTarget0=;Pass=Inspect;",
    pass("Rows","WriteRows")+pass("Cols","CopyCols")+pass("Inspect","TestCols")),[],3);
assert.equal(buffers.renderTargets.find(t=>t.name==="A").height,n);
assert.equal(buffers.renderTargets.find(t=>t.name==="B").width,n);
assert.deepEqual(buffers.renderTargets.find(t=>t.name==="A").storageSize,[3,part]);
assert.deepEqual(buffers.renderTargets.find(t=>t.name==="B").storageSize,[part,3]);
assert.deepEqual(buffers.depthTargets.find(t=>t.name==="Z").storageSize,[3,part]);
console.log(JSON.stringify(results));
