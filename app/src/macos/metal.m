#import <Metal/Metal.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>
#include "metal.h"

size_t m3we_frame_allocation(size_t bytes) {
    size_t page = getpagesize();
    if (!bytes || bytes > M3WE_SLOT_SIZE) return 0;
    return (bytes + page - 1) / page * page;
}
void *m3we_frame_import(void *device, int fd, uint32_t slot, size_t bytes) {
    size_t size = m3we_frame_allocation(bytes);
    struct stat st;
    if (!device || slot >= M3WE_FRAME_SLOTS || !size || fstat(fd, &st) != 0 ||
        st.st_uid != geteuid() || st.st_nlink != 0 || st.st_mode != 0600 ||
        st.st_dev != 0 || st.st_size != M3WE_FRAME_SLOTS * (off_t)M3WE_SLOT_SIZE)
        return NULL;
    void *pages = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_SHARED, fd,
                       (off_t)slot * M3WE_SLOT_SIZE);
    if (pages == MAP_FAILED) return NULL;
    id<MTLDevice> gpu = (__bridge id<MTLDevice>)device;
    id<MTLBuffer> buffer = [gpu newBufferWithBytesNoCopy:pages length:size
        options:MTLResourceStorageModeShared deallocator:^(void *base, NSUInteger n) {
            munmap(base, n);
        }];
    if (!buffer) munmap(pages, size);
    return (__bridge_retained void *)buffer;
}
void *m3we_worker_frame(void *device, uint32_t slot, size_t bytes) {
    return m3we_frame_import(device, M3WE_FRAME_FD, slot, bytes);
}
