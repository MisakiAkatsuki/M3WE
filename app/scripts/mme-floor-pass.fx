float4x4 M : WORLDVIEWPROJECTION;
struct Vertex { float4 pos : POSITION; };
Vertex VS(float4 p : POSITION) {
    Vertex result;
    result.pos = mul(p, M);
    return result;
}
float4 Blue(Vertex v) : COLOR0 { return float4(0,0,1,1); }
technique Lit <string MMDPass="object";> {
    pass BlueChannel {
        AlphaBlendEnable = false;
        VertexShader = compile vs_3_0 VS();
        PixelShader = compile ps_3_0 Blue();
    }
}
