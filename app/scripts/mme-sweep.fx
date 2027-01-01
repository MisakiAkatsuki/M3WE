// Scene postprocess sample for M3WE --mme-render. Mix controls the strength.
float settings : STANDARDSGLOBAL <
    string ScriptClass = "scene";
    string ScriptOrder = "postprocess";
> = 0.8;

texture frameColor : RENDERCOLORTARGET;
texture frameDepth : RENDERDEPTHSTENCILTARGET;
sampler imageSampler = sampler_state {
    Texture = <frameColor>;
    AddressU = Clamp;
    AddressV = Clamp;
    MinFilter = Linear;
    MagFilter = Linear;
};

float2 resolution : VIEWPORTPIXELSIZE;
float seconds : TIME;
float Mix = 1;
float4 paper = float4(1,1,1,1);
float farZ = 1;

struct Screen {
    float4 clip : POSITION;
    float2 uv : TEXCOORD0;
};
Screen vertex(float4 position : POSITION, float2 uv : TEXCOORD0) {
    Screen o;
    o.clip = position;
    o.uv = uv + 0.5 / resolution;
    return o;
}
float4 tint(float2 uv : TEXCOORD0) : COLOR0 {
    float3 source = tex2D(imageSampler, uv).rgb;
    float tone = dot(source,float3(0.2126,0.7152,0.0722));
    float3 palette = lerp(float3(0.035,0.045,0.18),float3(0.18,0.81,0.75),smoothstep(0,0.62,tone));
    palette = lerp(palette,float3(1,0.96,0.73),smoothstep(0.6,1,tone));
    float sweep = 0.5 - 0.65*cos(seconds*3.14159265);
    float weight = 1-smoothstep(sweep-0.1,sweep+0.1,uv.x);
    return float4(lerp(source,palette,weight*saturate(Mix)),1);
}

technique Preview <
    string Script =
        "RenderColorTarget0=frameColor;RenderDepthStencilTarget=frameDepth;"
        "ClearSetColor=paper;ClearSetDepth=farZ;Clear=Color;Clear=Depth;"
        "ScriptExternal=Color;"
        "RenderColorTarget0=;RenderDepthStencilTarget=;Pass=Grade;";
> {
    pass Grade <string Script = "Draw=Buffer;";> {
        VertexShader = compile vs_3_0 vertex();
        PixelShader = compile ps_3_0 tint();
    }
}
