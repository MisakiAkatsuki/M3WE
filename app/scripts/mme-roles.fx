// zplot writes 1/4, confirmed via the red channel on the model.
// Cyan selects specific subsets, orange the remaining ones. Outlines are
// magenta and ground projections green in the --roles calibration scene.
float4x4 vp : WORLDVIEWPROJECTION;
float4x4 lightVP : WORLDVIEWPROJECTION < string Object="Light"; >;
float4 ink : EDGECOLOR;
float4 floorColor : GROUNDSHADOWCOLOR;
sampler2D depthMap : register(s0);
struct Vertex { float4 p : POSITION; float4 q : TEXCOORD0; };
Vertex ModelVS(float4 pos:POSITION) {
    Vertex o;
    o.p=mul(pos,vp);
    o.q=mul(pos,lightVP);
    return o;
}
float4 DepthVS(float4 pos:POSITION):POSITION { return mul(pos,lightVP); }
float4 DepthPS():COLOR0 { return float4(0.25,0,0,1); }
float4 EdgePS():COLOR0 { return ink; }
float4 FloorPS():COLOR0 { return float4(0,floorColor.r*2,0,1); }
float4 FlatPS():COLOR0 { return float4(0,0,1,1); }
float4 BodyPS(Vertex v,uniform bool part):COLOR0 {
    float2 uv = v.q.xy / v.q.w * float2(0.5,-0.5)+0.5;
    float z = tex2D(depthMap,uv).r;
    return part ? float4(z,1,1,1):float4(z,0.5,0,1);
}
technique Flat <string MMDPass="object";> {
    pass P { VertexShader=compile vs_3_0 ModelVS(); PixelShader=compile ps_3_0 FlatPS(); }
}
technique Marked <string MMDPass="object_ss";string Subset="0-1,4,8-";> {
    pass P { VertexShader=compile vs_3_0 ModelVS(); PixelShader=compile ps_3_0 BodyPS(true); }
}
technique Rest <string MMDPass="object_ss";> {
    pass P { VertexShader=compile vs_3_0 ModelVS(); PixelShader=compile ps_3_0 BodyPS(false); }
}
technique Plot <string MMDPass="zplot";> {
    pass P { AlphaBlendEnable=false; VertexShader=compile vs_3_0 DepthVS(); PixelShader=compile ps_3_0 DepthPS(); }
}
technique Stroke <string MMDPass="edge";> {
    pass P { VertexShader=compile vs_3_0 ModelVS(); PixelShader=compile ps_3_0 EdgePS(); }
}
technique Floor <string MMDPass="shadow";> {
    pass P { VertexShader=compile vs_3_0 ModelVS(); PixelShader=compile ps_3_0 FloorPS(); }
}
