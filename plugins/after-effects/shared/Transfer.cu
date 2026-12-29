#include "LinkColor.hpp"

// Link frames are tightly packed BGRA8 in the worker protocol. AE exposes
// pitched GPU_BGRA128 surfaces, including sub-rectangles of a full frame.
// Match the PF_Pixel16 conversion used in the software path. AE stores
// white as 32768; converting an unrounded 8/255 value at a later stage
// need not produce the same alpha on the edge of a matte.
__device__ float unpackChannel(unsigned v,int depth) {
    if(depth==16)return ((v*32768u+127u)/255u)*(1.f/32768.f);
    return v*(1.f/255.f);
}

extern "C" __global__ void unpackFrame(const uchar4 *image,float4 *out,
                                       int stride,int pitch,int width,int height,int left,int top,int depth,int straight) {
    int x=blockIdx.x*blockDim.x+threadIdx.x;
    int y=blockIdx.y*blockDim.y+threadIdx.y;
    if(x>=width || y>=height)return;
    uchar4 pixel=image[(y+top)*stride+x+left];
    if(straight && pixel.w!=255) {
        pixel.x=link3::straightChannel(pixel.x,pixel.w);
        pixel.y=link3::straightChannel(pixel.y,pixel.w);
        pixel.z=link3::straightChannel(pixel.z,pixel.w);
    }
    out[y*pitch+x]=make_float4(unpackChannel(pixel.x,depth),unpackChannel(pixel.y,depth),
                               unpackChannel(pixel.z,depth),unpackChannel(pixel.w,depth));
}

__device__ unsigned char channel(float v) {
    return static_cast<unsigned char>(__fadd_rn(__saturatef(v)*255.f,0.5f));
}

// On an adjustment layer only, send the underlying composite to the worker.
extern "C" __global__ void packFrame(const float4 *input,uchar4 *image,
                                     int pitch,int stride,int width,int height,int left,int top) {
    int x=blockIdx.x*blockDim.x+threadIdx.x;
    int y=blockIdx.y*blockDim.y+threadIdx.y;
    if(x>=width || y>=height)return;
    float4 pixel=input[y*pitch+x];
    image[(y+top)*stride+x+left]=make_uchar4(channel(pixel.x),channel(pixel.y),
                                               channel(pixel.z),channel(pixel.w));
}
