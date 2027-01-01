// Numeric resource checks for adapters supporting 16K 2D textures. The
// generated effect uses just three samplers, no rendered image is written.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";

const [binary, input, folder] = process.argv.slice(2);
if (!folder) throw Error("node check-mme-asset-limits.mjs M3WE PROJECT NEW_WORK_DIR");
const dir = resolve(folder);
if (!existsSync(dir)) mkdirSync(dir);
assert.deepEqual(readdirSync(dir), [], "select an empty directory");
function put(name, data) {
    const file = join(dir, name);
    writeFileSync(file, data, { flag: "wx" });
    return file;
}

// Legacy RGBA8 DDS. Only the last level is green; clamping to level 13 fails.
const width = 16384;
const dds = Buffer.alloc(128 + (2 * width - 1) * 4);
dds.write("DDS ");
for (const [i, v] of [[4,124],[8,0x2100f],[12,1],[16,width],[20,width*4],
    [28,15],[76,32],[80,4],[84,32],[108,0x401008]]) {
    dds.writeUInt32LE(v, i);
}
dds.set([0,255,0,255], dds.length - 4);
put("mips.dds", dds);

// Truecolor DIB with an optional color table larger than 65536 entries.
const colors = 65537;
const dib = Buffer.alloc(40 + 4*colors + 4);
for (const [i,v] of [[0,40],[4,1],[8,1],[12,0x180001],[20,4],[32,colors]]) {
    dib.writeUInt32LE(v, i);
}
dib[dib.length - 3] = 255;
put("table.dib", dib);

// 10 ms per frame. The first 16384 are red and the last is green.
const header = Buffer.from("47494638396101000100800000ff000000ff00", "hex");
const red = Buffer.from("21f90400010000002c0000000001000100000202440100", "hex");
const green = Buffer.from(red);
green[green.length - 3] = 0x4c;
put("last.gif", Buffer.concat([header, Buffer.alloc(16384 * red.length, red), green, Buffer.of(0x3b)]));

const fx = put("assets.fx", `float Script:STANDARDSGLOBAL<string ScriptClass="scene"; string ScriptOrder="postprocess";> = 0.8;
texture sceneColor:RENDERCOLORTARGET;
float seekTime = 163.845;
texture2D wide <string ResourceName="mips.dds"; int Width=16384; int MipLevels=15;>;
texture2D paletteImage <string ResourceName="table.dib";>;
texture movie:ANIMATEDTEXTURE <string ResourceName="last.gif"; string SeekVariable="seekTime";>;
sampler2D wideS=sampler_state{Texture=<wide>; MipFilter=Point;};
sampler2D paletteS=sampler_state{Texture=<paletteImage>;};
sampler2D movieS=sampler_state{Texture=<movie>;};
float4 VS(float4 p:POSITION):POSITION{return p;}
float4 PS():COLOR0{
    float2 uv=float2(.5,.5);
    float a=tex2Dlod(wideS,float4(uv,0,14)).g;
    float b=tex2D(paletteS,uv).g;
    float c=tex2D(movieS,uv).g;
    return float4(1-a,b*c,1-c,1);
}
technique Show<string Script="RenderColorTarget0=sceneColor;ScriptExternal=Color;RenderColorTarget0=;Pass=P;";>{
    pass P<string Script="Draw=Buffer;";>{
        AlphaBlendEnable=false; ZEnable=false; CullMode=None;
        VertexShader=compile vs_3_0 VS();
        PixelShader=compile ps_3_0 PS();
    }
}`);
const args = ["--mme-check", resolve(input), "--fx", fx, "--frame", "30", "--trust-fx"];
const { error, status, stdout, stderr } = spawnSync(resolve(binary), args, { windowsHide:true, encoding:"utf8" });
if (error) throw error;
if (status !== 0) throw Error(stderr + stdout);
const r = JSON.parse(stdout);
assert.ok(r.ok && r.authorized && r.applied && r.status === "rendered");
assert.ok(r.width > 0 && r.height > 0);
const hash = createHash("sha256");
const row = Buffer.alloc(r.width*4, Buffer.of(0,255,0,255));
for (let i=0; i<r.height; ++i) hash.update(row);
assert.equal(r.rgbaSha256, hash.digest("hex"));
console.log(JSON.stringify({width:r.width,height:r.height,ddsWidth:width,mipLevels:15,
    dibColors:colors,gifFrames:16385,rgbaSha256:r.rgbaSha256}));
