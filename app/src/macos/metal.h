#pragma once
#include <stdint.h>
#include <stddef.h>

// An unlinked POSIX shared memory object, inherited only by the spawned
// renderer. Slot numbers in JSON cannot select another file descriptor.
enum { M3WE_FRAME_FD = 16, M3WE_FRAME_SLOTS = 3, M3WE_SLOT_SIZE = 256 * 1024 * 1024 };

#ifdef __cplusplus
extern "C" {
#endif
size_t m3we_frame_allocation(size_t bytes);
// Returned MTLBuffer has +1 ownership and owns the page-aligned mapping.
void *m3we_frame_import(void *device, int fd, uint32_t slot, size_t bytes);
void *m3we_worker_frame(void *device, uint32_t slot, size_t bytes);
#ifdef __cplusplus
}
#endif
