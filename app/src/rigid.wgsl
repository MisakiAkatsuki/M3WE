// One workgroup owns one complete rig. A batch never writes a moving
// body twice. Static bodies can be read by any number of constraints.
struct Bone { x:vec4f, y:vec4f, z:vec4f, q:vec4f, pivot:vec4f }
struct Rigid {
    position:vec4f, bind:vec4f, shape:vec4f, inertia:vec4f, modern:vec4f,
    material:vec4f, rates:vec4f, ids:vec4u, parent:vec4u, offset:vec4f, root:vec4f,
    neighbours:array<vec4u,2>,
    support:array<vec4f,6>,
}
struct Limit {
    ids:vec4u, armA:vec4f, armB:vec4f, frameA:vec4f, frameB:vec4f,
    axialA:vec4f, axialB:vec4f, lower:vec4f, upper:vec4f,
    angleMin:vec4f, angleMax:vec4f, linear:vec4f, angular:vec4f,
}
struct Pose { p:vec3f, mass:f32, q:vec4f }
struct Speed { v:vec3f, w:vec3f }
struct State { body:Pose, speed:Speed }
// Same 64-byte stride as State. Use the padding of the two velocity
// vectors to retain the visual pivot correction, never a simulation force.
struct History { body:Pose, v:vec3f, xy:u32, w:vec3f, z:f32 }
struct Multiplier { distance:vec3f, angle:vec3f }
struct Impulse { linear:vec4f, torque:vec4f, localLinear:vec4f, localTorque:vec4f }
struct Params {
    dt:f32, firstImpulse:u32, period:u32, impulseFrames:u32,
    counts:vec4u, flags:vec4u,
    forces:array<vec4f,16>, offsets:vec4u,
}

@group(0) @binding(0) var<storage,read_write> basis:array<Bone>;
@group(0) @binding(1) var<storage,read> rig:array<Rigid>;
@group(0) @binding(2) var<storage,read> limits:array<Limit>;
@group(0) @binding(3) var<storage,read_write> history:array<History>;
// One independent rig per workgroup. Only storage buffers use global indices.
@group(0) @binding(4) var<uniform> clocks:array<Params,32>;
var<private> bases:vec4u;
var<private> flags:vec4u;
var<private> bodies:u32;
@group(0) @binding(5) var<storage,read_write> multipliers:array<Multiplier>;
@group(0) @binding(6) var<storage,read> impulses:array<Impulse>;

var<workgroup> world:array<Pose,256>;
// Pack sweep data alongside the velocities within the 16 KiB workgroup budget.
struct Entry { v:vec3f, left:f32, w:vec3f, order:u32 }
var<workgroup> incoming:array<Entry,256>;

