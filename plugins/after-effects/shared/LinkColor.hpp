#pragma once

// Link frames are premultiplied BGRA8. Windows AE composites the generated
// image with its alpha again. Match the renderer's transparent PNG rounding
// at the effect boundary, before converting the sample to the project depth.
namespace link3 {
#if defined(__CUDACC__)
__host__ __device__
#endif
constexpr unsigned char straightChannel(unsigned char value, unsigned char alpha) {
    if (alpha == 255) return value;
    if (alpha == 0) return 0;
    if (value >= alpha) return 255;
    return static_cast<unsigned char>((value * 255u + alpha / 2u) / alpha);
}
static_assert(straightChannel(33, 127) == 66 && straightChannel(103, 127) == 207, "half coverage");
static_assert(straightChannel(0, 0) == 0 && straightChannel(10, 255) == 10, "coverage limits");
} // namespace link3
