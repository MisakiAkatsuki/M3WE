#pragma once
namespace link3 {
// AE supplies pitched, premultiplied BGRA floats, including sub-rectangles.
// Quantize through AE's 0..32768 convention on 16-bpc projects. The two
// buffers agree on channel order and alpha, so no colour transform is needed.
class MetalPixels {
    id<MTLComputePipelineState> unpack=nil,pack=nil;
    struct Layout { uint32_t stride,pitch,width,height,left,top,depth; };
    static constexpr const char* source=R"MSL(
#include <metal_stdlib>
using namespace metal;
struct Layout { uint stride,pitch,width,height,left,top,depth; };
kernel void unpackFrame(device const uchar4 *bytes [[buffer(0)]],
                        device float4 *pixels [[buffer(1)]],
                        constant Layout &s [[buffer(2)]],
                        uint2 p [[thread_position_in_grid]]) {
    if(p.x>=s.width || p.y>=s.height)return;
    uint4 v=uint4(bytes[(p.y+s.top)*s.stride+p.x+s.left]);
    pixels[p.y*s.pitch+p.x]=s.depth==16 ?
        float4((v*32768u+127u)/255u)*(1.f/32768.f) : float4(v)*(1.f/255.f);
}
kernel void packFrame(device uchar4 *bytes [[buffer(0)]],
                      device const float4 *pixels [[buffer(1)]],
                      constant Layout &s [[buffer(2)]],
                      uint2 p [[thread_position_in_grid]]) {
    if(p.x>=s.width || p.y>=s.height)return;
    float4 v=pixels[p.y*s.pitch+p.x];
    v=select(float4(0.f),min(v,1.f),v>0.f);
    bytes[(p.y+s.top)*s.stride+p.x+s.left]=uchar4(v*255.f+0.5f);
}
)MSL";
public:
    void init(id<MTLDevice> device){
        NSError *error=nil;
        MTLCompileOptions *options=[MTLCompileOptions new];
        options.fastMathEnabled=NO;
        id<MTLLibrary> lib=[device newLibraryWithSource:[NSString stringWithUTF8String:source]
                                               options:options error:&error];
        check(lib!=nil,"Metal シェーダーを読み込めません");
        unpack=[device newComputePipelineStateWithFunction:[lib newFunctionWithName:@"unpackFrame"] error:&error];
        pack=[device newComputePipelineStateWithFunction:[lib newFunctionWithName:@"packFrame"] error:&error];
        check(pack && unpack,"Metal シェーダーを準備できません");
    }
    void convert(id<MTLCommandQueue> queue,id<MTLBuffer> frame,id<MTLBuffer> surface,
                 int stride,int pitch,int w,int h,int left,int top,int depth,bool toAE) const {
        check(queue && frame && surface && frame.device==queue.device && surface.device==queue.device &&
              w>0 && h>0 && left>=0 && top>=0 && pitch>=w && int64_t(left)+w<=stride &&
              (size_t(top)+h)*stride*4<=frame.length &&
              ((size_t(h)-1)*pitch+w)*16<=surface.length,
              "Metal 画像の範囲またはデバイスが不正です");
        Layout layout{uint32_t(stride),uint32_t(pitch),uint32_t(w),uint32_t(h),
                      uint32_t(left),uint32_t(top),uint32_t(depth)};
        auto pipeline=toAE?unpack:pack;
        id<MTLCommandBuffer> command=[queue commandBuffer];
        id<MTLComputeCommandEncoder> encoder=[command computeCommandEncoder];
        check(encoder!=nil,"Metal コマンドを開始できません");
        [encoder setComputePipelineState:pipeline];
        [encoder setBuffer:frame offset:0 atIndex:0];
        [encoder setBuffer:surface offset:0 atIndex:1];
        [encoder setBytes:&layout length:sizeof(layout) atIndex:2];
        NSUInteger x=pipeline.threadExecutionWidth;
        NSUInteger y=std::min<NSUInteger>(8,pipeline.maxTotalThreadsPerThreadgroup/x);
        [encoder dispatchThreadgroups:MTLSizeMake((w+x-1)/x,(h+y-1)/y,1)
                threadsPerThreadgroup:MTLSizeMake(x,y,1)];
        [encoder endEncoding];
        [command commit];
        // Wait for only this transfer before the renderer may reuse the slot.
        [command waitUntilCompleted];
        check(command.status==MTLCommandBufferStatusCompleted,"Metal の画像変換に失敗しました");
    }
};
} // namespace link3