fn mul(a:vec4f,b:vec4f)->vec4f {
    return a.w*b + a.x*vec4f(b.w,-b.z,b.y,-b.x)
        + a.y*vec4f(b.z,b.w,-b.x,-b.y) + a.z*vec4f(-b.y,b.x,b.w,-b.z);
}
fn inv(q:vec4f)->vec4f { return vec4f(-q.xyz,q.w); }
fn rotate(q:vec4f,v:vec3f)->vec3f { return v*(q.w*q.w-dot(q.xyz,q.xyz))+q.xyz*(2.*dot(v,q.xyz))+cross(q.xyz,v)*(2.*q.w); }
fn cap(v:vec3f,r:f32)->vec3f { return v*min(1.,r*inverseSqrt(max(dot(v,v),1e-18))); }
fn unit(i:u32)->vec3f { var n=vec3f(0.); n[i]=1.; return n; }
// Reduce to |t| <= tan(pi/8) before expanding atan. Tiny corrections
// become velocities on the next tick, so avoid a fixed absolute error.
fn angle(y:f32,x:f32)->f32 {
    let a=abs(y); let b=abs(x);
    let t=min(a,b)/max(1e-30,max(a,b));
    let reduce=t>0.41421356237;
    let u=select(t,(t-1.)/(t+1.),reduce);
    let h=u*u;
    var p=1./17.;
    p=h*p-1./15.; p=h*p+1./13.; p=h*p-1./11.;
    p=h*p+1./9.; p=h*p-1./7.; p=h*p+1./5.; p=h*p-1./3.;
    var radians=(u+u*h*p)+select(0.,.785398163397,reduce);
    if a>b {radians=1.57079632679-radians;}
    if x<0. {radians=3.14159265359-radians;}
    return select(radians,-radians,y<0.);
}
fn spin(q:vec4f)->vec3f {
    let r=length(q.xyz);
    if r<1e-8 { return vec3f(0.); }
    return (q.xyz/r)*(select(2.,-2.,q.w<0.)*angle(r,abs(q.w)));
}
fn turn(q:vec4f,v:vec3f)->vec4f {
    let r=length(v);
    if r<1e-7 { return q; }
    return normalize(mul(vec4f((v/r)*sin(0.5*r),cos(0.5*r)),q));
}
fn mixPose(a:Pose,b:Pose,t:f32)->Pose {
    if t>=1. {return b;}
    let end=select(b.q,-b.q,dot(a.q,b.q)<0.);
    // A normalized midpoint is also the spherical midpoint.
    if t==.5 {return Pose((a.p+b.p)*.5,a.mass,normalize(a.q+end));}
    return Pose(mix(a.p,b.p,t),a.mass,turn(a.q,spin(mul(end,inv(a.q)))*t));
}
fn euler(q:vec4f)->vec3f {
    // Intrinsic XYZ, matching the normal solver including the singularity.
    let sinY=clamp(2.*(q.x*q.z+q.y*q.w),-1.,1.);
    let xx=1.-2.*(q.y*q.y+q.z*q.z);
    let xy=2.*(q.x*q.y-q.z*q.w);
    let cy=length(vec2f(xx,xy));
    if cy<1.91e-6 {
        return vec3f(angle(2.*(q.y*q.z+q.x*q.w),1.-2.*(q.x*q.x+q.z*q.z)), angle(sinY,cy),0.);
    }
    return vec3f(angle(2.*(q.x*q.w-q.y*q.z),1.-2.*(q.y*q.y+q.x*q.x)),angle(sinY,cy),angle(-xy,xx));
}
fn xyz(v:vec3f)->vec4f {
    let s=sin(v*.5);
    let c=cos(v*.5);
    return vec4f(s.x*c.y*c.z+c.x*s.y*s.z,c.x*s.y*c.z-s.x*c.y*s.z,
                 c.x*c.y*s.z+s.x*s.y*c.z,c.x*c.y*c.z-s.x*s.y*s.z);
}
fn angular(a:Pose,inertia:vec3f,axis:vec3f)->vec3f {
    return rotate(a.q,inertia*rotate(inv(a.q),axis));
}
fn arm(a:Pose,inertia:vec3f,r:vec3f,n:vec3f)->vec4f {
    let t=cross(r,n);
    let u=angular(a,inertia,t);
    return vec4f(u,a.mass+dot(u,t));
}
fn bounded(v:vec3f,lo:vec3f,hi:vec3f,k:vec3f)->vec3f {
    let goal=v/(1.+max(vec3f(0.),k)*.2);
    return select(goal,min(hi,max(lo,goal)),lo<=hi);
}
fn shift(a:Pose,n:vec3f,t:vec3f,amount:f32,bound:f32)->Pose {
    return Pose(a.p+n*(a.mass*amount),a.mass,turn(a.q,cap(t*amount,bound)));
}
// As in Constraint::solve_motion, the accumulated impulse covers a whole
// tick. The spring does not get stronger when more rows are iterated.
fn motionImpulse(value:f32,lo:f32,hi:f32,speed:f32,spring:f32,weight:f32,previous:f32)->vec2f {
    if weight<=0. {return vec2f(0.,previous);}
    let recovery=.475;
    if lo==hi {return vec2f((speed+(value-lo)*recovery)/weight,previous);}
    var sum:f32;
    if lo<hi && value<lo {
        sum=min(0.,previous+(speed+(value-lo)*recovery)/weight);
    } else if lo<hi && value>hi {
        sum=max(0.,previous+(speed+(value-hi)*recovery)/weight);
    } else {
        let force=value*clamp(spring,0.,1./weight);
        let next=value+speed-(force-previous)*weight;
        sum=force;
        if lo<hi && (next<lo || next>hi) {sum+=(next-clamp(next,lo,hi))/weight;}
    }
    return vec2f(sum-previous,sum);
}
fn jointMotion(index:u32,dt:f32,first:bool) {
    let c=limits[bases.y+index];
    if c.armB.w==0. {return;}
    let i=c.ids.x;
    let j=c.ids.y;
    let a=world[i];
    let b=world[j];
    let ai=rig[bases.x+i].inertia.xyz;
    let bi=rig[bases.x+j].inertia.xyz;
    var l=Multiplier();
    if !first {l=multipliers[bases.y+index];}
    var va=incoming[i].v*dt;
    var vb=incoming[j].v*dt;
    var wa=incoming[i].w*dt;
    var wb=incoming[j].w*dt;
    let qa=mul(a.q,c.frameA);
    let qb=mul(b.q,c.frameB);
    let angles=euler(normalize(mul(inv(qb),qa)));
    let x=rotate(qb,unit(0u));
    let z=rotate(qa,unit(2u));
    let y=cross(z,x);
    var axes=mat3x3f(rotate(qa,unit(0u)),rotate(qa,unit(1u)),z);
    if dot(y,y)>1e-8 {
        let n=normalize(y);
        axes=mat3x3f(cross(n,z),n,cross(x,n));
    }
    let dt2=dt*dt;
    for(var k=0u;k<3u;k++) {
        let n=axes[k];
        let ta=angular(a,ai,n);
        let tb=angular(b,bi,n);
        let impulse=motionImpulse(angles[k],c.angleMin[k],c.angleMax[k],dot(wa-wb,n),
            c.angular[k]*dt2,dot(ta+tb,n),l.angle[k]);
        l.angle[k]=impulse.y;
        wa-=ta*impulse.x;
        wb+=tb*impulse.x;
    }
    let ra=rotate(a.q,c.armA.xyz);
    let rb=rotate(b.q,c.armB.xyz);
    let offset=b.p+rb-a.p-ra;
    for(var k=0u;k<3u;k++) {
        let n=rotate(qa,unit(k));
        let ca=cross(ra,n);
        let cb=cross(rb,n);
        let ta=angular(a,ai,ca);
        let tb=angular(b,bi,cb);
        let speed=dot(vb-va,n)+dot(wb,cb)-dot(wa,ca);
        let impulse=motionImpulse(dot(offset,n),c.lower[k],c.upper[k],speed,c.linear[k]*dt2,
            a.mass+b.mass+dot(ta,ca)+dot(tb,cb),l.distance[k]);
        l.distance[k]=impulse.y;
        va+=n*(a.mass*impulse.x);
        vb-=n*(b.mass*impulse.x);
        wa+=ta*impulse.x;
        wb-=tb*impulse.x;
    }
    multipliers[bases.y+index]=l;
    if a.mass>0. {incoming[i].v=va/dt; incoming[i].w=cap(wa,.785398163397)/dt;}
    if b.mass>0. {incoming[j].v=vb/dt; incoming[j].w=cap(wb,.785398163397)/dt;}
}
fn joint(index:u32,dt2:f32,first:bool) {
    let c=limits[bases.y+index];
    if flags.y==0u && c.armB.w!=0. {return;}
    let i=c.ids.x;
    let j=c.ids.y;
    var a=world[i];
    var b=world[j];
    let point=c.armA.w>0.;
    if flags.y==0u {
        let ai=rig[bases.x+i].inertia.xyz;
        let bi=rig[bases.x+j].inertia.xyz;
        let ra=rotate(a.q,c.armA.xyz);
        let rb=rotate(b.q,c.armB.xyz);
        var e=b.p+rb-a.p-ra;
        if !point && (any(c.lower.xyz!=vec3f(0.)) || any(c.upper.xyz!=vec3f(0.))) {
            let frame=mul(a.q,c.frameA);
            let v=rotate(inv(frame),e);
            e=rotate(frame,v-bounded(v,c.lower.xyz,c.upper.xyz,c.linear.xyz*((a.mass+b.mass)*dt2)));
        }
        let d=length(e);
        if d>1e-6 {
            let axis=e/d;
            let ta=arm(a,ai,ra,axis);
            let tb=arm(b,bi,rb,axis);
            let amount=d/max(1e-12,ta.w+tb.w);
            a=shift(a,axis,ta.xyz,amount,.35);
            b=shift(b,axis,tb.xyz,-amount,.35);
        }
        if !point {
            let frame=mul(a.q,c.frameA);
            let relative=mul(inv(mul(b.q,c.frameB)),frame);
            let v=euler(normalize(relative));
            let error=v-bounded(v,c.angleMin.xyz,c.angleMax.xyz,c.angular.xyz*(c.axialA.xyz+c.axialB.xyz)*dt2);
            if dot(error,error)>=1e-12 {
                let goal=v-error;
                let diff=rotate(frame,spin(mul(inv(relative),xyz(goal))));
                let wa=dot(diff,angular(a,ai,diff));
                let wb=dot(diff,angular(b,bi,diff));
                if wa+wb>0. {
                    a.q=turn(a.q,diff*(wa/(wa+wb)));
                    b.q=turn(b.q,-diff*(wb/(wa+wb)));
                }
            }
        }
    } else {
        let ai=rig[bases.x+i].modern.xyz;
        let bi=rig[bases.x+j].modern.xyz;
        var l=Multiplier();
        if !first { l=multipliers[bases.y+index]; }
        for(var k=0u;k<3u;k++) {
            let ra=rotate(a.q,c.armA.xyz);
            let rb=rotate(b.q,c.armB.xyz);
            let n=select(rotate(mul(a.q,c.frameA),unit(k)),unit(k),point);
            let v=dot(b.p+rb-a.p-ra,n);
            let ta=arm(a,ai,ra,n);
            let tb=arm(b,bi,rb,n);
            let amount=xpbd(v,select(c.lower[k],0.,point),select(c.upper[k],0.,point),
                            c.linear[k]*dt2,ta.w+tb.w,l.distance[k]);
            l.distance[k]=amount.y;
            a=shift(a,n,ta.xyz,amount.x,.5);
            b=shift(b,n,tb.xyz,-amount.x,.5);
        }
        if !point {
            for(var k=0u;k<3u;k++) {
                let frame=mul(a.q,c.frameA);
                let v=spin(mul(inv(mul(b.q,c.frameB)),frame))[k];
                let n=rotate(frame,unit(k));
                let ta=angular(a,ai,n);
                let tb=angular(b,bi,n);
                let amount=xpbd(v,c.angleMin[k],c.angleMax[k],c.angular[k]*dt2,dot(n,ta+tb),l.angle[k]);
                l.angle[k]=amount.y;
                a.q=turn(a.q,cap(-ta*amount.x,.5));
                b.q=turn(b.q,cap(tb*amount.x,.5));
            }
        }
        multipliers[bases.y+index]=l;
    }
    if a.mass>0. {world[i]=a;}
    if b.mass>0. {world[j]=b;}
}
fn xpbd(v:f32,lo:f32,hi:f32,k:f32,weight:f32,lambda:f32)->vec2f {
    if weight<=0. {return vec2f(0.,lambda);}
    var dl=0.;
    if k>0. && lo!=hi {dl=(k*v-lambda)/(1.+k*weight);}
    let stored=lambda+dl;
    if lo<=hi {
        let goal=v-weight*dl;
        if goal<lo {dl=(v-lo)/weight;}
        if goal>hi {dl=(v-hi)/weight;}
    }
    return vec2f(dl,stored);
}

