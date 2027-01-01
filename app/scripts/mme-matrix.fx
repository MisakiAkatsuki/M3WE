// Off-stripe matrix and light measurements, six fixed-point bytes per number.
// The viewport is divided into 16x20 blocks. Top: sign, integer, fraction 1:65536.
// Bottom: matching low bytes of the same value. Sample only the block centers.
float Standard:STANDARDSGLOBAL<
 string ScriptOutput="color";
 string ScriptClass="scene";
 string ScriptOrder="postprocess";
> = 0.8;
float4x4 LVP : VIEWPROJECTION <string Object="Light";>;
float4x4 LV : VIEW <string Object="Light";>;
float4x4 LP : PROJECTION <string Object="Light";>;
float4x4 LWVP : WORLDVIEWPROJECTION <string Object="Light";>;
float4x4 CV : VIEW <string Object="Camera";>;
float4x4 CP : PROJECTION <string Object="Camera";>;
float4x4 CVP : VIEWPROJECTION <string Object="Camera";>;
float4x4 W : WORLD;
float3 LightVec : DIRECTION <string Object="Light";>;
float3 LightRgb : DIFFUSE <string Object="Light";>;
float3 CamDir : DIRECTION <string Object="Camera";>;
float3 Eye : POSITION <string Object="Camera";>;
float2 Size : VIEWPORTPIXELSIZE;
float tick : TIME;
float dt : ELAPSEDTIME;
float4x4 selfMatrix : CONTROLOBJECT <string name="(self)";>;
texture InputSurface:RENDERCOLORTARGET;
struct V { float4 p:POSITION; float2 uv:TEXCOORD0; };
V inspectVS(float4 p:POSITION,float2 uv:TEXCOORD0) {
    V ss; ss.p=p; ss.uv=uv+0.5/Size; return ss;
}
float4 inspectPS(float2 uv:TEXCOORD0):COLOR0 {
    float stripe=floor(uv.y*20);
    float col=floor(uv.x*16);
    float row=floor(col/4);
    float n=col-4*row;
    float id=stripe-10*floor(stripe/10);
    float4x4 m=LVP;
    if (id==1) m=LV;
    if (id==2) m=LP;
    if (id==3) m=LWVP;
    if (id==4) m=CV;
    if (id==5) m=CP;
    if (id==6) m=CVP;
    if (id==7) m=W;
    if (id==8) m=selfMatrix;
    if (id==9) m=float4x4(float4(Eye,tick),float4(CamDir,dt),float4(LightVec,1),float4(LightRgb,-3.14159265));
    float4 v=row<2.0?(row<1.0?m[0]:m[1]):(row<3.0?m[2]:m[3]);
    float value=n<2.0?(n<1.0?v.x:v.y):(n<3.0?v.z:v.w);
    float a=abs(value);
    float3 bytes=float3(floor(a)+(value<0?128.0:0.0),floor(frac(a)*256.),floor(frac(a*256.)*256.));
    if (stripe>=10) bytes=floor(frac(a*float3(65536.,16777216.,4294967296.))*256.);
    return float4(bytes*(1./255.),1.);
}
technique Inspect <
    string Script="RenderColorTarget=InputSurface;ScriptExternal=Color;RenderColorTarget=;Pass=Draw;";
>{
 pass Draw <string Script="Draw=Buffer;";> {
   AlphaBlendEnable=false; ZEnable=false;ZWriteEnable=false;
   VertexShader=compile vs_3_0 inspectVS();
   PixelShader=compile ps_3_0 inspectPS();
 }
}
