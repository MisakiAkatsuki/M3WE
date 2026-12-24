// DXR 1.1 is isolated to this translation unit. All commands use the
// wgpu device's own DIRECT queue. No second device or shared CPU pixels.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <d3d12.h>
#include <wrl/client.h>
#include <algorithm>
#include <array>
#include <cstdint>
#include <memory>
#include <vector>
#include <cstring>
using Microsoft::WRL::ComPtr;
namespace {
using Resource = ComPtr<ID3D12Resource>;
struct Geometry { UINT vertices, count, indices, elements; };
struct Constants { UINT words[40]; };
static_assert(sizeof(Geometry)==16 && sizeof(Constants)==160);
void check(HRESULT hr) { if (FAILED(hr)) throw hr; }

bool supported(ID3D12Device* d) {
    D3D12_FEATURE_DATA_D3D12_OPTIONS5 opt{};
    D3D12_FEATURE_DATA_SHADER_MODEL shader{D3D_SHADER_MODEL_6_5};
    return d && SUCCEEDED(d->CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS5,&opt,sizeof opt))
        && opt.RaytracingTier>=D3D12_RAYTRACING_TIER_1_1
        && SUCCEEDED(d->CheckFeatureSupport(D3D12_FEATURE_SHADER_MODEL,&shader,sizeof shader))
        && shader.HighestShaderModel>=D3D_SHADER_MODEL_6_5;
}

struct Slot {
    ComPtr<ID3D12CommandAllocator> allocator;
    ComPtr<ID3D12GraphicsCommandList4> list;
    UINT64 id=0;
};

struct Native {
    ComPtr<ID3D12Device5> dev;
    ComPtr<ID3D12CommandQueue> queue;
    ComPtr<ID3D12RootSignature> root;
    ComPtr<ID3D12PipelineState> pipeline;
    ComPtr<ID3D12Fence> fence;
    HANDLE event=nullptr;
    UINT64 submitted=0;
    std::array<Slot,3> slots{};
    Resource input,output,blas,tlas,scratch,instance;
    std::vector<D3D12_RAYTRACING_GEOMETRY_DESC> objects;