// Contacts are projected from a common pose snapshot so adjacent cloth
// panels never race. Only pairs permitted by both group masks are visited.
fn segment(p:Pose,d:Rigid)->vec3f {
    if d.ids.y==2u {return rotate(p.q,vec3f(0.,.5*d.shape.y,0.));}
    return vec3f(0.);
}
fn extent(p:Pose,d:Rigid,n:vec3f)->f32 {
    if d.ids.y==1u { return dot(d.shape.xyz,abs(rotate(inv(p.q),n))); }
    return d.inertia.w+abs(dot(segment(p,d),n));
}
fn closest(offset:vec3f,u:vec3f,v:vec3f)->vec2f {
    let uu=dot(u,u); let vv=dot(v,v); let uv=dot(u,v);
    let du=dot(offset,u); let dv=dot(offset,v);
    let det=uu*vv-uv*uv;
    var x=0.; var y=0.;
    if det>1e-12 {x=clamp((uv*dv-du*vv)/det,-1.,1.);}
    if vv>1e-12 {y=clamp((dv+x*uv)/vv,-1.,1.);}
    if uu>1e-12 {x=clamp((uv*y-du)/uu,-1.,1.);}
    return vec2f(x,y);
}
fn lowAxis(v:vec3f)->u32 {
    if v.x<=v.y && v.x<=v.z {return 0u;}
    return select(2u,1u,v.y<=v.z);
}
fn boxes(a:Pose,da:Rigid,b:Pose,db:Rigid)->vec3f {
    // SAT in A's local frame, one vector per set of three axes.
    let q=mul(inv(a.q),b.q);
    let x=rotate(q,vec3f(1.,0.,0.));
    let y=rotate(q,vec3f(0.,1.,0.));
    let z=rotate(q,vec3f(0.,0.,1.));
    let basis=mat3x3f(x,y,z);
    let faces=mat3x3f(abs(x),abs(y),abs(z));
    var size=da.shape.xyz;
    let other=db.shape.xyz;
    let v=a.p-b.p;
    var p=rotate(inv(a.q),v);
    let r=rotate(inv(b.q),v);
    let aDepth=size+faces*other-abs(p);
    let bDepth=other+transpose(faces)*size-abs(r);
    let i=lowAxis(aDepth);
    let j=lowAxis(bDepth);
    var best=min(aDepth[i],bDepth[j]);
    if best<=0. {return vec3f(0.);}
    var n=select(unit(i)*select(1.,-1.,p[i]<0.),
                 basis*unit(j)*select(1.,-1.,r[j]<0.),bDepth[j]<aDepth[i]);
    // In cyclic order, row u is the current A axis in B space.
    // Keep the nine cross products unnormalized until the gap test.
    var u=vec3f(x.x,y.x,z.x);
    var h=vec3f(x.y,y.y,z.y);
    var w=vec3f(x.z,y.z,z.z);
    for(var k=0u;k<3u;k++) {
        let l=h*h+w*w;
        let ra=size.y*abs(w)+size.z*abs(h);
        let rb=other.yzx*abs(u.zxy)+other.zxy*abs(u.yzx);
        let at=p.z*h-p.y*w;
        let invLength=inverseSqrt(max(vec3f(1e-10),l));
        let d=select(vec3f(1e30),(ra+rb-abs(at))*invLength,l>=vec3f(1e-10));
        let t=lowAxis(d);
        if d[t]<=0. {return vec3f(0.);}
        if d[t]<best {
            best=d[t];
            let c=vec3f(0.,-w[t],h[t])*select(invLength[t],-invLength[t],at[t]<0.);
            n=select(select(c,c.zxy,k==1u),c.yzx,k==2u);
        }
        p=p.yzx;
        size=size.yzx;
        let tmp=u;u=h;h=w;w=tmp;
    }
    return rotate(a.q,n*best);
}
fn nearestBox(center:vec3f,axis:vec3f,halfSize:vec3f)->vec4f {
    // For each component the segment parameter has an interval inside
    // the box. Outside it the squared distance is a weighted parabola.
    // A minimizer lies between the earliest exit and the latest entry.
    // Those two constraints are active there. Only the third can change.
    let moving=abs(axis)>vec3f(1e-12);
    let invAxis=1./select(vec3f(1.),axis,moving);
    let mid=-center*invAxis;
    let half=halfSize*abs(invAxis);
    let lo=select(vec3f(-1e30),mid-half,moving);
    let hi=select(vec3f(1e30),mid+half,moving);
    var i=select(0u,1u,lo.y>lo.x);
    var j=select(0u,1u,hi.y<hi.x);
    if lo.z>lo[i] {i=2u;}
    if hi.z<hi[j] {j=2u;}
    var t=clamp(0.,lo[i],max(lo[i],hi[j]));
    if lo[i]>hi[j] {
        let w=axis*axis;
        let pair=w[i]+w[j];
        let sum=w[i]*lo[i]+w[j]*hi[j];
        let k=3u-i-j;
        let guess=sum/pair;
        t=(sum+w[k]*clamp(guess,lo[k],hi[k]))/(pair+w[k]);
    }
    t=clamp(t,-1.,1.);
    let p=center+axis*t;
    return vec4f(p-clamp(p,-halfSize,halfSize),t);
}
fn capsuleBox(a:Pose,da:Rigid,b:Pose,db:Rigid)->vec4f {
    let center=rotate(inv(b.q),a.p-b.p);
    let axis=rotate(inv(b.q),segment(a,da));
    let r=da.inertia.w;
    let halfSize=db.shape.xyz;
    let gap=max(abs(center)-halfSize-abs(axis),vec3f(0.));
    if dot(gap,gap)>=r*r {return vec4f(0.);}
    let nearest=nearestBox(center,axis,halfSize);
    let d=length(nearest.xyz);
    if d>=r {return vec4f(0.);}
    if d>1e-6 {return vec4f(rotate(b.q,nearest.xyz*((r-d)/d)),nearest.w);}
    var best=1e30;
    var delta=vec3f(0.);
    for(var k=0u;k<6u;k++) {
        let x=unit(k%3u);
        let n0=select(x,cross(axis,x),k>=3u);
        if dot(n0,n0)<1e-12 {continue;}
        let n=normalize(n0);
        let at=dot(center,n);
        let depth=max(0.,dot(halfSize,abs(n))+abs(dot(axis,n))+r-abs(at));
        if depth<best {best=depth;delta=n*select(depth,-depth,at<0.);}
    }
    let direction=dot(axis,delta);
    let at=select(nearest.w,-sign(direction),abs(direction)>1e-6);
    return vec4f(rotate(b.q,delta),at);
}
fn contactArm(p:Pose,d:Rigid,n:vec3f,v:vec3f)->vec3f {
    if d.ids.y==1u {
        let axis=rotate(inv(p.q),n);
        let local=clamp(rotate(inv(p.q),v),-d.shape.xyz,d.shape.xyz);
        return rotate(p.q,select(local,sign(axis)*d.shape.xyz,abs(axis)>vec3f(1e-4)));
    }
    let s=segment(p,d);
    let t=dot(s,n);
    let h=clamp(dot(s,v)/max(1e-9,dot(s,s)),-1.,1.);
    return n*d.inertia.w+s*select(h,sign(t),abs(t)>1e-4);
}
struct Hit { n:vec3f, depth:f32, ra:vec3f, rb:vec3f, id:u32 }
fn contact(a:Pose,da:Rigid,b:Pose,db:Rigid,j:u32)->Hit {
    var h=Hit();
    let offset=a.p-b.p;
    var delta=vec3f(0.);
    let boxA=da.ids.y==1u;
    let boxB=db.ids.y==1u;
    let spins=flags.y!=0u || da.parent.w==2u || db.parent.w==2u ||
        (a.mass>0. && da.ids.y==2u && !boxB) || (b.mass>0. && db.ids.y==2u && !boxA);
    if boxA || boxB {
        if boxA && boxB {delta=boxes(a,da,b,db);}
        else if boxA {delta=-capsuleBox(b,db,a,da).xyz;}
        else {delta=capsuleBox(a,da,b,db).xyz;}
        h.depth=length(delta);
        if h.depth<=1e-7 {return h;}
        h.n=delta/h.depth;
        if spins {
            h.ra=contactArm(a,da,-h.n,-offset);
            h.rb=contactArm(b,db,h.n,offset);
        }
    } else {
        let u=segment(a,da);let v=segment(b,db);
        let xy=closest(offset,u,v);
        delta=offset+u*xy.x-v*xy.y;
        let d=length(delta);
        h.depth=da.inertia.w+db.inertia.w-d;
        if h.depth<=1e-7 {return h;}
        if d>1e-6 {h.n=delta/d;}
        else if dot(offset,offset)>1e-12 {h.n=normalize(offset);}
        else {h.n=vec3f(0.,1.,0.);}
        if spins {
            h.ra=u*xy.x-h.n*da.inertia.w;
            h.rb=v*xy.y+h.n*db.inertia.w;
        }
    }
    h.id=j;
    return h;
}
fn moment(d:Rigid)->vec3f {return select(d.inertia.xyz,d.modern.xyz,flags.y!=0u);}
// Re-evaluate the lever arms after projection. A contact normal stays
// associated with the first impact, even if a later pass merges the pair.
struct Contacts { entries:array<vec4f,8>, count:u32 }
fn remember(h:Hit,hits:ptr<function,Contacts>) {
    for(var i=0u;i<(*hits).count;i++) {
        if u32((*hits).entries[i].w)==h.id {return;}
    }
    if (*hits).count<8u {
        (*hits).entries[(*hits).count]=vec4f(h.n,f32(h.id));
        (*hits).count+=1u;
    }
}
fn finalHit(a:Pose,d:Rigid,entry:vec4f)->Hit {
    var h=Hit();
    h.id=u32(entry.w);
    h.n=entry.xyz;
    let b=world[h.id];
    let db=rig[bases.x+h.id];
    let offset=a.p-b.p;
    if flags.y!=0u || d.parent.w==2u || db.parent.w==2u ||
        (a.mass>0. && d.ids.y==2u && db.ids.y!=1u) || (b.mass>0. && db.ids.y==2u && d.ids.y!=1u) {
        if d.ids.y==1u || db.ids.y==1u {
            h.ra=contactArm(a,d,-h.n,-offset);
            h.rb=contactArm(b,db,h.n,offset);
        } else {
            let u=segment(a,d);let v=segment(b,db);
            let xy=closest(offset,u,v);
            h.ra=u*xy.x-h.n*d.inertia.w;
            h.rb=v*xy.y+h.n*db.inertia.w;
        }
    }
    return h;
}
fn restitution(a:Pose,d:Rigid,h:Hit,s:Speed,entry:Speed)->Speed {
    let b=world[h.id];
    let db=rig[bases.x+h.id];
    let other=incoming[h.id];
    let vb=other.v+cross(other.w,h.rb);
    let approach=-dot(entry.v+cross(entry.w,h.ra)-vb,h.n);
    if approach<=1e-6 {return s;}
    let bounce=clamp(d.material.w*db.material.w,0.,1.);
    let projected=history[bases.x+h.id];
    let velocity=s.v+cross(s.w,h.ra)-projected.v-cross(projected.w,h.rb);
    let outSpeed=dot(velocity,h.n);
    let ai=moment(d);let bi=moment(db);
    let eff=max(1e-8,arm(a,ai,h.ra,h.n).w+arm(b,bi,h.rb,h.n).w);
    var impulse=((approach*bounce-outSpeed)/eff)*h.n;
    let tangent=velocity-h.n*outSpeed;
    if dot(tangent,tangent)>1e-12 {
        let t=normalize(tangent);
        let grip=clamp(d.material.z*db.material.z,0.,10.);
        let weight=arm(a,ai,h.ra,t).w+arm(b,bi,h.rb,t).w;
        impulse-=t*min(grip*approach*(1.+bounce)/eff,length(tangent)/max(weight,1e-8));
    }
    return Speed(cap(s.v+impulse*a.mass,150.),cap(s.w+angular(a,ai,cross(h.ra,impulse)),36.));
}

