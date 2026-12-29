#pragma once
#include "AEHost.hpp"
#include "RenderWorkers.hpp"
#include "AE_EffectGPUSuites.h"
#ifndef __APPLE__
#include <cuda.h>
#include <memory>
#include "TransferBinary.h"
#endif

namespace link3 {
enum class PixelTransfer { Input, Image, Adjustment };
template<class S> class RenderSuite {
    SPBasicSuite *basic;
    const char *key;
    int version;
    const void *ptr=nullptr;
public:
    RenderSuite(PF_InData *in,const char *name,int ver):basic(in->pica_basicP),key(name),version(ver) {
        host(basic->AcquireSuite(key,version,&ptr));
    }
    ~RenderSuite(){if(ptr)basic->ReleaseSuite(key,version);}
    RenderSuite(const RenderSuite&)=delete;
    const S *operator->()const{return static_cast<const S*>(ptr);}
};

#ifdef __APPLE__
} // namespace link3
#include "../macos/Transfer.hpp"
#else
// An AE-managed CUDA device owns its own module. No dependency on a local
// Toolkit, cudart or a particular driver at plug-in load time.
class TransferDevice {
    struct Driver {
        HMODULE value=LoadLibraryExW(L"nvcuda.dll",nullptr,LOAD_LIBRARY_SEARCH_SYSTEM32);
        ~Driver(){if(value)FreeLibrary(value);}
        template<class T>T symbol(const char *name)const {
            auto f=value?GetProcAddress(value,name):nullptr;
            check(f!=nullptr,"CUDA ドライバーを利用できません");
            return reinterpret_cast<T>(f);
        }
        template<class T>T optional(const char *name) const {
            return reinterpret_cast<T>(value?GetProcAddress(value,name):nullptr);
        }
    } driver;
    const decltype(&cuCtxGetCurrent) current=driver.symbol<decltype(current)>("cuCtxGetCurrent");
    const decltype(&cuCtxPushCurrent) push=driver.symbol<decltype(push)>("cuCtxPushCurrent_v2");
    const decltype(&cuCtxPopCurrent) pop=driver.symbol<decltype(pop)>("cuCtxPopCurrent_v2");
    const decltype(&cuModuleLoadData) load=driver.symbol<decltype(load)>("cuModuleLoadData");
    const decltype(&cuModuleUnload) unload=driver.symbol<decltype(unload)>("cuModuleUnload");
    const decltype(&cuModuleGetFunction) function=driver.symbol<decltype(function)>("cuModuleGetFunction");
    const decltype(&cuMemcpyHtoDAsync) upload=driver.symbol<decltype(upload)>("cuMemcpyHtoDAsync_v2");
    const decltype(&cuMemcpyDtoHAsync) download=driver.symbol<decltype(download)>("cuMemcpyDtoHAsync_v2");
    const decltype(&cuLaunchKernel) launch=driver.symbol<decltype(launch)>("cuLaunchKernel");
    const decltype(&cuStreamSynchronize) sync=driver.symbol<decltype(sync)>("cuStreamSynchronize");
    // Optional driver methods. A driver without external-memory support
    // can still run the staged CUDA conversion.
    const decltype(&cuCtxGetDevice) getDevice=driver.optional<decltype(getDevice)>("cuCtxGetDevice");
    const decltype(&cuDeviceGetLuid) getLuid=driver.optional<decltype(getLuid)>("cuDeviceGetLuid");
    const decltype(&cuImportExternalMemory) importMemory=driver.optional<decltype(importMemory)>("cuImportExternalMemory");
    const decltype(&cuExternalMemoryGetMappedBuffer) mapMemory=driver.optional<decltype(mapMemory)>("cuExternalMemoryGetMappedBuffer");
    const decltype(&cuDestroyExternalMemory) destroyMemory=driver.optional<decltype(destroyMemory)>("cuDestroyExternalMemory");
    const decltype(&cuMemFree) freeMemory=driver.optional<decltype(freeMemory)>("cuMemFree_v2");
    const decltype(&cuMemsetD8Async) clearMemory=driver.optional<decltype(clearMemory)>("cuMemsetD8Async");
    CUcontext context{};
    CUmodule module{};
    CUfunction pack{},unpack{};
    uint64_t luid=0;
    struct Mapping {
        uint64_t session{},generation{};
        CUexternalMemory memory{};
        CUdeviceptr ptr{};
    };
    // Entries are only accessed in AE's GPU callbacks, one per outstanding
    // worker slot. The slot cannot be issued again until stream completion.
    mutable std::array<Mapping,2*SharedFrame::perWorker> imports{};
    void release(Mapping& m) const noexcept {
        if(m.ptr)freeMemory(m.ptr);
        if(m.memory)destroyMemory(m.memory);
        m={};
    }
    CUdeviceptr sharedBuffer(const SharedFrame& f) const {
        check(luid && f.luid==luid && f.index()<imports.size(),"GPU の共有先が異なります");
        auto& m=imports[f.index()];
        if(m.ptr && m.session==f.session && m.generation==f.desc.generation)return m.ptr;
        release(m);
        CUDA_EXTERNAL_MEMORY_HANDLE_DESC desc{};
        desc.type=f.desc.backend==1 ? CU_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_WIN32 :
                                     CU_EXTERNAL_MEMORY_HANDLE_TYPE_D3D12_RESOURCE;
        desc.handle.win32.handle=f.local.value;
        desc.size=f.desc.allocation;
        desc.flags=CUDA_EXTERNAL_MEMORY_DEDICATED;
        CUexternalMemory mem{};
        cuda(importMemory(&mem,&desc));
        CUDA_EXTERNAL_MEMORY_BUFFER_DESC buffer{};
        buffer.size=f.desc.capacity;
        CUdeviceptr ptr{};
        auto result=mapMemory(&ptr,mem,&buffer);
        if(result!=CUDA_SUCCESS){destroyMemory(mem);cuda(result);}
        m={f.session,f.desc.generation,mem,ptr};
        trace("shared-map",int(f.lane),0,int(f.desc.backend));
        return m.ptr;
    }