    void wait(UINT64 id){
        if(!id) return;
        UINT64 done=fence->GetCompletedValue();
        if(done==UINT64_MAX) check(dev->GetDeviceRemovedReason());
        if(done>=id) return;
        check(fence->SetEventOnCompletion(id,event));
        if(WaitForSingleObject(event,15000)!=WAIT_OBJECT_0) {
            check(dev->GetDeviceRemovedReason());
            throw HRESULT_FROM_WIN32(WAIT_TIMEOUT);
        }
    }
    ~Native() {
        try { wait(submitted); } catch (...) {}
        if(event) CloseHandle(event);
    }
    Resource buffer(UINT64 bytes,D3D12_RESOURCE_STATES state,bool uav=false,bool upload=false) {
        D3D12_HEAP_PROPERTIES heap{};
        heap.Type=upload?D3D12_HEAP_TYPE_UPLOAD:D3D12_HEAP_TYPE_DEFAULT;
        heap.CreationNodeMask=heap.VisibleNodeMask=1;
        D3D12_RESOURCE_DESC desc{};
        desc.Dimension=D3D12_RESOURCE_DIMENSION_BUFFER;
        desc.Width=bytes;
        desc.Height=desc.DepthOrArraySize=desc.MipLevels=desc.SampleDesc.Count=1;
        desc.Layout=D3D12_TEXTURE_LAYOUT_ROW_MAJOR;
        if(uav) desc.Flags=D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        Resource res;
        check(dev->CreateCommittedResource(&heap,D3D12_HEAP_FLAG_NONE,&desc,state,nullptr,IID_PPV_ARGS(&res)));
        return res;
    }
    void init(ID3D12Device* device, ID3D12CommandQueue* q, const void* dxil, size_t bytes, UINT64 in_size, UINT64 out_size) {
        if(!supported(device)||!q||q->GetDesc().Type!=D3D12_COMMAND_LIST_TYPE_DIRECT) throw E_NOINTERFACE;
        check(device->QueryInterface(IID_PPV_ARGS(&dev)));
        queue=q;
        check(dev->CreateFence(0,D3D12_FENCE_FLAG_NONE,IID_PPV_ARGS(&fence)));
        event=CreateEventW(nullptr,FALSE,FALSE,nullptr);
        if(!event) throw E_OUTOFMEMORY;
        D3D12_ROOT_PARAMETER p[4]{};
        p[0].ParameterType=D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS;
        p[0].Constants.Num32BitValues=40;
        p[1].ParameterType=p[2].ParameterType=D3D12_ROOT_PARAMETER_TYPE_SRV;
        p[2].Descriptor.ShaderRegister=1;
        p[3].ParameterType=D3D12_ROOT_PARAMETER_TYPE_UAV;
        D3D12_ROOT_SIGNATURE_DESC desc{};
        desc.NumParameters=4;desc.pParameters=p;
        ComPtr<ID3DBlob> blob;
        check(D3D12SerializeRootSignature(&desc,D3D_ROOT_SIGNATURE_VERSION_1,&blob,nullptr));
        check(dev->CreateRootSignature(0,blob->GetBufferPointer(),blob->GetBufferSize(),IID_PPV_ARGS(&root)));
        D3D12_COMPUTE_PIPELINE_STATE_DESC cs{};
        cs.pRootSignature=root.Get();
        cs.CS={dxil,bytes};
        check(dev->CreateComputePipelineState(&cs,IID_PPV_ARGS(&pipeline)));
        for(auto& slot:slots){
            check(dev->CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT,IID_PPV_ARGS(&slot.allocator)));
            check(dev->CreateCommandList(0,D3D12_COMMAND_LIST_TYPE_DIRECT,slot.allocator.Get(),pipeline.Get(),IID_PPV_ARGS(&slot.list)));
            check(slot.list->Close());
        }
        input=buffer(in_size,D3D12_RESOURCE_STATE_COMMON);
        output=buffer(out_size,D3D12_RESOURCE_STATE_COMMON,true);
        instance=buffer(sizeof(D3D12_RAYTRACING_INSTANCE_DESC),D3D12_RESOURCE_STATE_GENERIC_READ,false,true);
    }
    void describe(const Geometry* geometry,UINT count,D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS& bottom,
                  D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS& top){
        const auto base=input->GetGPUVirtualAddress();
        objects.resize(count);
        for(UINT i=0;i<count;i++){
            const auto& src=geometry[i];
            auto& desc=objects[i];
            desc={};
            desc.Type=D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES;
            auto& tri=desc.Triangles;
            tri.IndexFormat=DXGI_FORMAT_R32_UINT;
            tri.VertexFormat=DXGI_FORMAT_R32G32B32_FLOAT;
            tri.IndexCount=src.elements;
            tri.VertexCount=src.count;
            tri.IndexBuffer=base+src.indices;
            tri.VertexBuffer={base+src.vertices,28};
        }
        bottom.Type=D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL;
        bottom.Flags=D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_BUILD;
        bottom.DescsLayout=D3D12_ELEMENTS_LAYOUT_ARRAY;
        bottom.NumDescs=count;
        bottom.pGeometryDescs=objects.data();
        top.Type=D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL;
        top.Flags=bottom.Flags;
        top.DescsLayout=D3D12_ELEMENTS_LAYOUT_ARRAY;
        top.NumDescs=1;
        top.InstanceDescs=instance->GetGPUVirtualAddress();
        D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO b{},t{};
        dev->GetRaytracingAccelerationStructurePrebuildInfo(&bottom,&b);
        dev->GetRaytracingAccelerationStructurePrebuildInfo(&top,&t);
        const UINT64 tmp=std::max(b.ScratchDataSizeInBytes,t.ScratchDataSizeInBytes);
        if(!b.ResultDataMaxSizeInBytes||!t.ResultDataMaxSizeInBytes||!tmp)throw E_INVALIDARG;
        if(blas && tlas && scratch && blas->GetDesc().Width>=b.ResultDataMaxSizeInBytes &&
            tlas->GetDesc().Width>=t.ResultDataMaxSizeInBytes && scratch->GetDesc().Width>=tmp) return;
        wait(submitted);
        auto b_new=buffer(b.ResultDataMaxSizeInBytes,D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,true);
        auto t_new=buffer(t.ResultDataMaxSizeInBytes,D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,true);
        auto s_new=buffer(tmp,D3D12_RESOURCE_STATE_UNORDERED_ACCESS,true);
        D3D12_RAYTRACING_INSTANCE_DESC info{};
        info.Transform[0][0]=info.Transform[1][1]=info.Transform[2][2]=1.0f;
        info.InstanceMask=255;
        info.AccelerationStructure=b_new->GetGPUVirtualAddress();
        void* addr=nullptr;
        D3D12_RANGE no_read{0,0};
        check(instance->Map(0,&no_read,&addr));
        std::memcpy(addr,&info,sizeof(info));instance->Unmap(0,nullptr);
        blas=std::move(b_new);tlas=std::move(t_new);scratch=std::move(s_new);
    }
    void trace(const Geometry* parts,UINT count,const Constants& params,bool rebuild) {
        if(!parts||!count||!params.words[24]||!params.words[25]) throw E_INVALIDARG;
        D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS bottom{},top{};
        rebuild=rebuild||!tlas;
        if(rebuild) describe(parts,count,bottom,top);
        auto& slot=slots[submitted%slots.size()];
        wait(slot.id);
        auto list=slot.list.Get();
        check(slot.allocator->Reset());
        check(list->Reset(slot.allocator.Get(),pipeline.Get()));
        // Buffers decay to COMMON at the end of each ExecuteCommandLists.
        // The adjacent wgpu copy submissions are ordered on this same queue.
        D3D12_RESOURCE_BARRIER barriers[2]{};
        barriers[0].Transition={input.Get(),0,D3D12_RESOURCE_STATE_COMMON,D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE};
        barriers[1].Transition={output.Get(),0,D3D12_RESOURCE_STATE_COMMON,D3D12_RESOURCE_STATE_UNORDERED_ACCESS};
        list->ResourceBarrier(2,barriers);
        D3D12_RESOURCE_BARRIER uav{};uav.Type=D3D12_RESOURCE_BARRIER_TYPE_UAV;
        list->ResourceBarrier(1,&uav);
        if(rebuild){
            D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC build{};
            build.ScratchAccelerationStructureData=scratch->GetGPUVirtualAddress();
            build.DestAccelerationStructureData=blas->GetGPUVirtualAddress();
            build.Inputs=bottom;
            list->BuildRaytracingAccelerationStructure(&build,0,nullptr);
            list->ResourceBarrier(1,&uav);
            build.DestAccelerationStructureData=tlas->GetGPUVirtualAddress();
            build.Inputs=top;
            list->BuildRaytracingAccelerationStructure(&build,0,nullptr);
            list->ResourceBarrier(1,&uav);
        }
        list->SetComputeRootSignature(root.Get());
        list->SetComputeRoot32BitConstants(0,40,&params,0);
        list->SetComputeRootShaderResourceView(1,tlas->GetGPUVirtualAddress());
        list->SetComputeRootShaderResourceView(2,input->GetGPUVirtualAddress());
        list->SetComputeRootUnorderedAccessView(3,output->GetGPUVirtualAddress());
        list->Dispatch((params.words[24]+7)/8,(params.words[25]+7)/8,1);
        list->ResourceBarrier(1,&uav);
        check(list->Close());
        ID3D12CommandList* lists[]={list};
        queue->ExecuteCommandLists(1,lists);
        check(queue->Signal(fence.Get(),submitted+1));
        slot.id=++submitted;
    }
};
} // namespace
extern "C" int m3we_dxr_supported(ID3D12Device* device) noexcept {
    return supported(device)?1:0;
}
extern "C" HRESULT m3we_dxr_open(ID3D12Device* device, ID3D12CommandQueue* queue,
        const void* dxil, size_t bytes, UINT64 in_size, UINT64 out_size,
        void** context, ID3D12Resource** input, ID3D12Resource** output) noexcept {
    try{
        auto p=std::make_unique<Native>();
        p->init(device,queue,dxil,bytes,in_size,out_size);
        p->input.CopyTo(input);p->output.CopyTo(output);
        *context=p.release();return S_OK;
    }catch(HRESULT hr){ return hr; }catch(...){ return E_OUTOFMEMORY; }
}
extern "C" HRESULT m3we_dxr_run(Native* ctx, const Geometry* parts,UINT count,
        const Constants* params,UINT rebuild) noexcept {
    try{ ctx->trace(parts,count,*params,rebuild!=0);return S_OK; }
    catch(HRESULT hr){return hr;}catch(...){ return E_OUTOFMEMORY; }
}
extern "C" void m3we_dxr_close(Native* ctx) noexcept {delete ctx;}