fn sourcePose(d:Rigid)->Pose {
    if d.ids.x==0xffffffffu {return Pose(d.position.xyz,d.position.w,d.bind);}
    let b=basis[bases.z+d.ids.x];
    // Keep the animated pivot exact, even far from the model origin.
    return Pose(b.pivot.xyz+rotate(b.q,d.offset.xyz),d.position.w,mul(b.q,d.bind));
}
fn pin(p:Pose,d:Rigid)->Pose {
    // Pin the animated joint, not the displaced centre of its rigid body.
    var anchor=basis[bases.z+d.ids.x].pivot.xyz;
    if d.parent.x!=0xffffffffu {
        let parent=world[d.parent.x];
        let driver=rig[bases.x+d.parent.x];
        let keyed=basis[bases.z+driver.ids.x];
        let q=normalize(mul(parent.q,inv(driver.bind)));
        let pivot=parent.p-rotate(q,driver.offset.xyz);
        let local=rotate(inv(keyed.q),anchor-keyed.pivot.xyz);
        anchor=pivot+rotate(q,local);
    }
    let orientation=normalize(mul(p.q,inv(d.bind)));
    return Pose(anchor+rotate(orientation,d.offset.xyz),p.mass,p.q);
}
// Rank the left endpoints once for the whole rig, in the same order as
// the regular solver. Body index breaks ties, including coincident bodies.
fn sortBodies(id:u32,n:u32) {
    if id<n {
        let edge=world[id].p.x-rig[bases.x+id].shape.w;
        incoming[id].left=select(0.,edge,abs(edge)<1e30);
    }
    workgroupBarrier();
    if id<n {
        var rank=0u;
        let edge=incoming[id].left;
        var j=0u;
        for(;j+3u<n;j+=4u){
            let left=vec4f(incoming[j].left,incoming[j+1u].left,incoming[j+2u].left,incoming[j+3u].left);
            let index=vec4u(j)+vec4u(0u,1u,2u,3u);
            let before=select(left<vec4f(edge),index<vec4u(id),left==vec4f(edge));
            let add=select(vec4u(0u),vec4u(1u),before);
            rank+=add.x+add.y+add.z+add.w;
        }
        for(;j<n;j++){
            let left=incoming[j].left;
            rank+=select(0u,1u,left<edge || (left==edge && j<id));
        }
        incoming[rank].order=id;
    }
    workgroupBarrier();
}

