#pragma once
#include "AEHost.hpp"
#include <chrono>
#include <condition_variable>
#include <cstdio>
#include <future>
#include <functional>

namespace link3 {
// Optional, process-local diagnostics. No project names, paths or pixels.
// The normal render path neither opens a file nor takes a tracing lock.
#ifdef __APPLE__
inline constexpr auto renderFramework=PF_GPU_Framework_METAL;
inline constexpr const char* gpuLabel="metal";
class RenderLog {
    FileDescriptor file;
public:
    bool verifyPixels=false;
    RenderLog() noexcept {
        const char *flag=getenv("SM_LINK_TRACE");
        if(!flag || (strcmp(flag,"1") && strcmp(flag,"2")))return;
        verifyPixels=flag[0]=='2';
        char path[PATH_MAX]{};
        size_t length=confstr(_CS_DARWIN_USER_TEMP_DIR,path,sizeof path);
        if(!length || length+45>=sizeof path)return;
        snprintf(path+length-1,sizeof path-length+1,"/SM-Link-%d-%s.tsv",getpid(),brand);
        file.reset(::open(path,O_WRONLY|O_CLOEXEC|O_APPEND|O_CREAT|O_EXCL|O_NOFOLLOW,0600));
    }
    void event(const char *stage,int lane,double time,int detail) noexcept {
        if(file.fd<0)return;
        using namespace std::chrono;
        auto us=duration_cast<microseconds>(steady_clock::now().time_since_epoch()).count();
        uint64_t thread=0;
        pthread_threadid_np(nullptr,&thread);
        char line[160];
        int n=snprintf(line,sizeof line,"%lld\t%llu\t%s\t%d\t%.6f\t%d\n",
                       static_cast<long long>(us),thread,stage,lane,time,detail);
        if(n>0 && n<int(sizeof line))::write(file.fd,line,size_t(n));
    }
};
#else
inline constexpr auto renderFramework=PF_GPU_Framework_CUDA;
inline constexpr const char* gpuLabel="cuda";
class RenderLog {
    Handle file;
public:
    bool verifyPixels=false;
    RenderLog() noexcept {
        wchar_t flag[2]{};
        if (GetEnvironmentVariableW(L"SM_LINK_TRACE",flag,2)!=1 || (flag[0]!=L'1' && flag[0]!=L'2')) return;
        verifyPixels=flag[0]==L'2';
        wchar_t path[MAX_PATH]{};
        const DWORD n=GetTempPathW(MAX_PATH,path);
        if (!n || n+48>=MAX_PATH) return;
        swprintf_s(path+n,MAX_PATH-n,L"SM-Link-%lu-%s.tsv",GetCurrentProcessId(),isMmd?L"MMD":L"M3WE");
        file.value=CreateFileW(path,FILE_APPEND_DATA,FILE_SHARE_READ,nullptr,CREATE_NEW,FILE_ATTRIBUTE_NORMAL,nullptr);
    }
    void event(const char *stage,int lane,double time,int detail) noexcept {
        if (!file.value || file.value==INVALID_HANDLE_VALUE) return;
        using namespace std::chrono;
        char line[160];
        auto us=duration_cast<microseconds>(steady_clock::now().time_since_epoch()).count();
        int length=sprintf_s(line,"%lld\t%lu\t%s\t%d\t%.6f\t%d\n",
                             static_cast<long long>(us),GetCurrentThreadId(),stage,lane,time,detail);
        DWORD bytes{};
        if(length>0)WriteFile(file.value,line,DWORD(length),&bytes,nullptr);
    }
};
#endif
inline RenderLog& renderLog() noexcept {
    static RenderLog log;
    return log;
}
inline void trace(const char *stage,int lane=-1,double time=0,int detail=0) noexcept {
    renderLog().event(stage,lane,time,detail);
}

// Each worker owns its wgpu device, request/reply pipe and mutable physics
// cache. Reserve it for exactly one request, never across an AE callback.
// A separate client still serves the UI, import and data extraction commands.
using FillShared=std::function<void(const SharedFrame&)>;
class RenderWorkers {
    // Each renderer can retain two scenes and the sequence surface. Do not
    // instantiate one renderer per AE thread (possibly dozens of devices).
    struct Lane {
        Client client;
        bool busy=false;
        // A future can hold an image after the worker has started another
        // request. Never wait for such a future while inside an AE callback.
        std::array<std::weak_ptr<SharedFrame>,SharedFrame::perWorker> held;
        std::shared_ptr<SharedFrame> reserve(int id,int w,int h,uint64_t luid) {
            for(size_t i=0;i<held.size();++i)if(held[i].expired()){
                auto f=std::make_shared<SharedFrame>();
                f->lane=id; f->slot=i; f->luid=luid; f->width=w; f->height=h;
                held[i]=f;
                return f;
            }
            throw std::runtime_error("GPU の共有画像が使用中です");
        }
    };
    std::array<Lane,2> workers{};
    std::mutex mutex;
    std::condition_variable released;

