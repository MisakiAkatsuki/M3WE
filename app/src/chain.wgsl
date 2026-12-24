// Each invocation owns one animated bone and one endpoint state. Group-local
// Jacobi iterations transfer motion down a chain before skinning. All lanes
// (including unused lanes) reach the same synchronization points.
struct Bone { x:vec4f,y:vec4f,z:vec4f,q:vec4f,pivot:vec4f }
struct Link { head:vec4f,tip:vec4f,ids:vec4u,material:vec4f,tether:vec4u }
struct Collider { centre:vec4f,segment:vec4f,ids:vec4u }
struct Motion { position:vec4f,velocity:vec4f,origin:vec4f,axis:vec4f,centre:vec4f,segment:vec4f }
struct Params { dt:f32,firstImpulse:u32,period:u32,impulseFrames:u32,counts:vec4u,flags:vec4u,forces:array<vec4f,16> }
@group(0) @binding(0) var<storage,read_write> basis:array<Bone>;
@group(0) @binding(1) var<storage,read> links:array<Link>;
@group(0) @binding(2) var<storage,read> colliders:array<Collider>;
@group(0) @binding(3) var<storage,read_write> history:array<Motion>;
@group(0) @binding(4) var<uniform> info:Params;
var<workgroup> solved:array<vec4f,128>;
var<workgroup> turns:array<vec4f,128>;
var<workgroup> spheres:array<vec4f,128>;
var<workgroup> segments:array<vec4f,128>;

fn linear(b:Bone,p:vec3f)->vec3f {return b.x.xyz*p.x+b.y.xyz*p.y+b.z.xyz*p.z;}
fn point(b:Bone,p:vec3f)->vec3f {return linear(b,p)+vec3f(b.x.w,b.y.w,b.z.w);}
fn product(a:vec4f,b:vec4f)->vec4f {
    return vec4f(a.w*b.xyz+b.w*a.xyz+cross(a.xyz,b.xyz),a.w*b.w-dot(a.xyz,b.xyz));
}
fn rotate(q:vec4f,v:vec3f)->vec3f {return v+2.*cross(q.xyz,cross(q.xyz,v)+q.w*v);}
fn safe_axis(v:vec3f,def:vec3f)->vec3f {
    let len2=dot(v,v);
    return select(def,v*inverseSqrt(max(1e-12,len2)),len2>1e-10);
}
fn limited(v:vec3f,maximum:f32)->vec3f{return v*min(1.,maximum*inverseSqrt(max(dot(v,v),1e-10)));}

fn arc_between(a:vec3f,b:vec3f)->vec4f {
    let arc=vec4f(cross(a,b),1.+dot(a,b));
    return select(vec4f(0.,0.,0.,1.),arc*inverseSqrt(max(dot(arc,arc),1e-12)),arc.w>0.00001);
}
fn constrain_cone(dir:vec3f,axis:vec3f,cs:vec2f)->vec3f {
    let along=dot(dir,axis);
    if along>=cs.x {return dir;}
    let side=dir-axis*along;
    let len2=dot(side,side);
    return select(axis,axis*cs.x+side*(cs.y*inverseSqrt(max(1e-12,len2))),len2>1e-10);
}

// Closest points between the free part of a link and a finite capsule
// centre line. The old centre/tip samples missed contact between the two.
// Near the fixed joint taper the response to avoid amplifying tiny errors.
fn contact(pin:vec3f,end:vec3f,link:Link,aim:vec3f)->vec3f {
    var p=end;
    for(var j=0u;j<info.counts.y;j++){
        let other=colliders[j].ids;
        if((link.ids.w&other.y)==0u || (other.z&link.ids.z)==0u){continue;}
        let centre=spheres[j];
        let ab=segments[j];
        let r=pin-centre.xyz;
        let d=p-pin;
        let dd=max(dot(d,d),1e-10);
        let db=dot(d,ab.xyz);
        let rb=dot(r,ab.xyz);
        let dr=dot(d,r);
        let proj=dd-db*db*ab.w;
        let seed=select(-dr/dd,(db*rb*ab.w-dr)/max(proj,1e-9),proj>dd*0.00001);
        let t=clamp((rb+clamp(seed,0.2,1.)*db)*ab.w,-1.,1.);
        let u=clamp((t*db-dr)/dd,0.2,1.);
        let diff=r+u*d-ab.xyz*t;
        let size=link.head.w+centre.w;
        let d2=dot(diff,diff);
        if(d2<size*size){
            let normal=safe_axis(diff,safe_axis(r,aim));
            p+=normal*min(0.4*sqrt(dd),(size-sqrt(d2))/max(u,0.38));
        }
    }
    return p;
}