fn canCollide(d:Rigid,j:u32)->bool {
    let words=select(d.neighbours[0],d.neighbours[1],j>=128u);
    return (words[(j>>5u)&3u]&(1u<<(j&31u)))!=0u;
}
fn boundPoint(p:Pose,d:Rigid,point:vec3f)->vec3f {
    return p.p+rotate(mul(p.q,inv(d.bind)),point-d.position.xyz);
}
// Signed distance and direction of escape for a spherical sample.
fn pointGap(c:vec3f,b:Pose,d:Rigid)->vec4f {
    let v=c-b.p;
    if d.ids.y==1u {
        let q=rotate(inv(b.q),v);
        let r=q-clamp(q,-d.shape.xyz,d.shape.xyz);
        let len=length(r);
        if len>1e-6 {return vec4f(rotate(b.q,r/len),len);}
        let widths=abs(q)-d.shape.xyz;
        var k=select(0u,1u,widths.y>widths.x);
        if widths.z>widths[k] {k=2u;}
        return vec4f(rotate(b.q,unit(k)*select(1.,-1.,q[k]<0.)),widths[k]);
    }
    let axis=segment(b,d);
    let delta=v-axis*clamp(dot(v,axis)/max(1e-9,dot(axis,axis)),-1.,1.);
    let len=length(delta);
    return vec4f(delta/max(1e-6,len),len-d.inertia.w);
}
// Aim the link at the next joint while keeping its twist. The
// anchored and free endpoints share the correction.
fn alignRoot(p:Pose,d:Rigid)->Pose {
    let i=d.parent.z;
    let j=d.parent.y-1u;
    let first=d.position.xyz-d.offset.xyz;
    let next=rig[bases.x+j];
    let second=next.position.xyz-next.offset.xyz;
    let base=boundPoint(world[i],rig[bases.x+i],first);
    let tip=boundPoint(world[j],next,second);
    let rel=mul(p.q,inv(d.bind));
    let along=rotate(rel,second-first);
    let correction=tip-base-along;
    let center=base+(tip-base)*.5;
    let r=rotate(rel,(first-d.position.xyz)+(second-first)*.5);
    var a=p;
    // A longer second link is a poor orientation guide, but the
    // animated socket is still valid. Spend its share of the correction
    // on reducing socket stretch rather than steering towards the tip.
    let gain=1.-smoothstep(d.shape.y,d.shape.y+2.*d.offset.w,next.shape.y);
    if gain<1. {
        let offset=rotate(rel,first-d.position.xyz);
        let err=base-p.p-offset;
        let dist=length(err);
        if dist>d.inertia.w {
            let n=err/dist;
            let response=arm(a,moment(d),offset,n);
            let pull=min(.5*(dist-d.inertia.w),.25*d.shape.y);
            a=shift(a,n,response.xyz,(1.-gain)*pull/max(1e-8,response.w),.2);
        }
        if gain<=0. {return a;}
    }
    let limit=min(.25*d.shape.y,d.offset.w);
    a.p+=cap(center-p.p-r,limit)*gain;
    let axis=cross(along,correction)/max(1e-6,dot(along,along));
    a.q=turn(a.q,cap(axis,.35)*gain);
    return a;
}

// A broad strip resists twist more than its thin driving capsule.
// Adjust the visual fit only, keeping the simulated inertia intact.
fn rimMoment(d:Rigid)->vec3f {
    let invI=moment(d);
    let r=max(d.inertia.w,d.offset.w);
    let ratio=d.inertia.w/max(r,.0001);
    return vec3f(invI.x,invI.y*ratio*ratio,invI.z);
}

// Evaluate the same two-bone blend as the vertex shader. The parent is
// animated, so only the simulated bone can absorb this correction.
fn protectRoot(p:Pose,d:Rigid,physical:bool)->Pose {
    var a=p;
    let anchor=d.parent.z;
    let fixed=boundPoint(world[anchor],rig[bases.x+anchor],d.root.xyz);
    let base=boundPoint(world[anchor],rig[bases.x+anchor],d.position.xyz-d.offset.xyz);
    let weight=d.root.w;
    // Only the collider radius participates in velocity integration.
    // Use the width of the skinned section for the output pose.
    for(var index=0u;index<bodies;index++) {
        // The host packs the kinematic indices in model order; the first
        // invalid index ends the list.
        let j=rig[bases.x+index].ids.w;
        if j>=bodies {break;}
        if j==anchor || !canCollide(d,j) {continue;}
        let b=world[j];
        let db=rig[bases.x+j];
        var radius=select(d.offset.w,d.inertia.w,physical);
        let sample=boundPoint(a,d,d.root.xyz);
        let center=mix(fixed,sample,weight);
        let delta=center-b.p;
        let bound=db.shape.w+radius;
        if dot(delta,delta)>=bound*bound {continue;}
        var outside=true;
        if !physical && db.ids.y==1u {
            let rest=rotate(inv(db.bind),d.root.xyz-db.position.xyz);
            let face=abs(rest)-db.shape.xyz;
            let penetration=min(0.,max(face.x,max(face.y,face.z)));
            outside=penetration>=0.;
            if !outside {radius=max(d.inertia.w,radius+penetration);}
        }
        let gap=pointGap(center,b,db);
        if gap.w>=radius {continue;}
        var n=gap.xyz;
        var need=radius-gap.w;
        var reach=radius;
        if outside && !physical && db.ids.y==1u && d.parent.y>0u {
            // Follow the face meeting the next joint at a box corner.
            let k=d.parent.y-1u;
            let next=rig[bases.x+k];
            let pivot=boundPoint(world[k],next,next.position.xyz-next.offset.xyz);
            let side=pointGap(pivot,b,db);
            let strength=smoothstep(0.,radius,side.w)*smoothstep(-.5,0.,dot(n,side.xyz));
            let out=mix(n,side.xyz,strength);
            if dot(out,out)>1e-6 {
                n=normalize(out);
                need=radius+extent(b,db,n)-dot(center-b.p,n);
                need=min(need,2.*(radius-gap.w));
            }
        }
        if !physical && db.ids.y!=1u {
            // Bias toward the side connected to the scalp. Fade the bias
            // when the animated attachment itself is inside the limb.
            let upstream=pointGap(base,b,db);
            let safe=clamp(1.+upstream.w/max(db.inertia.w,.0001),0.,1.);
            // At a shoulder pinch the two normals can point in opposite
            // directions. Clear the limb in one move before projecting
            // the rest of the capsule, or it pushes the patch back inside.
            let crossed=smoothstep(.2,.85,-dot(n,upstream.xyz))*smoothstep(.65,1.,safe);
            // A thick blended section needs more guidance from its
            // fixed end than a section already covered by the collider.
            let bias=max(.6,1.-d.inertia.w/radius);
            let preferred=mix(n,upstream.xyz,mix(bias*safe,1.,crossed));
            reach+=crossed*min(.5*d.shape.y,2.*db.inertia.w);
            if dot(preferred,preferred)>1e-6 {
                n=normalize(preferred);
                // Use the local contact plane, not a distant cap.
                let axis=segment(b,db);
                let edge=b.p+axis*clamp(dot(center-b.p,axis)/max(1e-9,dot(axis,axis)),-1.,1.);
                need=radius+db.inertia.w-dot(center-edge,n);
            }
        }
        let response=arm(a,select(rimMoment(d),moment(d),physical),sample-a.p,n);
        let depth=min(need/weight,reach);
        a=shift(a,n,response.xyz,depth/max(1e-8,response.w),.2);
    }
    if !physical && d.parent.y>0u {
        // Keep a patch near its animated socket. An excessive correction
        // would stretch the triangles from the parent to the free link.
        let r=rotate(mul(a.q,inv(d.bind)),-d.offset.xyz);
        let delta=base-a.p-r;
        let distance=length(delta);
        let limit=.5*d.shape.y+d.offset.w;
        if distance>limit {
            let n=delta/distance;
            let response=arm(a,moment(d),r,n);
            a=shift(a,n,response.xyz,(distance-limit)/max(1e-8,response.w),.2);
        }
    }
    return a;
}

// The skin can cross a rounded limb even if both ends are outside it.
// Compute distance to the whole strip and the influence of the free end.
fn stripGap(a:vec3f,b:vec3f,wa:f32,wb:f32,center:vec3f,v:vec3f,radius:f32)->vec4f {
    let u=(b-a)*.5;
    let r=a+u-center;
    let xy=closest(r,u,v);
    let delta=r+u*xy.x-v*xy.y;
    let dist2=dot(delta,delta);
    if dist2>=radius*radius {return vec4f(0.);}
    let t=.5*(xy.x+1.);
    let influence=mix(wa,wb,t);
    let gap=sqrt(dist2);
    var n=delta/max(1e-6,gap);
    if gap<=1e-6 {
        let offset=a-center;
        let initial=offset-v*clamp(dot(offset,v)/max(1e-9,dot(v,v)),-1.,1.);
        n=initial/max(length(initial),1e-6);
    }
    return vec4f(n,(radius-gap)/max(.25,influence));
}
fn stripContact(a:vec3f,b:vec3f,c:vec3f,weight:f32,center:vec3f,v:vec3f,radius:f32)->vec4f {
    let inner=stripGap(a,b,0.,weight,center,v,radius);
    let outer=stripGap(b,c,weight,1.,center,v,radius);
    return select(inner,outer,outer.w>inner.w);
}

