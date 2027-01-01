// The left half reads mip 1. The right half disables mipmaps on the
// same intermediate texture. Source texels are a one-pixel checkerboard.
float settings : STANDARDSGLOBAL <string ScriptClass="scene";string ScriptOrder="postprocess";> = 0.8;
texture frameColor : RENDERCOLORTARGET;
texture squares : RENDERCOLORTARGET <int MipLevels=0;>;
sampler2D down = sampler_state {Texture=<squares>; MinFilter=Point; MagFilter=Point; MipFilter=Point;};
sampler2D full = sampler_state {Texture=<squares>; MinFilter=Point; MagFilter=Point; MipFilter=None;};
float2 resolution : VIEWPORTPIXELSIZE;

struct Screen { float4 clip : POSITION; float2 uv : TEXCOORD0; };
Screen vertex(float4 p : POSITION, float2 uv : TEXCOORD0) {
    Screen o;
    o.clip=p;
    o.uv=uv+0.5/resolution;
    return o;
}
float4 makePattern(float2 uv:TEXCOORD0) : COLOR0 {
    float2 cell=floor(uv*resolution);
    float val=frac((cell.x+cell.y)*0.5)*2.0;
    return float4(val,val,val,1.0);
}
float4 fetchLevel(sampler2D image,float2 uv) {
    return tex2Dlod(image,float4(uv,0,1));
}
float4 compareLevels(float2 uv:TEXCOORD0) : COLOR0 {
    return uv.x<0.5 ? fetchLevel(down,uv) : fetchLevel(full,uv);
}
technique Compare <
    string Script="RenderColorTarget0=frameColor;ScriptExternal=Color;"
                  "RenderColorTarget0=squares;Pass=Source;"
                  "RenderColorTarget0=;Pass=Show;";
> {
    pass Source <string Script="Draw=Buffer;";> {
        VertexShader=compile vs_3_0 vertex();
        PixelShader=compile ps_3_0 makePattern();
    }
    pass Show <string Script="Draw=Buffer;";> {
        VertexShader=compile vs_3_0 vertex();
        PixelShader=compile ps_3_0 compareLevels();
    }
}