    static void cuda(CUresult r) {
        if(r!=CUDA_SUCCESS){
            trace("cuda-error",-1,0,int(r));
            throw std::runtime_error("CUDA の画像転送に失敗しました ("+number(int(r))+")");
        }
    }
    // AE holds exclusive access for SMART_RENDER_GPU. Manage only the
    // thread's current context, including during setup and teardown.
    class Scope {
        const TransferDevice& device;
        bool pushed=false;
    public:
        explicit Scope(const TransferDevice& d):device(d) {
            CUcontext active{};
            cuda(d.current(&active));
            if(active!=d.context){cuda(d.push(d.context));pushed=true;}
        }
        ~Scope(){if(pushed){CUcontext prior{};device.pop(&prior);}}
    };
    using Suite=RenderSuite<PF_GPUDeviceSuite1>;
    struct Buffer {
        const Suite& suite;
        PF_ProgPtr ref;
        A_u_long index;
        void *data=nullptr;
        ~Buffer(){if(data)suite->FreeDeviceMemory(ref,index,data);}
    };

    void init(PF_InData *in,A_u_long index) {
        Suite suite(in,kPFGPUDeviceSuite,kPFGPUDeviceSuiteVersion1);
        PF_GPUDeviceInfo info{};
        host(suite->GetDeviceInfo(in->effect_ref,index,&info));
        check(info.compatibleB && info.contextPV && info.device_framework==PF_GPU_Framework_CUDA,
              "CUDA デバイスを利用できません");
        context=static_cast<CUcontext>(info.contextPV);
        Scope scope(*this);
        cuda(load(&module,transferBinary));
        cuda(function(&unpack,module,"unpackFrame"));
        cuda(function(&pack,module,"packFrame"));
        wchar_t option[2]{};
        if(GetEnvironmentVariableW(L"SM_LINK_SHARED",option,2)==1 && option[0]==L'0')return;
        CUdevice dev{};
        unsigned mask=0;
        uint64_t id=0;
        if(importMemory && mapMemory && destroyMemory && freeMemory && clearMemory && getLuid && getDevice &&
           getDevice(&dev)==CUDA_SUCCESS && getLuid(reinterpret_cast<char*>(&id),&mask,dev)==CUDA_SUCCESS &&
           mask && !(mask & (mask-1))){
            luid=id;
            trace("shared-capable");
        }
    }
public:
    uint64_t adapter() const noexcept {return luid;}
    ~TransferDevice(){
        if(module)try{
            Scope scope(*this);
            for(auto& entry:imports)release(entry);
            unload(module);
        }catch(...){}
    }
    static void setup(PF_InData *in,PF_OutData *out,PF_GPUDeviceSetupExtra *extra) noexcept {
        extra->output->gpu_data=nullptr;
        out->out_flags2=0;
        trace("device",-1,0,extra->input->what_gpu);
        if(extra->input->what_gpu!=PF_GPU_Framework_CUDA)return;
        try {
            auto d=std::make_unique<TransferDevice>();
            d->init(in,extra->input->device_index);
            extra->output->gpu_data=d.release();
            out->out_flags2=PF_OutFlag2_SUPPORTS_GPU_RENDER_F32;
            trace("cuda-ready");
        } catch (...) {
            // Decline the device instead of breaking composition on a
            // missing/incompatible driver. AE will request CPU SmartFX.
            trace("cuda-unavailable");
        }
    }
    static void setdown(PF_GPUDeviceSetdownExtra *extra) noexcept {
        delete static_cast<TransferDevice*>(extra->input->gpu_data);
    }