// Fit the exposed edge of a two-bone strip, using its actual weights.
fn fitRim(p:Pose,d:Rigid,id:u32)->Pose {
    let anchor=d.parent.z;
    let driver=rig[bases.x+anchor];
    let parent=world[anchor];
    let linked=d.parent.x<bodies;
    let joint=d.position.xyz-d.offset.xyz;
    let seam=boundPoint(parent,driver,joint);
    let ring=select(d.support[0],d.root,d.root.w>0.);
    let fixed=boundPoint(parent,driver,ring.xyz);
    let radius=max(d.inertia.w,d.offset.w);
    // Bound the width of the free link using the radial extent of the rim.
    // Use it only here, leaving the solver and authored masses unchanged.
    var shaft=d;
    if linked {
        let u=rotate(d.bind,unit(1u));
        for(var k=0u;k<6u;k++) {
            let sample=rig[bases.x+id].support[k];
            if sample.w<=0. {break;}
            let v=sample.xyz-d.position.xyz;
            let margin=min(length(v-u*dot(u,v)),min(.25*d.shape.y,2.*radius));
            shaft.inertia.w=max(shaft.inertia.w,margin);
        }
    }
    var a=p;
    for(var index=0u;index<bodies;index++){
        let j=rig[bases.x+index].ids.w;
        if j>=bodies {break;}
        if j==anchor || !canCollide(d,j) {continue;}
        let other=rig[bases.x+j];
        let b=world[j];
        // A shared edge inherits exclusions from both ends.
        if linked && !canCollide(driver,j) {continue;}
        if linked && other.ids.y==1u {
            a.p+=capsuleBox(a,shaft,b,other).xyz;
            continue;
        }
        let center=mix(fixed,boundPoint(a,d,ring.xyz),ring.w);
        let delta=center-b.p;
        let limit=other.shape.w+d.shape.w+radius;
        if dot(delta,delta)>limit*limit {continue;}
        let axis=segment(a,d);
        let tip=a.p+select(-axis,axis,dot(axis,a.p-boundPoint(a,d,joint))>=0.);
        let limb=segment(b,other);
        let cover=other.support[0];
        let extra=b.p+rotate(b.q,cover.xyz);
        let span=rotate(b.q,vec3f(0.,.5*other.support[1].y,0.));
        var deepest=0.;
        var normal=vec3f(0.);
        var lever=vec3f(0.);
        for(var k=0u;k<6u;k++){
            let sample=rig[bases.x+id].support[k];
            if sample.w<=0. {break;}
            let point=boundPoint(a,d,sample.xyz);
            let skin=mix(boundPoint(parent,driver,sample.xyz),point,sample.w);
            if linked {
                let width=.5*shaft.inertia.w;
                var gap=stripContact(seam,skin,tip,sample.w,b.p,limb,other.inertia.w+width);
                if cover.w>0. {
                    let cloth=stripContact(seam,skin,tip,sample.w,extra,span,cover.w+width);
                    gap=select(gap,cloth,cloth.w>gap.w);
                }
                if gap.w>deepest && dot(gap.xyz,gap.xyz)>.5 {
                    deepest=gap.w;
                    normal=gap.xyz;
                }
                continue;
            }
            let gap=pointGap(skin,b,other);
            let margin=min(.25*radius,.25*other.inertia.w);
            let required=(margin-gap.w)/sample.w;
            if required>deepest && dot(gap.xyz,gap.xyz)>.5 {
                deepest=required;
                normal=gap.xyz;
                lever=point-a.p;
            }
        }
        if deepest>0. {
            if d.root.w==0. {
                // The weighted centre is already covered. A correction
                // at just one edge should not spin a wide sheet.
                a.p+=normal*min(deepest,select(radius,2.*radius,linked));
                continue;
            }
            let response=arm(a,rimMoment(d),lever,normal);
            a=shift(a,normal,response.xyz,min(deepest,radius)/max(1e-8,response.w),.15);
        }
    }
    return a;
}

// Trace each end of the strand in the animated body's local space. A
// separating plane bounds the first time either end can reach the body.
// Test that time against the entire segment, including contact at its middle.
fn sweepGap(c:vec3f,u:vec3f,b:Rigid)->vec3f {
    if b.ids.y==1u {return nearestBox(c,u,b.shape.xyz).xyz;}
    let v=vec3f(0.,select(0.,b.shape.y*.5,b.ids.y==2u),0.);
    let xy=closest(c,u,v);
    return c+u*xy.x-v*xy.y;
}
fn sweepStrand(prev:Pose,p:Pose,d:Rigid,dt:f32,hits:ptr<function,Contacts>)->Pose {
    var a=p;
    let oldAxis=segment(prev,d);
    let newAxis=segment(a,d);
    for(var index=0u;index<bodies;index++) {
        let j=rig[bases.x+index].ids.w;
        if j>=bodies {break;}
        if !canCollide(d,j) {continue;}
        let b=world[j];
        let other=rig[bases.x+j];
        let travel=incoming[j].v*dt;
        let start=prev.p-b.p+travel;
        let end=a.p-b.p;
        let shiftBy=end-start;
        // Closest point on the swept centre line, including a complete
        // crossing with both endpoints outside the bounding spheres.
        let near=start+shiftBy*clamp(-dot(shiftBy,start)/max(dot(shiftBy,shiftBy),1e-15),0.,1.);
        let bound=d.shape.w+other.shape.w;
        if dot(near,near)>bound*bound {continue;}

        let box=other.ids.y==1u;
        let thickness=select(other.inertia.w,min(min(other.shape.x,other.shape.y),other.shape.z),box);
        let radius=d.inertia.w+select(other.inertia.w,0.,box);
        let limit=d.inertia.w+thickness;
        let rotation=inv(b.q);
        let startRotation=mul(rotation,turn(vec4f(0.,0.,0.,1.),incoming[j].w*dt));
        let c0=rotate(startRotation,start);
        let c1=rotate(rotation,end);
        let u0=rotate(startRotation,oldAxis);
        let u1=rotate(rotation,newAxis);
        let dv=c1-c0;
        let du=u1-u0;
        let speed2=dot(dv,dv)+dot(du,du)+2.*abs(dot(du,dv));
        if speed2<.64*limit*limit {continue;}
        var t=0.;
        for(var k=0u;k<8u;k++) {
            let delta=sweepGap(c0+t*dv,u0+t*du,other);
            let distanceToAxis=length(delta);
            if distanceToAxis<1e-6 {break;}
            let n=delta/distanceToAxis;
            let closing=abs(dot(du,n))-dot(dv,n);
            if closing<=1e-6 {break;}
            let gap=distanceToAxis-radius;
            if gap<=1e-5 {
                // Leave same-side contacts and sliding to the ordinary solver.
                if dot(n,sweepGap(c1,u1,other))>1e-6 {break;}
                let normal=rotate(b.q,n);
                let depth=extent(b,other,normal)+d.inertia.w+abs(dot(u1,n))-dot(c1,n);
                // Once the projected point is beyond a corner or a rounded
                // end, treating the contact as an infinite plane would pull a
                // strand along with a passing hand instead of letting it slide.
                let slid=sweepGap(c1+n*depth,u1,other);
                if dot(slid,slid)>(radius+1e-4)*(radius+1e-4) {
                    // Keep an oblique hit through the core of a rounded limb.
                    // Its projected endpoint can also be outside the surface.
                    if box {break;}
                    let mid=min(1.,t+radius/closing);
                    let axisGap=sweepGap(c0+mid*dv,u0+mid*du,other);
                    if dot(axisGap,axisGap)>.25*radius*radius {break;}
                }
                if depth>0. {
                    a.p+=normal*depth;
                    var h=Hit();
                    h.n=normal;
                    h.id=j;
                    remember(h,hits);
                }
                break;
            }
            t+=gap/closing;
            if t>1. {break;}
        }
    }
    return a;
}

