// Numeric API checks. Supply a private empty working directory. Only these
// generated shaders are trusted. This command does not save or play media.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import assert from "node:assert/strict";

const [binary, input, folder] = process.argv.slice(2);
if (!folder) throw Error("node check-mme-texels.mjs M3WE PROJECT NEW_WORK_DIR");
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

// A 4 x 2 bottom-up 24-bit BMP and a 16 x 16 top-down TGA have different
// row layouts. Coordinates and first/last rows are encoded independently.
const bmp = Buffer.alloc(54+24);
bmp.write("BM");
for (const [k,n] of [[2,bmp.length],[10,54],[14,40],[18,4],[22,2],[34,24]]) bmp.writeUInt32LE(n,k);
bmp.writeUInt16LE(1,26);
bmp.writeUInt16LE(24,28);
for(let y=0;y<2;y++) for(let x=0;x<4;x++) bmp.set([17,255*y,85*x],54+((1-y)*4+x)*3);
writeFileSync(join(dir,"grid.bmp"),bmp,{flag:"wx"});
const tga=Buffer.alloc(18+256*3);
tga[2]=2; tga[12]=16; tga[14]=16; tga[16]=24; tga[17]=32;
for(let i=0;i<=255;i++)tga.set([255-i,(i&15)*17,i],18+3*i);
writeFileSync(join(dir,"cells.tga"),tga,{flag:"wx"});

// The producer has no sampler. A differently annotated shared resource
// with the same spelling cannot inherit either data or dimensions.
const producer=shader("provide",screen(`
shared texture2D cells <string ResourceName="cells.tga"; int MipLevels=1;>;
shared texture2D independent:RENDERCOLORTARGET<int Width=12; int Height=18;>;
`, "float4(0,0,1,1)"));
const reader=shader("values",screen(`
static const int side=16;
float4 tbl[side*side] : TEXTUREVALUE < string TextureName="cells"; >;
float4 grid[2][4] : TEXTUREVALUE < string TextureName="blocks"; >;
float4 flat[8] : TEXTUREVALUE < string TextureName="blocks"; >;
shared texture2D cells;
texture2D blocks < string ResourceName="grid.bmp"; string Format="D3DFMT_R16F"; int Levels=1; >;
shared texture2D independent:OFFSCREENRENDERTARGET<int Width=4; int Height=2; float4 ClearColor={0,1,0,1}; string DefaultEffect="*=hide;";>;
sampler seen=sampler_state{ Texture=<independent>; MinFilter=Point; MagFilter=Point; };
bool valid(){
    return all(abs(grid[1][2]*255-float4(170,255,17,255))<0.01) &&
      all(abs(grid[0][1]-flat[1])<0.001) && all(abs(grid[1][0]-flat[4])<0.001) &&
      all(abs(tbl[15]*255-float4(15,255,240,255))<0.01) &&
      all(abs(tbl[16]*255-float4(16,0,239,255))<0.01) &&
      all(abs(tbl[255]*255-float4(255,255,0,255))<0.01);
}
`, "tex2D(seen,uv)").replace("o.pos=p;", "o.pos=valid()?p:float4(4,4,4,1);"));
const lookup=check("arrays",producer,["--fx",reader]);
assert.equal(lookup.rgbaSha256,solid([0,255,0]));
assert.ok(lookup.programs[0].sharedOutputs.includes("cells"));
assert.ok(lookup.programs[1].sharedInputs.includes("cells"));
assert.ok(!lookup.programs[1].sharedOutputs.includes("cells"));
assert.ok(lookup.programs[1].sharedOutputs.includes("independent"));
assert.deepEqual(lookup.programs[1].skippedTechniques,[]);
const missing=shader("missing",screen(`
float4 accessory:CONTROLOBJECT<string name="AbsentItem_F7A1.x";>;
float4 model:CONTROLOBJECT<string name="AbsentBody_F7A1.pmd";>;
float4x4 world:CONTROLOBJECT<string name="AbsentBody_F7A1.pmd";>;
bool ok(){
    return all(accessory==float4(0,0,0,1)) && all(model==float4(0,0,0,1))
        && all(world[0]==float4(1,0,0,0)) && all(world[1]==float4(0,1,0,0))
        && all(world[2]==float4(0,0,1,0)) && all(world[3]==float4(0,0,0,1));
}
`, "ok()?float4(0,1,0,1):float4(1,0,0,1)"));
assert.equal(check("missing",missing).rgbaSha256,solid([0,255,0]));
console.log(JSON.stringify({dims,results}));
