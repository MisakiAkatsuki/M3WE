#pragma once
namespace link3 {
// One unlinked shared memory object per renderer. Only the two processes
// receive it, through an explicit spawn action. There is no lookup by name.
struct FrameStore : FileDescriptor {
    FrameStore(){
        char name[31]{};
        snprintf(name,sizeof(name),"/m3we-%08x%08x%08x",arc4random(),arc4random(),arc4random());
        reset(shm_open(name,O_RDWR|O_CREAT|O_EXCL,0600));
        check(fd>=0,"Metal 共有領域を作成できません");
        if(shm_unlink(name) || ftruncate(fd,off_t(M3WE_FRAME_SLOTS)*M3WE_SLOT_SIZE))
            throw std::runtime_error("Metal 共有領域を初期化できません");
    }
};
struct SharedFrame {
    static constexpr size_t perWorker=M3WE_FRAME_SLOTS;
    SharedDesc desc{};
    std::shared_ptr<FrameStore> local;
    uint64_t session=0,luid=0;
    size_t lane=0,slot=0;
    int width=0,height=0;
    size_t index() const {return lane*perWorker+slot;}
    bool valid() const {return bool(local);}
    void accept(const std::shared_ptr<FrameStore>& memory,uint64_t processSession,
                const Header& head,const SharedDesc& data){
        const uint64_t row=(uint64_t(width)*4+255)&~uint64_t(255);
        check(memory && width>0 && height>0 && head.w==width && head.h==height &&
              slot<perWorker && data.handle==slot+1 && data.generation && data.luid==luid &&
              data.backend==3 && data.pitch==row && data.capacity==row*height &&
              data.capacity<=M3WE_SLOT_SIZE && data.allocation==m3we_frame_allocation(data.capacity),
              "Metal の共有画像が無効です");
        if(local){
            check(memory==local && session==processSession && !memcmp(&data,&desc,sizeof data),
                  "調整レイヤーの処理中に共有画像が変更されました");
            return;
        }
        local=memory;
        desc=data;
        session=processSession;
    }
};

class MacWorker {
    FileDescriptor pipe;
    pid_t pid=-1;
    inline static std::atomic<uint64_t> nextSession{1};
    bool running() noexcept {
        if(pid<=0)return false;
        int status=0;
        pid_t ret;
        do ret=waitpid(pid,&status,WNOHANG);while(ret<0 && errno==EINTR);
        if(ret==0)return true;
        pid=-1;
        return false;
    }
    void ready(short events,uint64_t end){
        for(;;){
            auto now=ticks();
            check(now<end,"ファイルの処理がタイムアウトしました");
            pollfd f{pipe.fd,events,0};
            int n=::poll(&f,1,int(end-now));
            if(n<0 && errno==EINTR)continue;
            check(n>0 && (f.revents&events),"描画プロセスが応答しません");
            return;
        }
    }
    struct Spawn {
        posix_spawnattr_t attributes{};
        posix_spawn_file_actions_t actions{};
        Spawn(){
            check(!posix_spawnattr_init(&attributes),"描画プロセスを初期化できません");
            if(posix_spawn_file_actions_init(&actions)){
                posix_spawnattr_destroy(&attributes);
                throw std::runtime_error("描画プロセスを初期化できません");
            }
        }
        ~Spawn(){
            posix_spawn_file_actions_destroy(&actions);
            posix_spawnattr_destroy(&attributes);
        }
    };
protected:
    uint64_t session=0;
    std::shared_ptr<FrameStore> memory;
    void close() noexcept {
        pipe.reset();
        memory.reset();
        // Allow a clean EOF exit. Reap the child even when a plug-in unload
        // follows a timeout. Do not leave callbacks in the unloaded bundle.
        for(int i=0;i<25 && running();++i)usleep(10000);
        if(running()){
            kill(pid,SIGKILL);
            int status=0;
            while(waitpid(pid,&status,0)<0 && errno==EINTR){}
            pid=-1;
        }
    }
    ~MacWorker(){close();}
    void start(bool shared){
        if(running() && (!shared || memory))return;
        close();
        auto program=workerExecutable();
        int pair[2];
        check(!socketpair(AF_UNIX,SOCK_STREAM,0,pair),"描画パイプを作成できません");
        pipe.reset(pair[0]);
        FileDescriptor child(pair[1]);
        int one=1;
        check(!setsockopt(pipe.fd,SOL_SOCKET,SO_NOSIGPIPE,&one,sizeof one) &&
              fcntl(pipe.fd,F_SETFD,FD_CLOEXEC)==0 && fcntl(child.fd,F_SETFD,FD_CLOEXEC)==0,
              "描画パイプを設定できません");
        Spawn config;
        auto actions=&config.actions;
        check(!posix_spawnattr_setflags(&config.attributes,POSIX_SPAWN_CLOEXEC_DEFAULT) &&
              !posix_spawn_file_actions_adddup2(actions,child.fd,STDIN_FILENO) &&
              !posix_spawn_file_actions_adddup2(actions,child.fd,STDOUT_FILENO) &&
              !posix_spawn_file_actions_addopen(actions,STDERR_FILENO,"/dev/null",O_WRONLY,0),
              "描画プロセスの入出力を準備できません");
        if(shared){
            memory=std::make_shared<FrameStore>();
            check(!posix_spawn_file_actions_adddup2(actions,memory->fd,M3WE_FRAME_FD),
                  "Metal 共有画像を渡せません");
        }
        char flag[]="--ae-worker";
        char *args[]={program.data(),flag,nullptr};
        pid_t spawned=-1;
        check(!posix_spawn(&spawned,args[0],actions,&config.attributes,args,*_NSGetEnviron()),
              "リンク先の描画プロセスを起動できません");
        pid=spawned;
        session=nextSession.fetch_add(1,std::memory_order_relaxed);
    }
    void write(std::string_view data,uint64_t end){
        while(!data.empty()){
            ready(POLLOUT,end);
            auto n=::send(pipe.fd,data.data(),data.size(),MSG_DONTWAIT);
            if(n<0 && (errno==EINTR || errno==EAGAIN))continue;
            check(n>0,"描画プロセスへデータを渡せません");
            data.remove_prefix(size_t(n));
        }
    }
    void read(void *bytes,size_t count,uint64_t end){
        auto p=static_cast<uint8_t*>(bytes);
        while(count){
            ready(POLLIN,end);
            auto n=::recv(pipe.fd,p,count,MSG_DONTWAIT);
            if(n<0 && (errno==EINTR || errno==EAGAIN))continue;
            check(n>0,"描画データを読み取れません");
            p+=n;count-=size_t(n);
        }
    }
};
} // namespace link3