// Pull the next joint toward the corrected root, accounting for the
// link's mass and angular inertia. This does not affect the next impulse.
fn trackRoot(p:Pose,d:Rigid)->Pose {
    let i=d.parent.x;
    let pivot=d.position.xyz-d.offset.xyz;
    let up=boundPoint(world[i],rig[bases.x+i],pivot);
    let r=rotate(mul(p.q,inv(d.bind)),-d.offset.xyz);
    let delta=up-p.p-r;
    let len=length(delta);
    if len<=1e-6 {return p;}
    let n=delta/len;
    let response=arm(p,moment(d),r,n);
    let pull=min(.5*len,.125*d.shape.y);
    return shift(p,n,response.xyz,pull/max(1e-8,response.w),.2);
}

// A later contact can move a strand back into a posed body. Recheck
// all allowed animated colliders, including those missed in the first sweep.
fn separateStrand(p:Pose,d:Rigid,skin:bool)->Pose {
    let outer=select(d.inertia.w,max(d.inertia.w,d.offset.w),skin);
    var a=p;
    var last=vec3f(0.);
    var lastArm=vec3f(0.);
    // Acute wrist/torso pinches may take several passes. Ordinary
    // contacts exit after the first unchanged pass.
    for(var cycle=0u;cycle<24u;cycle++) {
        var changed=false;
        for(var index=0u;index<bodies;index++) {
            let j=rig[bases.x+index].ids.w;
            if j>=bodies {break;}
            if !canCollide(d,j) {continue;}
            let b=world[j];
            let db=rig[bases.x+j];
            // Reserve the skin margin once against rounded limbs. The
            // anchor stays attached, and a tight gap can spend that margin
            // on the following passes to separate the actual colliders.
            let widening=select(outer-d.inertia.w,0.,j==d.parent.z || db.ids.y==1u || cycle>0u);
            let bound=d.shape.w+db.shape.w+widening;
            let r=a.p-b.p;
            if dot(r,r)>bound*bound {continue;}
            var hit=Hit();
            if db.ids.y==1u {
                // Against a box use the actual closest point, not the point
                // on the strand nearest to the centre of the box.
                let point=capsuleBox(a,d,b,db);
                hit.depth=length(point.xyz);
                if hit.depth>.0001 {hit.n=point.xyz/hit.depth;}
                hit.ra=segment(a,d)*point.w;
            } else {
                let u=segment(a,d);
                let v=segment(b,db);
                let xy=closest(r,u,v);
                let delta=r+u*xy.x-v*xy.y;
                let dist=length(delta);
                hit.depth=d.inertia.w+db.inertia.w+widening-dist;
                if dist>1e-6 {hit.n=delta/dist;}
                else if dot(r,r)>1e-12 {hit.n=normalize(r);}
                else {hit.n=vec3f(0.,1.,0.);}
                hit.ra=u*xy.x-hit.n*d.inertia.w;
            }
            if hit.depth<=.0001 {continue;}
            let lever=hit.ra;
            if dot(last,hit.n)<0. {
                let ai=moment(d);
                let response=arm(a,ai,lever,hit.n);
                // Remove the part of this impulse that pushes the preceding
                // contact back into its collider. Keep both angular levers.
                let first=arm(a,ai,lastArm,last);
                let crossMass=a.mass*dot(last,hit.n)+dot(response.xyz,cross(lastArm,last));
                let share=max(0.,-crossMass/max(1e-8,first.w));
                let effective=max(.1*response.w,response.w+share*crossMass);
                a=shift(a,hit.n+share*last,response.xyz+share*first.xyz,hit.depth/max(1e-8,effective),.25);
            }else if widening>0. {
                // At the thicker end of a strand, allow rotation instead of
                // translating both joints by the entire skin margin.
                let response=arm(a,moment(d),lever,hit.n);
                a=shift(a,hit.n,response.xyz,hit.depth/max(1e-8,response.w),.2);
            }else{
                a.p+=hit.n*hit.depth;
            }
            lastArm=lever;
            last=hit.n;
            changed=true;
        }
        if flags.x!=0u {a.p.y=max(a.p.y,extent(a,d,unit(1u)));}
        if !changed {break;}
    }
    return a;
}
fn solveContacts(p:Pose,d:Rigid,hits:ptr<function,Contacts>)->Pose {
    var a=p;
    for(var k=0u;k<bodies;k++) {
        let j=incoming[k].order;
        if incoming[j].left>a.p.x+d.shape.w {break;}
        if !canCollide(d,j) {continue;}
        let b=world[j];
        let offset=a.p-b.p;
        let bound=d.shape.w+rig[bases.x+j].shape.w;
        if dot(offset,offset)>bound*bound {continue;}
        let db=rig[bases.x+j];
        let h=contact(a,d,b,db,j);
        if h.depth<=1e-7 {continue;}
        remember(h,hits);
        let ta=arm(a,moment(d),h.ra,h.n);
        let tb=arm(b,moment(db),h.rb,h.n);
        a=shift(a,h.n,ta.xyz,h.depth/max(1e-8,ta.w+tb.w),.5);
    }
    if flags.x!=0u {a.p.y=max(a.p.y,extent(a,d,unit(1u)));}
    return a;
}

// Apply one impulse per source frame even at 60 or 120 simulation ticks/s.
fn applyImpulse(p:Pose,d:Rigid,speed:Speed,idx:u32)->Speed {
    let v=impulses[bases.w+idx];
    if v.linear.w==0. {return speed;}
    var s=speed;
    if v.torque.w!=0. {s=Speed();}
    let linear=v.linear.xyz+rotate(p.q,v.localLinear.xyz);
    let torque=v.torque.xyz+rotate(p.q,v.localTorque.xyz);
    let velocity=s.v+linear*p.mass;
    let omega=s.w+torque*(p.mass/max(.0001,.4*d.shape.w*d.shape.w));
    if dot(velocity,velocity)<3.4028234e38 {s.v=cap(velocity,150.);}
    if dot(omega,omega)<3.4028234e38 {s.w=cap(omega,36.);}
    return s;
}

