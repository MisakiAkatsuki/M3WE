//! Optional local links for missing diffuse, sphere and toon maps.
//! The asset directory has priority. The project only records links the
//! editor accepted, never guessed paths or texture bytes.
use super::{Material, Model, shared_toon_index};
use std::{collections::{BTreeMap,BTreeSet},path::{Component,Path,PathBuf},sync::Arc};

pub(crate) type Links = BTreeMap<String,PathBuf>;
#[derive(Default, Debug, Clone)]
pub(crate) struct Missing {
    files: [Option<Arc<str>>;3],
    mode: u8,
}
pub(crate) fn relative(s:&str)->Option<String>{
    let value=s.trim().replace('\\',"/");
    if value.is_empty() || value.len()>2048 || value.contains([':', '\0']) { return None; }
    let mut out=PathBuf::new();
    for c in Path::new(&value).components(){
        match c {
            Component::Normal(n) if !n.to_string_lossy().ends_with(['.', ' '])=>out.push(n),
            Component::CurDir=>continue,
            _=>return None,
        }
    }
    let ext=out.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(ext.as_str(),"bmp"|"tga"|"gif"|"png"|"spa"|"sph"|"jpg"|"jpeg"|"tif"|"tiff"|"exr"){return None}
    Some(out.to_str()?.to_owned())
}

impl Material {
    /// MMD samples white when a model-specific ramp cannot be loaded.
    /// Keep the filename for relinking, and leave numbered shared ramps
    /// to the user's shared-toon setting.
    pub(crate) fn white_toon_fallback(&self) -> bool {
        self.neutral_toon || (self.shared_toon == u8::MAX
            && (self.toon.is_some() || self.unresolved.as_ref().is_some_and(|m| m.files[2].is_some())))
    }

    pub(super) fn missing(&mut self,slot:usize,name:&str,mode:u8){
        let Some(name)=relative(name) else{return};
        let list=Arc::make_mut(self.unresolved.get_or_insert_with(Default::default));
        list.files[slot]=Some(name.into());
        if slot==1 { list.mode=mode; }
    }
    fn unlinked(&self,slot:usize)->bool{
        match slot {0=>self.texture.is_none(),1=>self.sphere.is_none(),_=>self.toon.is_none()}
    }
}

impl Model {
    fn absent(&self,include_default:bool)->BTreeSet<&str>{
        let mut names=BTreeSet::new();
        for mat in &self.materials{
            if let Some(missing)=mat.unresolved.as_ref(){
                for (i,file) in missing.files.iter().enumerate(){
                    if let Some(name)=file.as_deref() && mat.unlinked(i)
                        && (include_default||i!=2||shared_toon_index(name).is_none()){
                        names.insert(name);
                    }
                }
            }
        }
        names
    }
    pub(crate) fn missing_images(&self)->Vec<String>{
        self.absent(false).into_iter().map(String::from).collect()
    }
    // Only offer a path already used in this scene. An ambiguous match is
    // never selected silently. Do not probe filenames from a new model
    // against the old model's directory.
    pub(crate) fn previous_images(&self,old:&Model)->Links{
        let mut sources:BTreeMap<String,BTreeSet<&PathBuf>>=BTreeMap::new();
        for m in &old.materials{
            for path in [&m.texture,&m.sphere,&m.toon].into_iter().flatten(){
                if let Some(f)=path.file_name().and_then(|f|f.to_str()){
                    sources.entry(f.to_ascii_lowercase()).or_default().insert(path);
                }
            }
        }
        let mut entries=Links::new();
        for name in self.absent(true){
            let Some(f)=Path::new(name).file_name().and_then(|s|s.to_str()) else{continue};
            let Some(files)=sources.get(&f.to_ascii_lowercase()) else{continue};
            let mut matches=files.iter().filter(|p|matches_name(p,name));
            if let Some(path)=matches.next() && matches.next().is_none() {
                entries.insert(name.to_owned(),(**path).clone());
            }
        }
        entries
    }
    pub(crate) fn link_images(&mut self,choices:&Links) {
        if choices.is_empty(){return}
        let mut checked=Links::new();
        for name in self.absent(true){
            let Some(path)=choices.get(name) else{continue};
            if !path.is_absolute()||!matches_name(path,name){continue}

            if let Ok(path)=crate::project::local(path,false){
                checked.insert(name.to_owned(),path);
            }
        }
        for m in &mut self.materials{
            if let Some(ref missing)=m.unresolved{
                for (slot,name) in missing.files.iter().enumerate(){
                    let Some(path)=name.as_deref().and_then(|n|checked.get(n)) else{continue};
                    if !m.unlinked(slot){continue}
                    match slot {
                        0=>m.texture=Some(path.clone()),
                        1=>{m.sphere=Some(path.clone());m.sphere_mode=missing.mode;},
                        _=>m.toon=Some(path.clone()),
                    }
                }
            }
        }
        self.texture_links.extend(checked);
    }
}

fn matches_name(actual:&Path,name:&str)->bool{
    let mut parts=actual.components().rev();
    Path::new(name).components().rev().all(|part|
        parts.next().is_some_and(|a|a.as_os_str().eq_ignore_ascii_case(part.as_os_str())))
}
