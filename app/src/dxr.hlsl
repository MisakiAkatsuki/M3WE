// DXR 1.1 inline queries. Posed vertex and UV streams keep the M3WE layout.
cbuffer Frame : register(b0) {
    column_major float4x4 clipToWorld;
    float4 eye;
    float4 forward; // xyz: forward, w: 1 perspective / 0 orthographic
    uint4 resolution; // pixels, row bytes, atlas side
    uint4 scene; // atlas base, tile side, flags, light count
    float4 mirror; // intensity, minimum up component, ray length, offset
    float4 filterSettings; // light spread, shadow samples, reflection samples, render style
}
RaytracingAccelerationStructure world : register(t0);
ByteAddressBuffer stream : register(t1);
RWByteAddressBuffer image : register(u0);

struct Hit {
    float t;
    uint part;
    uint primitive;
    uint flags;
    float3 face;
    float3 normal;
    float2 uv;
    float2 extraUV;
    float cosine;
};
uint meta(uint id){return 256 + 176 * id;}
float4 attr(uint address){return asfloat(stream.Load4(address));}
float4 texel(uint2 origin,uint2 offset) {
    uint2 coord=origin+(offset&(scene.y-1));
    uint packed=stream.Load(scene.x+4*(coord.y*resolution.w+coord.x));
    return float4(uint4(packed,packed>>8,packed>>16,packed>>24)&255)/255.;
}
float4 sampleTile(uint slot,float2 uv) {
    if(slot==0u)return 1.;
    uint tiles=resolution.w/scene.y;
    uint2 origin=uint2((slot-1u)%tiles,(slot-1u)/tiles)*scene.y;
    float2 p=frac(uv)*scene.y-0.5;
    float2 f=frac(p);
    uint2 base=(uint2)(int2)floor(p);
    float4 value=lerp(lerp(texel(origin,base),texel(origin,base+uint2(1,0)),f.x),
                      lerp(texel(origin,base+uint2(0,1)),texel(origin,base+uint2(1,1)),f.x),f.y);
    return float4(saturate(value.rgb/max(value.a,1.e-6)),value.a);
}
float4 sampleMaterial(uint part,float2 uv) {
    return sampleTile((uint)asfloat(stream.Load(meta(part)+44)),uv);
}
float3 barycentric(float2 b){return float3(1-b.x-b.y,b.x,b.y);}
uint3 indices(uint4 part,uint prim){return stream.Load3(part.y+prim*12);}
float2 fetchUV(uint at,uint3 id,float3 b){
    return b.x*asfloat(stream.Load2(at+id.x*24))+b.y*asfloat(stream.Load2(at+id.y*24))+b.z*asfloat(stream.Load2(at+id.z*24));
}
float3 pointAt(uint base,uint id){return asfloat(stream.Load3(base+id*28));}
float3 normalAt(uint base,uint id){return asfloat(stream.Load3(base+id*28+12));}
float opacity(uint slot,uint prim,float2 bc,bool front){
    uint4 p=stream.Load4(meta(slot));
    if(!front && (p.w&4u)==0u)return 0.;
    float alpha=asfloat(stream.Load(meta(slot)+28));
    // Opaque paint never needs vertex, UV or atlas reads during traversal.
    if(p.w&64u){
        uint3 id=indices(p,prim);
        alpha*=sampleMaterial(slot,fetchUV(p.z,id,barycentric(bc))).a;
    }
    return alpha;
}
bool intersect(float3 eyePosition,float3 direction,float limit,out Hit surface){
    surface=(Hit)0;
    RayDesc ray={eyePosition,0.0005,direction,limit};
    RayQuery<RAY_FLAG_FORCE_NON_OPAQUE|RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES> q;
    q.TraceRayInline(world,0,255,ray);
    while(q.Proceed()){
        if(q.CandidateType()==CANDIDATE_NON_OPAQUE_TRIANGLE && opacity(q.CandidateGeometryIndex(),q.CandidatePrimitiveIndex(),q.CandidateTriangleBarycentrics(),q.CandidateTriangleFrontFace())>=0.003)
            q.CommitNonOpaqueTriangleHit();
    }
    if(q.CommittedStatus()!=COMMITTED_TRIANGLE_HIT)return false;
    uint slot=q.CommittedGeometryIndex();
    uint4 p=stream.Load4(meta(slot));
    uint3 id=indices(p,q.CommittedPrimitiveIndex());
    float3 b=barycentric(q.CommittedTriangleBarycentrics());
    float3 n0=normalAt(p.x,id.x),n1=normalAt(p.x,id.y),n2=normalAt(p.x,id.z);
    float3 n=b.x*n0+b.y*n1+b.z*n2;
    surface.t=q.CommittedRayT();
    surface.primitive=q.CommittedPrimitiveIndex();
    surface.part=slot;surface.flags=p.w;
    surface.normal=n*rsqrt(max(1.e-12,dot(n,n)));
    if(dot(direction,surface.normal)>0.)surface.normal=-surface.normal;
    // The shading normal is smoothed across adjacent faces. Offsetting
    // along it can start a secondary ray inside a folded mesh.
    float3 p0=pointAt(p.x,id.x);
    float3 plane=cross(pointAt(p.x,id.y)-p0,pointAt(p.x,id.z)-p0);
    surface.face=plane*rsqrt(max(1.e-24,dot(plane,plane)));
    if(dot(direction,surface.face)>0.)surface.face=-surface.face;
    if(dot(surface.normal,surface.normal)<0.5)surface.normal=surface.face;
    surface.uv=fetchUV(p.z,id,b);
    if(p.w&1024u)surface.extraUV=fetchUV(p.z+8u,id,b);
    if(p.w&256u){
        float3 key=-attr(0).xyz;
        surface.cosine=dot(b,saturate(float3(dot(n0,key),dot(n1,key),dot(n2,key))));
    }
    return true;
}
// Only the shadow rays filter the caster. Primary hits always include the
// whole scene so another model still masks the floor or the receiver.
float transmission(float3 p,float3 dir,float limit,uint flag,uint2 surface){
    float through=1.;
    RayDesc ray={p,0.0006,dir,limit};
    RayQuery<RAY_FLAG_FORCE_NON_OPAQUE|RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH|RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES> query;
    query.TraceRayInline(world,0,255,ray);
    while(query.Proceed()){
        if(query.CandidateType()!=CANDIDATE_NON_OPAQUE_TRIANGLE)continue;
        uint part=query.CandidateGeometryIndex();
        uint face=query.CandidatePrimitiveIndex();
        if(part==surface.x && face==surface.y)continue;
        if((stream.Load(meta(part)+12)&flag)==0)continue;
        // Thin single-sided meshes still block light in both directions.
        // The visibility of a fading material follows its opacity. Use
        // the strongest blocker for thin sheets: triangles can appear more
        // than once, and the two sides of a ribbon are one occluder.
        float a=opacity(part,face,query.CandidateTriangleBarycentrics(),true);
        if(a<0.003)continue;
        through=min(through,saturate(1.-a));
        if(through<0.001)query.CommitNonOpaqueTriangleHit();
    }
    return query.CommittedStatus()==COMMITTED_TRIANGLE_HIT ? 0. : through;
}
float visibility(float3 p,float3 normal,float3 view,float3 dir,float distance,bool local,uint mask,uint2 primitive,uint phase){
    float3 safeN=dot(normal,dir)<0.?-normal:normal;
    float bias=max(0.0015,max(max(abs(p.x),abs(p.y)),abs(p.z))*0.000003);
    float3 start=p+(safeN+dir)*bias;
    float range=max(0.001,distance-2.*bias);
    uint n=(uint)filterSettings.y;
    if(n<=1){
        float incidence=dot(normal,view);
        if(filterSettings.z<4. || abs(incidence)<.035)
            return transmission(start,dir,range,mask,primitive);
        // A point emitter should have no penumbra. Integrate coverage
        // over a pixel on the receiver instead of widening the light.
        // Skip the extra work on already supersampled and live targets.
        float w=lerp(1.,dot(p-eye.xyz,forward.xyz),forward.w);
        float3 dx=mul(clipToWorld,float4(.5*w/resolution.x,0,0,0)).xyz;
        float3 dy=mul(clipToWorld,float4(0,.5*w/resolution.y,0,0)).xyz;
        dx-=view*(dot(normal,dx)/incidence);
        dy-=view*(dot(normal,dy)/incidence);
        float total=0.;
        [loop]for(uint s=0u;s<4u;s++){
            float3 shift=((s&1u)?dx:-dx)+((s&2u)?dy:-dy);
            float3 shifted=dir;
            float reach=range;
            if(local){
                float3 delta=dir*distance-shift;
                float r=max(1.e-5,length(delta));
                shifted=delta/r;
                reach=max(.001,r-2.*bias);
            }
            total+=transmission(start+shift,shifted,reach,mask,primitive);
        }
        return total*.25;
    }
    float3 u=normalize(cross(abs(dir.y)<0.96?float3(0,1,0):float3(0,0,1),dir));
    float3 v=cross(dir,u);
    // Interleave four deterministic strata of the same emitter. A 2x2
    // footprint sees all four without increasing the per-pixel ray count.
    // Evaluate each pair around its common centre. An odd sample
    // count from an external project adds a central, unbiased ray.
    float lit=0.;
    if(n&1u)lit=transmission(start,dir,range,mask,primitive);
    uint pairs=n/2u;
    for(uint k=0;k<pairs;k++){
        float s,c;
        float pairIndex=float(4u*k+phase);
        float angle=pairIndex*1.199981615;
        float radius=sqrt((pairIndex+.5)/(4.*float(pairs)));
        if(pairs<=2u){
            // Split the light disk into an inner quarter and an outer
            // annulus. The four phases together cover both rings uniformly;
            // opposite samples in a pair always share the same footprint.
            if(pairs==1u){
                angle=float(uint4(0,1,3,5)[phase])*(3.14159265/6.);
                radius=phase==0u ? 0.30 : 0.79;
            }else{
                uint4 sector=k==0u ? uint4(0,3,6,1) : uint4(5,9,11,7);
                angle=float(sector[phase])*(3.14159265/12.);
                radius=(k==0u && (phase&1u)==0u) ? 0.30 : 0.79;
            }
        }
        sincos(angle+0.71,s,c);
        radius*=filterSettings.x;
        float3 offset=radius*(c*u+s*v);
        lit+=transmission(start,normalize(dir-offset),range,mask,primitive);
        lit+=transmission(start,normalize(dir+offset),range,mask,primitive);
    }
    return lit/n;
}
// Each directional or point light owns one byte of visibility. Ambient
// lights have no direction and never cast a shadow.
uint2 shadows(float3 p,float3 normal,float3 view,uint mask,uint2 primitive,uint phase,out float coverage) {
    uint2 packed=uint2(0xffffffff,0xffffffff);
    float energy=0,loss=0;
    for(uint i=0;i<scene.w;i++){
        float4 source=attr(16*i);
        if(source.w>2.5)continue;
        bool pointLight=source.w>1.5;
        float3 delta=pointLight?source.xyz-p:-source.xyz;
        float r2=dot(delta,delta);
        if(r2<0.00001)continue;
        float3 d=delta*rsqrt(r2);
        if(mask==32 && d.y<=0.)continue;
        float weight=dot(attr(128+16*i).rgb,float3(.2126,.7152,.0722));
        if(weight<=0.)continue;
        if(pointLight)weight/=1.+0.01*r2;
        float vis=visibility(p,normal,view,d,pointLight?sqrt(r2):10000.,pointLight,mask,primitive,phase);
        uint shift=8*(i%4);
        packed[i/4]=(packed[i/4]&~(255u<<shift))|((uint)round(255*vis)<<shift);
        energy+=weight;
        loss+=weight*(1.-vis);
    }
    coverage=loss/max(0.00001,energy);
    return packed;
}
// A mirror ray samples the same material as stage.wgsl::shade. Keep
// texture opacity separate from the morph colour and tint controls.
float3 tinted(float3 rgb,float4 tint,float4 addend,float neutral){
    return saturate(lerp(neutral,rgb*tint.rgb+addend.rgb,saturate(tint.a+addend.a)));
}
float3 rampSample(uint slot,float y){
    float pad=0.5/scene.y;
    return sampleTile(slot,float2(.5,clamp(y,pad,1.-pad))).rgb;
}
float2 reflectedSphere(Hit h,float3 receiver){
    // Reflect the view basis, not the lighting normal. The extra UV mode
    // of PMX instead uses UV1 and may wrap across a texture boundary.
    if(h.flags&1024u)return h.extraUV;
    float3 n=reflect(h.normal,receiver);
    float3 right=normalize(mul(clipToWorld,float4(1,0,0,0)).xyz);
    float3 up=normalize(mul(clipToWorld,float4(0,1,0,0)).xyz);
    float2 uv=float2(dot(n,right),-dot(n,up))*.5+.5;
    float pad=.5/scene.y;
    return clamp(uv,pad,1.-pad);
}
float3 applySphere(float3 base,Hit h,float3 receiver,uint offset,uint slot){
    if(slot==0u)return base;
    float3 mapped=sampleTile(slot,reflectedSphere(h,receiver)).rgb;
    bool additive=stream.Load(offset+104)==2u;
    mapped=tinted(mapped,attr(offset+144),attr(offset+160),additive?0.:1.);
    return additive?base+mapped:base*mapped;
}
float mirrorVisibility(Hit h,float3 p,float3 dir,float limit,float2 disk){
    if(!(scene.z&2u) || !(h.flags&16u))return 1.;
    // Each mirror subpixel contributes one emitter sample. This bounds
    // cost even when the user selects 16 samples for primary shadows.
    if(filterSettings.x>0.){
        float3 u=normalize(cross(abs(dir.y)<0.96?float3(0,1,0):float3(0,0,1),dir));
        dir=normalize(dir+filterSettings.x*(disk.x*u+disk.y*cross(dir,u)));
    }
    float bias=max(0.0015,max(max(abs(p.x),abs(p.y)),abs(p.z))*0.000003);
    float3 side=dot(h.face,dir)<0.?-h.face:h.face;
    return transmission(p+(side+dir)*bias,dir,max(.001,limit-2.*bias),8u,uint2(h.part,h.primitive));
}
float4 radiance(Hit h,float3 position,float3 dir,float3 receiver,float2 disk) {
    uint offset=meta(h.part);
    float4 diffuse=attr(offset+16);
    float alpha=diffuse.a;
    float3 ambient=attr(offset+32).rgb;
    float3 color=1;
    if(h.flags&2u){
        float4 paint=sampleMaterial(h.part,h.uv);
        alpha*=paint.a;
        color=tinted(paint.rgb,attr(offset+48),attr(offset+64),1.);
    }
    float3 n=h.normal, l=-attr(0).xyz, key=attr(128).rgb;
    float d=dot(n,l);
    float vis=mirrorVisibility(h,position,l,10000.,disk);
    float3 fill=0.;
    for(uint i=1;i<scene.w;i++){
        float4 source=attr(16*i);
        float3 light=attr(128+16*i).rgb;
        float factor=1.;
        if(source.w<2.5){
            bool local=source.w>1.5;
            float3 delta=local?source.xyz-position:-source.xyz;
            float r2=max(dot(delta,delta),1.e-6);
            float3 toLight=delta*rsqrt(r2);
            factor=saturate(dot(n,toLight));
            if(local)factor/=1.+0.01*r2;
            if(factor>0.)factor*=mirrorVisibility(h,position,toLight,local?sqrt(r2):10000.,disk);
        }
        fill+=light*factor;
    }
    float3 halfDir=l-dir;
    halfDir*=rsqrt(max(dot(halfDir,halfDir),1.e-12));
    float4 spec=attr(offset+80);
    float gloss=saturate(dot(n,halfDir));
    float3 shine=spec.w>=.00001 ? spec.rgb*pow(gloss,max(.00001,spec.w))*vis*key : 0.;
    float style=filterSettings.w;
    uint2 maps=stream.Load2(offset+96);
    if(h.flags&256u){
        float shape=h.cosine*vis-.3;
        if(style>.5 && diffuse.a>=.999){
            float soft=smoothstep(-.38,.94,d)*vis*.81-.20;
            float lit=saturate(d)*vis*.98-.39+.12*n.y;
            shape=style<1.5 ? lerp(shape,soft,.55) : lerp(shape,lit,.76);
        }
        float3 direct=key+fill+shape;
        float3 paintColor=color*saturate(ambient+diffuse.rgb*direct);
        return saturate(float4(applySphere(paintColor,h,receiver,offset,maps.y)+shine,alpha));
    }

    float3 albedo=saturate(diffuse.rgb*key+ambient)*color;
    float3 base;
    if(h.flags&512u){
        float3 shadeColor=float3(.6,.63,.72);
        float3 lit=lerp(shadeColor,1.,smoothstep(.11,.15,d));
        if(maps.x!=0u){
            lit=rampSample(maps.x,.5-.5*d);
            shadeColor=rampSample(maps.x,1.);
        }
        base=albedo*tinted(lerp(shadeColor,lit,vis),attr(offset+112),attr(offset+128),1.);
    }else{
        float3 direct=.17+key*(.5+max(d,0.)*vis);
        base=saturate(ambient+diffuse.rgb*direct)*color;
    }
    if(style>.5){
        float falloff=1.-saturate(abs(dot(n,dir)));
        float rim=falloff*falloff*saturate(d+.4)*vis;
        if(style<1.5){
            float wrap=smoothstep(-.40,.78,d)*(.23+.77*vis);
            base=lerp(base,albedo*lerp(float3(.84,.85,.91),float3(1.07,1.045,1.016),wrap),.76);
            shine=shine*.68+albedo*(.16*rim);
        }else{
            float3 sky=lerp(float3(.54,.48,.49),float3(.73,.765,.835),saturate(n.y*.5+.5));
            float irradiance=saturate((d+.16)/1.16)*vis;
            base=lerp(base,albedo*sky+diffuse.rgb*key*color*irradiance*.66,.92);
            shine=shine*.86+key*(albedo*.18*rim+.11*pow(gloss,32.)*irradiance);
        }
    }
    base+=diffuse.rgb*color*fill;
    base=applySphere(base,h,receiver,offset,maps.y);
    return saturate(float4(base+shine,alpha));
}
float4 reflectedColor(float3 start,float3 dir,float3 receiver,float2 disk) {
    float4 result=0.;
    // Accumulate premultiplied colour front to back. Opaque surfaces
    // complete on the first hit. Bound traversal through layered glass.
    float remaining=mirror.z;
    [loop]for(uint layer=0;layer<4 && remaining>0.001;layer++){
        Hit hit;
        if(!intersect(start,dir,remaining,hit))break;
        float3 position=start+hit.t*dir;
        float4 sampleColor=radiance(hit,position,dir,receiver,disk);
        result+=(1.-result.a)*sampleColor.a*float4(sampleColor.rgb,1.);
        if(result.a>=0.999)break;
        remaining-=hit.t+0.0008;
        start=position+dir*0.0008;
    }
    return result;
}
uint packColor(float3 color,float weight){
    uint4 value=uint4(round(saturate(float4(color,weight))*255.));
    return value.x|(value.y<<8)|(value.z<<16)|(value.w<<24);
}
float3 unproject(float2 xy,float z){
    float4 p=mul(clipToWorld,float4(xy,z,1));
    return p.xyz/p.w;
}
// Intersect subpixel camera rays with the receiver's tangent plane. This
// samples thin features in a mirror without retracing primary visibility,
// rebuilding the acceleration structure or supersampling the entire frame.
float4 mirrorPixel(float2 xy,float3 p,float3 view,Hit h,uint phase) {
    float3 bias=h.face*mirror.w;
    if(filterSettings.z<2. || abs(dot(view,h.face))<0.025)
        return reflectedColor(p+bias,reflect(view,h.normal),h.normal,0.);
    // Smooth normals can change substantially within a single pixel of a
    // curved receiver. Interpolate on its triangle at each ray origin.
    uint4 part=stream.Load4(meta(h.part));
    uint3 vertex=indices(part,h.primitive);
    float3 a=pointAt(part.x,vertex.x);
    float3 u=pointAt(part.x,vertex.y)-a;
    float3 v=pointAt(part.x,vertex.z)-a;
    float det=dot(u,cross(v,h.face));
    if(abs(det)<1.e-11)return reflectedColor(p+bias,reflect(view,h.normal),h.normal,0.);
    float3 du=cross(v,h.face)/det;
    float3 dv=cross(h.face,u)/det;
    float3 n0=normalAt(part.x,vertex.x);
    float3 n1=normalAt(part.x,vertex.y);
    float3 n2=normalAt(part.x,vertex.z);
    static const float2 samples[4]={
        float2(-.25,-.25),float2(.25,-.25),
        float2(.25,.25),float2(-.25,.25)
    };
    // During playback adjacent pixels integrate opposite diagonals.
    // Pairing samples around the centre avoids shifting a moving edge.
    uint count=(uint)filterSettings.z;
    float4 sum=0.;
    float weight=0.;
    [loop]for(uint k=0;k<count;k++){
        uint corner=count==2u ? (k*2u+(phase&1u)) : k;
        float2 at=xy+samples[corner]*float2(2.,-2.)/resolution.xy;
        float3 start=unproject(at,0.);
        float4 end=mul(clipToWorld,float4(at,1.,1.));
        float3 dir=normalize(end.xyz-start*end.w);
        float denom=dot(dir,h.face);
        if(denom>=-0.01)continue;
        float travel=dot(p-start,h.face)/denom;
        float3 origin=start+dir*travel;
        float3 coordinates=max(barycentric(float2(dot(origin-a,du),dot(origin-a,dv))),0.);
        float3 normal=n0*coordinates.x+n1*coordinates.y+n2*coordinates.z;
        float r2=dot(normal,normal);
        normal=r2>1.e-12 ? normal*rsqrt(r2) : h.normal;
        float2 disk=samples[(corner+(phase>>1u)*2u)%4u]*2.;
        sum+=reflectedColor(origin+bias,reflect(dir,normal),normal,disk);
        weight+=1.;
    }
    return sum/max(weight,1.);
}
[numthreads(8,8,1)]
void trace(uint3 id:SV_DispatchThreadID){
    if(any(id.xy>=resolution.xy))return;
    float2 xy=(id.xy+0.5)/resolution.xy*float2(2.,-2.)+float2(-1.,1.);
    float3 origin=unproject(xy,0.);
    // Subtracting two positions close to the near plane loses precision
    // on distant subjects. Keep the far point homogeneous (also works in ortho).
    float4 farPoint=mul(clipToWorld,float4(xy,1.,1.));
    float3 direction=normalize(farPoint.xyz-origin*farPoint.w);
    uint phase=(id.x&1u)^((id.y&1u)*3u);
    uint4 result=uint4(0,0,0xffffffffu,0xffffffffu);
    Hit hit;
    bool found=intersect(origin,direction,10000.,hit);
    float3 p=origin+hit.t*direction;
    if((scene.z&4) && direction.y<-.0001 && origin.y>0. && (!found || p.y < -0.005)){
        // Mark the virtual y=0 plane with a reserved word. The fullscreen
        // pass projects it into the regular depth buffer before blending.
        float3 floorPoint=origin+(-origin.y/direction.y)*direction;
        float coverage;
        shadows(floorPoint,float3(0,1,0),direction,32,uint2(0xffffffff,0xffffffff),phase,coverage);
        result=uint4(asuint(coverage),0xffffffffu,asuint(floorPoint.xz));
    }else if(found){
        // Fade through the floor-angle boundary instead of switching
        // whole pixels from diffuse to mirror on curved stage geometry.
        float amount=mirror.y<0.?1.:smoothstep(mirror.y-0.07,mirror.y+0.07,hit.normal.y);
        bool glossy=(scene.z&1u)&&(hit.flags&1u)&&amount>0.;
        // View depth is positive and bounded by 10,000. Pack its magnitude
        // as FP16, then use the sign bit for reflectivity and the high word
        // for the receiver. The all-ones word is reserved for the virtual floor.
        uint depth=f32tof16(max(0.,dot(p-eye.xyz,forward.xyz)));
        result.y=(hit.flags&0xffff0000u)|(glossy?0x8000u:0u)|depth;
        if((scene.z&2) && (hit.flags&16)){
            float coverage;
            result.zw=shadows(p,hit.face,direction,8,uint2(hit.part,hit.primitive),phase,coverage);
        }
        if(glossy){
            float4 r=mirrorPixel(xy,p,direction,hit,phase);
            if(r.a>0.)result.x=packColor(r.rgb/r.a,mirror.x*r.a*amount);
        }
    }
    image.Store4(id.y*resolution.z+id.x*16,result);
}