@compute @workgroup_size(256)
fn solve(@builtin(local_invocation_index) id:u32,@builtin(workgroup_id) group:vec3u) {
    let info=clocks[group.x];
    bases=info.offsets;
    flags=info.flags;
    bodies=info.counts.x;
    let n=info.counts.x;
    let i=min(id,n-1u);
    let d=rig[bases.x+i];
    let keyed=sourcePose(d);
    let dt=info.dt;
    let hz=f32(info.period*30u);
    let steps=info.counts.z;
    let stages=info.flags.w&0xffffu;
    let motionStages=select(0u,info.flags.w>>16u,info.flags.y==0u);
    let moving=id<n && d.position.w>0.;
    let retention=select(select(d.material.xy,d.rates.xy,info.period==1u),d.rates.zw,info.period==4u);
    let cache=history[bases.x+i];
    var state=State(cache.body,Speed(cache.v,cache.w));
    var residual=select(vec3f(unpack2x16float(cache.xy),cache.z),vec3f(0.),info.counts.w!=0u);
    if info.counts.w!=0u {state=State(keyed,Speed());}
    if id<n {world[id]=state.body;}
    workgroupBarrier();
    for(var step=0u;step<steps;step++) {
        let prev=state.body;
        var p=prev;
        var s=state.speed;
        if moving {
            if info.impulseFrames>0u && step>=info.firstImpulse {
                let offset=step-info.firstImpulse;
                if offset%info.period==0u {
                    s=applyImpulse(p,d,s,(offset/info.period)*n+id);
                }
            }
            s.v=(s.v+clocks[group.x].forces[step].xyz*dt)*retention.x;
            s.w*=retention.y;
            if motionStages==0u {
                p.p+=s.v*dt;
                p.q=turn(p.q,s.w*dt);
            }
        } else if id<n {
            p=mixPose(prev,keyed,1./f32(steps-step));
            s=Speed((p.p-prev.p)*hz,spin(mul(p.q,inv(prev.q)))*hz);
        }
        if id<n {world[id]=p;incoming[id]=Entry(s.v,0.,s.w,0u);}
        workgroupBarrier();
        if motionStages>0u {
            // The same invocation owns a joint's multiplier on every pass.
            // Only velocities cross invocation boundaries between batches.
            for(var iter=0u;iter<10u;iter++) {
                for(var k=0u;k<motionStages;k++) {
                    let span=limits[bases.y+k].ids.zw;
                    if id<span.y {jointMotion(span.x+id,dt,iter==0u);}
                    workgroupBarrier();
                }
            }
            if moving {
                s=Speed(incoming[id].v,incoming[id].w);
                p.p+=s.v*dt;
                p.q=turn(p.q,s.w*dt);
                world[id]=p;
            }
            workgroupBarrier();
        }
        var hits=Contacts();
        var projected=vec3f(0.);
        var undo=vec4f(0.,0.,0.,1.);
        let passes=select(5u,8u,info.flags.y!=0u);
        for(var iteration=0u;iteration<passes;iteration++) {
            for(var k=0u;k<stages;k++) {
                let stage=select(k,stages-k-1u,(iteration&1u)!=0u);
                let span=limits[bases.y+stage].ids.zw;
                if id<span.y {joint(span.x+id,dt*dt,iteration==0u);}
                workgroupBarrier();
            }
            sortBodies(id,n);
            if moving {
                p=world[id];
                if iteration==0u && d.ids.y!=1u {p=sweepStrand(prev,p,d,dt,&hits);}
                if d.root.w>0. && (iteration==0u || iteration+1u==passes) {
                    let skin=protectRoot(p,d,true);
                    if iteration+1u==passes {
                        // Keep the correction in position space only. A
                        // compressed strip must not launch the entire chain.
                        projected=skin.p-p.p;
                        undo=mul(p.q,inv(skin.q));
                    }
                    p=skin;
                }
                p=solveContacts(p,d,&hits);
            }
            workgroupBarrier();
            if moving {world[id]=p;}
            workgroupBarrier();
        }
        if moving {
            let entry=s;
            s.v=cap((p.p-prev.p-projected)*hz,150.);
            s.w=cap(spin(mul(mul(undo,p.q),inv(prev.q)))*hz,36.);
            if info.flags.x!=0u && p.p.y<=extent(p,d,unit(1u))+1e-6 {
                let grip=clamp(1.-d.material.z*24.*dt,0.,1.);
                s.v=vec3f(s.v.x*grip,max(0.,-entry.v.y*clamp(d.material.w,0.,1.)),s.v.z*grip);
            }
        }
        // All bodies see the same post-projection velocities during impulse response.
        if id<n {history[bases.x+id].v=s.v;history[bases.x+id].w=s.w;}
        storageBarrier();
        if moving {
            for(var k=0u;k<hits.count;k++) {
                s=restitution(p,d,finalHit(p,d,hits.entries[k]),s,Speed(incoming[id].v,incoming[id].w));
            }
            // Discard a corrupt result locally instead of poisoning later ticks.
            if !all(abs(p.p)<vec3f(1e15)) || !(dot(p.q,p.q)>.5) {
                p=keyed;
                s=Speed();
            }
        }
        state=State(p,s);
        storageBarrier();
        workgroupBarrier();
    }
    // Preserve the authored pose at tick zero. The residual correction is
    // evaluated equally for a paused redraw and a bake, before pinning any
    // children, without feeding it back into the next tick's joint impulses.
    let tick=info.flags.z;
    // Evaluate corrected roots before their immediate children.
    var visible=state.body;
    let linked=d.ids.z==1u && d.parent.x<n;
    for(var phase=0u;phase<2u;phase++){
        if moving && d.ids.y==2u && tick>0u && linked==(phase==1u) {
            if linked {visible=trackRoot(visible,d);}
            if d.root.w>0. && d.parent.y>0u {visible=alignRoot(visible,d);}
            let last=select(0u,3u,d.root.w>0.);
            for(var correction=0u;correction<=last;correction++){
                if correction>0u {
                    let adjusted=protectRoot(visible,d,false);
                    if all(abs(adjusted.p-visible.p)<vec3f(1e-6)) {break;}
                    visible=adjusted;
                }
                visible=separateStrand(visible,d,correction==0u);
            }
            let correct=d.root.w>0. && d.parent.y>0u;
            if d.support[0].w>0. {
                visible=fitRim(visible,d,i);
            }
            if correct {
                // Preserve the keyframed motion and actual inertia. Only
                // smooth the offset added while fitting the skin to a limb.
                // Keep the weighted ring on its contact plane without
                // rotating the long end of a link by more than its width.
                let bend=spin(mul(visible.q,inv(state.body.q)));
                let limit=angle(d.offset.w,.5*d.shape.y);
                if dot(bend,bend)>limit*limit {
                    let ring=boundPoint(visible,d,d.root.xyz);
                    visible.q=turn(state.body.q,cap(bend,limit));
                    visible.p+=ring-boundPoint(visible,d,d.root.xyz);
                }
                let pivot=d.position.xyz-d.offset.xyz;
                let physical=boundPoint(state.body,d,pivot);
                let applied=boundPoint(visible,d,pivot)-physical;
                let parent=mul(world[d.parent.z].q,inv(rig[bases.x+d.parent.z].bind));
                if steps>0u {
                    // Half-life of one animation frame, independent of the solver rate.
                    let decay=exp2(-f32(steps)/f32(info.period));
                    let current=rotate(inv(parent),applied);
                    residual=current+cap((residual-current)*decay,.5*d.offset.w);
                    // Use the stored precision immediately, so redrawing the
                    // same tick cannot introduce an extra quantization step.
                    let xy=clamp(residual.xy,vec2f(-65504.),vec2f(65504.));
                    residual=vec3f(unpack2x16float(pack2x16float(xy)),residual.z);
                }
                visible.p+=rotate(parent,residual)-applied;
                // Recheck the blended ring and the actual collision capsule.
                visible=protectRoot(visible,d,false);
            }
            if d.support[0].w>0. || correct {
                visible=separateStrand(visible,d,false);
            }
        }
        workgroupBarrier();
        if id<n {world[id]=visible;}
        workgroupBarrier();
    }
    // Pin once per evaluated animation frame, not once per solver tick.
    for(var level=0u;level<info.counts.y;level++) {
        if moving && d.ids.z==2u && d.parent.y==level {
            world[id]=pin(state.body,d);
        }
        workgroupBarrier();
    }
    storageBarrier();
    if id<n {
        let pose=world[id];
        if d.ids.z==2u && tick%info.period==0u {state.body=pose;}
        history[bases.x+id]=History(state.body,state.speed.v,pack2x16float(residual.xy),state.speed.w,residual.z);
        if d.ids.z!=0u {
            let q=normalize(mul(pose.q,inv(d.bind)));
            let tr=pose.p-rotate(q,d.position.xyz);
            let x=rotate(q,unit(0u));
            let y=rotate(q,unit(1u));
            let z=rotate(q,unit(2u));
            basis[bases.z+d.ids.x]=Bone(vec4f(x,tr.x),vec4f(y,tr.y),
                vec4f(z,tr.z),q,vec4f(pose.p-rotate(q,d.offset.xyz),1.));
        }
    }
}