    int acquire() {
        std::unique_lock guard(mutex);
        for(;;) {
            for (int i=0;i<int(workers.size());++i) if (!workers[i].busy) {
                workers[i].busy=true;
                return i;
            }
            released.wait(guard);
        }
    }
    void release(int lane) noexcept {
        {
            std::lock_guard guard(mutex);
            workers[lane].busy=false;
        }
        released.notify_one();
    }
    struct Lease {
        RenderWorkers& pool;
        int lane;
        ~Lease(){pool.release(lane);}
    };
public:
    Reply render(const wstring& path,double time,int op,const string& fields,std::string_view input,
                 int w,int h,uint64_t luid,const FillShared& fill) {
        Lease lease{*this,acquire()};
        trace("begin",lease.lane,time,op);
        try {
            auto& worker=workers[lease.lane];
            auto transfer=luid?worker.reserve(lease.lane,w,h,luid):std::shared_ptr<SharedFrame>{};
            if(transfer && op==6){
                check(bool(fill),"調整レイヤーの入力がありません");
                auto plate=worker.client.ask(path,op,fields,{},transfer);
                plate.image(w,h);
                fill(*transfer);
                trace("shared-input",lease.lane,time,int(transfer->slot));
            }
            auto reply=worker.client.ask(path,op,fields,input,transfer);
            if(transfer)trace("shared-reply",lease.lane,time,int(reply.head.bytes));
            trace("end",lease.lane,time,op);
            return reply;
        } catch (...) {
            trace("failed",lease.lane,time,op);
            throw;
        }
    }
};
inline RenderWorkers& renderWorkers() {
    static RenderWorkers pool;
    return pool;
}

// A request owns every value the renderer needs. AE parameter checkouts,
// suites, raw host pointers and time-dependent camera/light values never cross
// the IPC boundary or get shared between simultaneous frames.
struct RenderRequest {
    wstring path;
    string fields;
    double time;
    int width,height,operation;

    Reply draw(std::string_view input={},uint64_t luid=0,const FillShared& fill={}) const {
        auto reply=renderWorkers().render(path,time,operation,fields,input,width,height,luid,fill);
        reply.image(width,height);
        return reply;
    }
};

// AE can prepare multiple frames concurrently but grant GPU access for
// one at a time. Start one other *already requested* scene when actual
// rendering begins, keeping all AE suites and GPU resources on AE threads.
// No speculative time offsets, work on bounds queries alone, or input-layer
// prefetches. Pending results are bounded even when AE changes render order.
class SmartFrame {
    struct Batch {
        std::mutex mutex;
        std::vector<SmartFrame*> pending;
    };
    static Batch& batch(){static Batch b;return b;}
    bool queued=false;
    A_u_long device=0;
    std::future<Reply> prepared;
    size_t bytes() const {return size_t(job.width)*job.height*4;}

    void detach(bool startAnother,uint64_t luid=0) {
        if(!queued)return;
        auto& b=batch();
        std::lock_guard guard(b.mutex);
        std::erase(b.pending,this);
        queued=false;
        if(!startAnother)return;
        size_t used=0,n=0;
        SmartFrame *next=nullptr;
        for(auto *p:b.pending) {
            if(p->prepared.valid()){used+=p->bytes();++n;}
            else if(!next && device==p->device && job.path==p->job.path &&
                    job.time!=p->job.time)next=p;
        }
        if(!next || n>=2 || used+next->bytes()>64u*1024*1024)return;
        try {
            next->prepared=std::async(std::launch::async,[r=next->job,luid]{return r.draw({},luid);});
        } catch(...) {
            // If a thread cannot be started, the owner renders synchronously.
        }
    }
public:
    const RenderRequest job;
    explicit SmartFrame(RenderRequest r):job(std::move(r)){}
    void registerGPU(const PF_PreRenderInput& args) {
        const auto& rect=args.output_request.rect;
        if(args.what_gpu!=renderFramework || !args.gpu_data || job.operation!=1 ||
           rect.right<=rect.left || rect.bottom<=rect.top || !args.output_request.channel_mask)return;
        device=args.device_index;
        auto& b=batch();
        std::lock_guard guard(b.mutex);
        b.pending.push_back(this);
        queued=true;
    }
    Reply draw(bool gpu,std::string_view input,uint64_t luid=0,const FillShared& fill={}) {
        detach(gpu,luid);
        if(!prepared.valid())return job.draw(input,luid,fill);
        trace("prepared",-1,job.time);
        auto result=prepared.get();
        if(result.shared && result.shared->luid!=luid)return job.draw(input,luid,fill);
        return result;
    }
    static void dispose(void *p) {
        auto f=static_cast<SmartFrame*>(p);
        if(!f)return;
        // Remove from the registry before destruction. A cancelled future
        // joins outside the lock and cannot outlive this AE frame.
        f->detach(false);
        delete f;
    }
};
} // namespace link3