    // The shared address is a worker-owned GPU allocation. AE's world, queue
    // and temporary device allocations never escape the callback.
    void transfer(PF_InData *in,A_u_long index,PF_EffectWorld *world,int stride,
                  int left,int top,void *packed,size_t bytes,PixelTransfer flow,int depth,const SharedFrame *shared=nullptr) const {
        const bool toAE=flow!=PixelTransfer::Input;
        int straight=flow==PixelTransfer::Image;
        const auto ref=in->effect_ref;
        Suite suite(in,kPFGPUDeviceSuite,kPFGPUDeviceSuiteVersion1);
        PF_GPUDeviceInfo info{};
        host(suite->GetDeviceInfo(ref,index,&info));
        check(info.contextPV==context,"描画中に GPU が切り替わりました");
        Scope scope(*this);
        auto stream=static_cast<CUstream>(info.command_queuePV);
        void *memory=nullptr;
        RenderSuite<PF_WorldSuite2> worlds(in,kPFWorldSuite,kPFWorldSuiteVersion2);
        PF_PixelFormat format{};
        host(worlds->PF_GetPixelFormat(world,&format));
        int width=world->width,height=world->height,pitch=world->rowbytes/16;
        if(shared){
            check(shared->width==stride && size_t(shared->height)*stride*4==bytes &&
                  left>=0 && int64_t(left)+width<=stride,"GPU の描画範囲が不正です");
            stride=int(shared->desc.pitch/4);
            bytes=size_t(shared->desc.capacity);
        }
        check(format==PF_PixelFormat_GPU_BGRA128 && pitch>=width && world->rowbytes%16==0 &&
              width>0 && height>0 && left>=0 && top>=0 && left+width<=stride &&
              (size_t(top)+height)*stride*4<=bytes,"GPU の画像形式または範囲が不正です");
        host(suite->GetGPUWorldData(ref,world,&memory));
        Buffer temp{suite,ref,index};
        if(!shared)host(suite->AllocateDeviceMemory(ref,index,bytes,&temp.data));
        auto staging=shared?sharedBuffer(*shared):reinterpret_cast<CUdeviceptr>(temp.data);
        check(staging && memory,"GPU の画像用メモリが不足しています");
        auto surface=reinterpret_cast<CUdeviceptr>(memory);
        auto a=toAE?staging:surface,b=toAE?surface:staging;
        int srcStride=toAE?stride:pitch,dstStride=toAE?pitch:stride;
        void *args[]={&a,&b,&srcStride,&dstStride,&width,&height,&left,&top,&depth,&straight};
        CUresult result=CUDA_SUCCESS;
        if(shared){
            if(!toAE && (width!=shared->width || height!=shared->height))
                result=clearMemory(staging,0,bytes,stream);
        }else if(toAE || width!=stride || size_t(width)*height*4!=bytes){
            result=upload(staging,packed,bytes,stream);
        }
        if(result==CUDA_SUCCESS)
            result=launch(toAE?unpack:pack,(width+31)/32,(height+7)/8,1,32,8,1,0,stream,args,nullptr);
        if(!shared && !toAE && result==CUDA_SUCCESS)result=download(packed,staging,bytes,stream);
        // Fence only this stream, also on a launch failure after an upload.
        auto completion=sync(stream);
        cuda(result);
        cuda(completion);
        if(shared){
            trace(toAE?(shared->desc.backend==1?"direct-vulkan":"direct-dx12"):"direct-pack",
                  int(shared->lane),in->time_scale?double(in->current_time)/in->time_scale:0,int(shared->slot));
        }
        // Explicit diagnostics only. Check the actual AE GPU surface before
        // downstream effects, colour management or TIFF alpha conversion.
        if(toAE && renderLog().verifyPixels) {
            std::vector<float> result(((size_t(height)-1)*pitch+width)*4);
            std::vector<BYTE> reference;
            if(shared){
                reference.resize(bytes);
                cuda(download(reference.data(),staging,bytes,stream));
                packed=reference.data();
            }
            cuda(download(result.data(),surface,result.size()*sizeof(float),stream));
            cuda(sync(stream));
            int mismatches=0;
            const auto *src=static_cast<const BYTE*>(packed);
            for(int y=0;y<height;++y) {
                const auto *row=src+4*(size_t(y+top)*stride+left);
                const auto *dst=result.data()+4*size_t(y)*pitch;
                for(int i=0;i<width*4;++i) {
                    const auto value=straight && i%4!=3?straightChannel(row[i],row[i|3]):row[i];
                    mismatches+=dst[i]!=(depth==16 ? float((uint32_t(value)*PF_MAX_CHAN16+127)/255)/PF_MAX_CHAN16 :
                                                      float(value)*(1.f/255.f));
                }
            }
            trace("verified",-1,in->time_scale?double(in->current_time)/in->time_scale:0,mismatches);
        }
    }
};
} // namespace link3
#endif
