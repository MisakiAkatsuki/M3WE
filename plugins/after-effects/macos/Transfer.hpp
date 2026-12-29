#pragma once
#include "MetalPixels.hpp"

namespace link3 {
class TransferDevice {
    using Suite=RenderSuite<PF_GPUDeviceSuite1>;
    id<MTLDevice> device=nil;
    MetalPixels pixels;
    uint64_t registry=0;
    struct Mapping {
        uint64_t session=0,generation=0;
        id<MTLBuffer> buffer=nil;
    };
    mutable std::mutex lock;
    mutable std::array<Mapping,2*SharedFrame::perWorker> mappings{};
    id<MTLBuffer> sharedBuffer(const SharedFrame& f) const {
        std::lock_guard guard(lock);
        auto& m=mappings.at(f.index());
        if(m.session!=f.session || m.generation!=f.desc.generation){
            auto ptr=m3we_frame_import((__bridge void*)device,f.local->fd,uint32_t(f.slot),f.desc.capacity);
            check(ptr!=nullptr,"Metal 共有画像を開けません");
            m.buffer=(__bridge_transfer id<MTLBuffer>)ptr;
            m.session=f.session;
            m.generation=f.desc.generation;
            trace("shared-map",int(f.lane),0,int(f.desc.backend));
        }
        return m.buffer;
    }
    void init(PF_InData *in,A_u_long index){
        Suite suite(in,kPFGPUDeviceSuite,kPFGPUDeviceSuiteVersion1);
        PF_GPUDeviceInfo info{};
        host(suite->GetDeviceInfo(in->effect_ref,index,&info));
        check(info.compatibleB && info.devicePV && info.device_framework==renderFramework,
              "Metal デバイスを利用できません");
        device=(__bridge id<MTLDevice>)info.devicePV;
        pixels.init(device);
        auto option=getenv("SM_LINK_SHARED");
        if(device.hasUnifiedMemory && (!option || strcmp(option,"0"))){
            registry=device.registryID;
            trace("shared-capable");
        }
    }
public:
    uint64_t adapter() const noexcept {return registry;}
    static void setup(PF_InData *in,PF_OutData *out,PF_GPUDeviceSetupExtra *extra) noexcept {
        extra->output->gpu_data=nullptr;
        out->out_flags2=0;
        trace("device",-1,0,extra->input->what_gpu);
        if(extra->input->what_gpu!=renderFramework)return;
        @autoreleasepool {
            try {
                auto d=std::make_unique<TransferDevice>();
                d->init(in,extra->input->device_index);
                extra->output->gpu_data=d.release();
                out->out_flags2=PF_OutFlag2_SUPPORTS_GPU_RENDER_F32;
                trace("metal-ready");
            } catch (...) {
                trace("metal-unavailable");
            }
        }
    }
    static void setdown(PF_GPUDeviceSetdownExtra *extra) noexcept {
        delete static_cast<TransferDevice*>(extra->input->gpu_data);
    }
    void transfer(PF_InData *in,A_u_long index,PF_EffectWorld *world,int stride,
                  int left,int top,void *packed,size_t bytes,PixelTransfer flow,int depth,
                  const SharedFrame *shared=nullptr) const {
        const bool toAE=flow!=PixelTransfer::Input;
        @autoreleasepool {
            const auto ref=in->effect_ref;
            Suite suite(in,kPFGPUDeviceSuite,kPFGPUDeviceSuiteVersion1);
            PF_GPUDeviceInfo info{};
            host(suite->GetDeviceInfo(ref,index,&info));
            check((__bridge id<MTLDevice>)info.devicePV==device && info.command_queuePV,
                  "描画中に Metal デバイスが切り替わりました");
            auto queue=(__bridge id<MTLCommandQueue>)info.command_queuePV;
            RenderSuite<PF_WorldSuite2> worlds(in,kPFWorldSuite,kPFWorldSuiteVersion2);
            PF_PixelFormat format{};
            host(worlds->PF_GetPixelFormat(world,&format));
            int w=world->width,h=world->height,pitch=world->rowbytes/16;
            check(format==PF_PixelFormat_GPU_BGRA128 && pitch>=w && world->rowbytes%16==0 &&
                  w>0 && h>0 && left>=0 && top>=0 && int64_t(left)+w<=stride &&
                  (size_t(top)+h)*stride*4<=bytes,"Metal 描画領域が不正です");
            void *memory=nullptr;
            host(suite->GetGPUWorldData(ref,world,&memory));
            id<MTLBuffer> surface=(__bridge id<MTLBuffer>)memory;
            id<MTLBuffer> frame=nil;
            if(shared){
                check(shared->valid() && shared->luid==registry && shared->width==stride &&
                      size_t(shared->height)*stride*4==bytes,"共有画像のサイズが一致しません");
                stride=int(shared->desc.pitch/4);
                frame=sharedBuffer(*shared);
            }else{
                check(packed!=nullptr,"転送画像がありません");
                frame=[device newBufferWithBytes:packed length:bytes options:MTLResourceStorageModeShared];
            }
            pixels.convert(queue,frame,surface,stride,pitch,w,h,left,top,depth,toAE);
            if(!shared && !toAE)memcpy(packed,frame.contents,bytes);
            double time=in->time_scale?double(in->current_time)/in->time_scale:0;
            if(shared)trace(toAE?"direct-metal":"direct-pack",int(shared->lane),time,int(shared->slot));
            if(toAE && renderLog().verifyPixels){
                // AE may give us a private (GPU-only) world.
                id<MTLBuffer> copy=[device newBufferWithLength:size_t(w)*h*16 options:MTLResourceStorageModeShared];
                if(!copy)return;
                auto cmd=[queue commandBuffer];
                auto blit=[cmd blitCommandEncoder];
                for(int y=0;y<h;++y)
                    [blit copyFromBuffer:surface sourceOffset:size_t(y)*pitch*16
                              toBuffer:copy destinationOffset:size_t(y)*w*16 size:size_t(w)*16];
                [blit endEncoding]; [cmd commit]; [cmd waitUntilCompleted];
                if(cmd.status!=MTLCommandBufferStatusCompleted)return;
                int mismatches=0;
                for(int y=0;y<h;++y){
                    auto src=static_cast<const BYTE*>(frame.contents)+4*(size_t(top+y)*stride+left);
                    auto dst=static_cast<const float*>(copy.contents)+4*size_t(y)*w;
                    for(int i=0;i<w*4;++i)
                        mismatches+=dst[i]!=(depth==16 ? float((uint32_t(src[i])*32768+127)/255)/32768.f :
                                                         float(src[i])*(1.f/255.f));
                }
                trace("verified",-1,time,mismatches);
            }
        }
    }
};
} // namespace link3
