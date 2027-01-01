float4x4 M : WORLDVIEWPROJECTION;
struct Vertex { float4 pos : POSITION; };
Vertex VS(float4 p : POSITION) {
    Vertex result;
    result.pos = mul(p, M);
    return result;
}
float4 Red(Vertex v) : COLOR0 { return float4(1,0,0,1); }
float4 Green(Vertex v) : COLOR0 { return float4(0,1,1,1); }
technique Lit <string MMDPass="object";> {
    pass RedChannel {
        AlphaBlendEnable = false;
        VertexShader = compile vs_3_0 VS();
        PixelShader = compile ps_3_0 Red();
    }
    pass GreenChannel {
        ZWriteEnable = false;
        ZFunc = Equal;
        ColorWriteEnable = GREEN;
        AlphaBlendEnable = false;
        VertexShader = compile vs_3_0 VS();
        PixelShader = compile ps_3_0 Green();
    }
}