@compute @workgroup_size(128)
fn solve(@builtin(local_invocation_index) id:u32){
    let n=info.counts.x;
    let i=min(id,n-1u);
    let link=links[i];
    let b=basis[link.tether.x];
    let root=point(b,link.head.xyz);
    let axis=linear(b,link.tip.xyz-link.head.xyz);
    let len=max(0.0001,length(axis));
    let parent=link.ids.y;
    let previous=history[i];
    let reset=info.counts.w!=0u || distance(previous.origin.xyz,root)>max(5.,len*4.);
    let lastRoot=select(previous.origin.xyz,root,reset);
    let lastDir=select(previous.axis.xyz,axis,reset);
    var p=select(previous.position.xyz,root+axis,reset);
    var v=select(previous.velocity.xyz,vec3f(0.),reset);
    let dt=info.dt;
    if(id<n){solved[id]=vec4f(p,1.);turns[id]=vec4f(0.,0.,0.,1.);}
    var c0=vec4f(0.);var c1=c0;
    var a0=vec4f(0.);var a1=a0;
    if(id<info.counts.y){
        let obstacle=colliders[id];
        let transform=basis[obstacle.ids.x];
        a1=vec4f(linear(transform,obstacle.segment.xyz),0.);
        c1=vec4f(point(transform,obstacle.centre.xyz),obstacle.centre.w);
        let moved=info.counts.w!=0u || distance(history[id].centre.xyz,c1.xyz)>5.;
        c0=select(history[id].centre,c1,moved);
        a0=select(history[id].segment,a1,moved);
        // A capsule is symmetric about its centre. Choose the shorter arc.
        if(dot(a0.xyz,a1.xyz)<0.){a0=-a0;}
    }
    workgroupBarrier();

    for(var step=0u;step<info.counts.z;step++){
        let t=f32(step+1u)/f32(info.counts.z);
        if(id<info.counts.y){
            let half_axis=mix(a0.xyz,a1.xyz,t);
            segments[id]=vec4f(half_axis,1./max(dot(half_axis,half_axis),1e-10));
            spheres[id]=mix(c0,c1,t);
        }
        workgroupBarrier();
        let origin=mix(lastRoot,root,t);
        let aim=safe_axis(mix(lastDir,axis,t),axis/len);
        let previousPos=p;
        let pin=select(origin,solved[min(parent,n-1u)].xyz,parent<n);
        // An angular spring pulls the free end toward the incoming animation.
        let acceleration=info.forces[step].xyz+(pin+aim*len-p)*link.material.y;
        v=limited((v+acceleration*dt)*exp(-link.tip.w*dt),65.);
        // Transfer part of the animated root's motion immediately. Do not
        // feed a second impulse into history when the head changes direction.
        let carry=(root-lastRoot)*(0.38/f32(info.counts.z));
        p+=v*dt+carry;
        var lambda=0.;
        let alpha=0.000002/(dt*dt);
        let inverseMass=1./link.material.x;
        // A distance and a swing constraint bound each segment. The head
        // follows its parent. Anchored roots follow the interpolated animation.
        for(var k=0u;k<8u;k++){
            let pivot=select(origin,solved[min(parent,n-1u)].xyz,parent<n);
            // Project again after parent motion has propagated down the chain.
            if(id<n && (k==0u || k==5u)){p=contact(pivot,p,link,aim);}
            let delta=p-pivot;
            let dist=length(delta);
            let dl=(len-dist-alpha*lambda)/(inverseMass+alpha);
            lambda+=dl;
            p+=safe_axis(delta,aim)*(inverseMass*dl);
            let inherited=rotate(turns[min(parent,n-1u)],aim);
            let reference=select(aim,safe_axis(mix(aim,inherited,0.82),aim),parent<n);
            let dir=constrain_cone(safe_axis(p-pivot,aim),reference,link.material.zw);
            // Limit accumulated bending even on long chains whose individual
            // joints allow an almost unrestricted rotation.
            let bounded=constrain_cone(dir,aim,vec2f(0.7648422,0.6442177));
            p=pivot+bounded*length(p-pivot);
            if(info.flags.x!=0u){p.y=max(p.y,link.head.w);}
            workgroupBarrier();
            if(id<n){
                solved[id]=vec4f(p,1.);
                turns[id]=arc_between(aim,safe_axis(p-pivot,aim));
            }
            workgroupBarrier();
        }
        v=limited((p-previousPos-carry)/dt,38.);
    }
    let fixed=select(root,solved[min(parent,n-1u)].xyz,parent<n);
    let axis0=axis/len;
    let axis1=safe_axis(p-fixed,axis0);
    let dq=arc_between(axis0,axis1);
    let q=normalize(product(dq,b.q));
    let tr=fixed-rotate(q,link.head.xyz);
    storageBarrier();
    if(id<info.counts.y){history[id].centre=c1;history[id].segment=a1;}
    if(id<n){
        history[id].position=vec4f(p,1.);history[id].velocity=vec4f(v,0.);
        history[id].origin=vec4f(root,1.);history[id].axis=vec4f(axis,0.);
        basis[link.ids.x]=Bone(vec4f(rotate(dq,b.x.xyz),tr.x),
            vec4f(rotate(dq,b.y.xyz),tr.y),vec4f(rotate(dq,b.z.xyz),tr.z),
            q,vec4f(fixed,1.));
    }
}
