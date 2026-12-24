//! A frame-local render graph. Targets are owned by Renderer. A fresh graph
//! for each acquired surface keeps cached resources from crossing pose updates.
//! Each view consumes the pose; screen and final color consume the same shadows.
//! Only identical light-space projections can share a depth attachment.
use super::*;

#[derive(Default,Copy,Clone,Serialize)]
pub(crate) struct Counts {
    pub frames:u64,
    pub pose_updates:u64,
    pub deformed_models:u64,
    pub ray_passes:u64,
    pub dxr_passes:u64,
    pub rays:u64,
    pub ground_passes:u64,
    pub cpu_ground_bounds:u64,
    pub gpu_ground_bounds:u64,
    pub shadow_passes:u64,
    pub shadow_reuse:u64,
    pub feed_passes:u64,
    pub views:u64,
    pub resolves:u64,
    pub composites:u64,
}

#[derive(Clone,Copy,PartialEq)]
struct ShadowInput {
    projection:[[f32;4];4],
    direction:[f32;3],
    size:u32,
    distant:bool,
}

#[derive(Default)]
pub(super) struct Graph{
    depth:Option<ShadowInput>,
    contact:Option<[f32;3]>,
}

pub(super) struct Request<'a>{
    pub frame:&'a Frame,
    pub maps:&'a ShadowMaps,
    pub contact:bool,
    pub feed:bool,
    pub reflect_feed:bool,
    pub reduce:bool,
    pub rebuild_pose:bool,
    pub compute:usize,
    pub trace:u64,
    pub hardware:bool,
}

#[derive(Clone,Copy)]
pub(super) enum Node {
    Deform,
    Occlusion,
    Hardware,
    Contact,
    Depth,
    Inner,
    Feed,
    View,
    Resolve,
}

impl Graph {
    pub(super) fn invalidate_visibility(&mut self){
        self.depth=None;
        self.contact=None;
    }

    pub(super) fn compile(&mut self,need:Request<'_>,stats:&mut Counts)->impl Iterator<Item=Node>+use<>{
        if need.rebuild_pose {
            stats.pose_updates+=1;
            self.invalidate_visibility();
        }
        let light=need.frame.light_ray;
        let direction=[light[0],light[1],light[2]];
        let contact=need.contact && self.contact!=Some(direction);
        if contact {
            stats.ground_passes+=1;
            self.contact=Some(direction);
        }
        let key=ShadowInput{
            projection:need.frame.world_to_shadow,direction,
            size:need.maps.size,distant:need.maps.distant,
        };
        let has_depth=need.frame.shadow_params[0]!=0.;
        let depth=has_depth && self.depth!=Some(key);
        if depth{
            stats.shadow_passes+=1+key.distant as u64;
            self.depth=Some(key);
        }else if has_depth{
            stats.shadow_reuse+=1+key.distant as u64;
        }
        stats.deformed_models+=need.compute as u64;
        stats.ray_passes+=(need.trace>0) as u64;
        stats.rays+=need.trace;
        stats.dxr_passes+=need.hardware as u64;
        stats.feed_passes+=2*need.feed as u64;
        stats.views+=1;
        stats.resolves+=need.reduce as u64;
        [
            (need.compute>0).then_some(Node::Deform),
            (need.trace>0).then_some(Node::Occlusion),

            contact.then_some(Node::Contact),
            depth.then_some(Node::Depth),
            // Only the inner screen is needed to trace reflections. Use the
            // result for the visible screen too, without a recursive trace.
            (need.feed && need.reflect_feed).then_some(Node::Inner),
            need.hardware.then_some(Node::Hardware),
            (need.feed && !need.reflect_feed).then_some(Node::Inner),
            need.feed.then_some(Node::Feed),
            Some(Node::View),
            need.reduce.then_some(Node::Resolve),
        ].into_iter().flatten()
    }
}
