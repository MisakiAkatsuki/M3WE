//! View guides and non-destructive stage adjustments. Gate overlays are
//! confined to the editor and are never part of an exported frame.
use super::*;
use crate::{
    edit::Document,
    export::{Job, MatteMode},
};
use anyhow::{Result, ensure};

#[derive(Default, Debug, Copy, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all="camelCase")]
pub enum Margin {
    Fit,
    Narrow,
    #[default]
    Standard,
    Wide,
}

impl Margin {
    pub(crate) fn scale(self) -> f32 {
        match self {
            Self::Fit => 1.,
            Self::Narrow => 0.92,
            Self::Standard => 0.84,
            Self::Wide => 0.68,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    AudioOffset(i32),
    Thirds,
    CenterGuide,
    SafeGuide,
    Margin(Margin),
    SceneSize(u32, u32),
    SwapSize,
    UseOutputSize,
    Backdrop([u8; 3]),
    ClearColor,
    Center(bool),
    Reset(bool),
    AllMattes(MatteMode),
    GroundToggle,
    GroundPreview,
    GroundApply,
    GroundCancel,
    Translucent,
    GroundReset,
    ReloadTextures,
    FrameSelected,
    FrameAll,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Ground {
    enabled: bool,
    brightness: f32,
    opacity: f32,
    translucent: f32,
}

impl Ground {
    fn write(self, style: &mut crate::render::Style) {
        style.ground = self.enabled;
        style.ground_brightness = self.brightness;
        style.ground_opacity = self.opacity;
        style.ground_translucency = self.translucent;
    }
    pub(crate) fn read(s: &crate::render::Style) -> Self {
        Self {
            enabled: s.ground,
            brightness: s.ground_brightness,
            opacity: s.ground_opacity,
            translucent: s.ground_translucency,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Placement {
    x: i32,
    y: i32,
    scale: f32,
    opacity: f32,
    cover: bool,
    flip: bool,
}

impl Placement {
    fn put(self, j: &mut Job, still: bool) {
        let Self {
            x,
            y,
            scale,
            opacity,
            cover,
            flip,
        } = self;
        if still {
            if let Some(l) = j.still_plate.as_mut() {
                (l.x, l.y, l.scale, l.opacity, l.cover, l.flip) =
                    (x, y, scale, opacity, cover, flip);
            }
        } else {
            (
                j.plate_x,
                j.plate_y,
                j.plate_scale,
                j.plate_opacity,
                j.plate_cover,
                j.plate_flip,
            ) = (x, y, scale, opacity, cover, flip);
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Layers {
    base: [u32; 2],
    enabled: bool,
    main: Option<crate::export::PlateLayer>,
    image: Option<crate::export::PlateLayer>,
    image_first: bool,
    offset: i32,
}

pub(crate) struct BackdropRequest {
    path: PathBuf,
    still: bool,
    dimensions: [u32; 2],
    frame: u32,
    before: Layers,
}

pub(crate) struct ReadyBackdrop {
    before: Layers,
    after: Layers,
    loaded: crate::export::Plate,
}

impl BackdropRequest {
    pub(crate) fn new(doc:&Document,path:PathBuf,still:bool)->Self{
        Self{path,still,dimensions:[doc.scene.width,doc.scene.height],frame:doc.frame,before:Layers::read(&doc.output)}
    }
    pub(crate) fn read(self) -> Result<ReadyBackdrop> {
        use crate::export::Plate;
        let path = crate::project::local(&self.path, false)?;
        let video = Plate::is_movie(&path);
        ensure!(
            !self.still || !video,
            "背景に重ねる画像には静止画を選択してください"
        );
        let mut after = self.before.clone();
        if after.base.contains(&0) {
            after.base = self.dimensions;
        }
        let was_video = after
            .main
            .as_ref()
            .is_some_and(|m| Plate::is_movie(&m.path));
        let secondary = self.still || (!video && was_video);
        let replacing = if secondary { after.image.is_some() } else {
            after.main.is_some() && video == was_video
        };
        // Preserve both layer visibility and the master switch on a relink.
        if !replacing {
            after.enabled = true;
        }
        if video && !was_video && after.image.is_none() {
            after.image = after.main.take();
        }
        let loaded = Plate::checked_replacement(
            &path,
            secondary,
            f64::from(self.frame) - f64::from(after.offset),
        )?;
        let slot = if secondary {
            &mut after.image
        } else {
            &mut after.main
        };
        slot.get_or_insert_with(Default::default).path = path;
        Ok(ReadyBackdrop {
            before: self.before,
            after,
            loaded,
        })
    }
}

impl Layers {
    fn read(j: &Job) -> Self {
        let main = j.plate.as_ref().map(|p| crate::export::PlateLayer {
            path: p.clone(),
            visible: j.plate_visible,
            x: j.plate_x,
            y: j.plate_y,
            scale: j.plate_scale,
            opacity: j.plate_opacity,
            cover: j.plate_cover,
            flip: j.plate_flip,
        });
        Self {
            base: j.plate_base,
            enabled: j.use_plate,
            main,
            image: j.still_plate.clone(),
            image_first: j.still_on_top,
            offset: j.plate_offset,
        }
    }
    fn write(&self, j: &mut Job) {
        let m = self.main.clone().unwrap_or_default();
        j.plate = self.main.as_ref().map(|v| v.path.clone());
        j.plate_visible = m.visible;
        j.plate_x = m.x;
        j.plate_y = m.y;
        j.plate_cover = m.cover;
        j.plate_flip = m.flip;
        j.plate_scale = m.scale;
        j.plate_opacity = m.opacity;
        j.use_plate = self.enabled;
        j.plate_base = self.base;
        j.still_plate = self.image.clone();
        j.still_on_top = self.image_first;
        j.plate_offset = self.offset;
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Value {
    Group(Vec<Value>),
    Playback(bool),
    Toon { folder: Option<PathBuf>, auto: bool },
    Composite(std::sync::Arc<crate::compositing::Stack>),
    #[cfg(feature="mme-runtime")]
    SceneFx(Option<std::sync::Arc<crate::export::SceneFx>>),
    Look(crate::render::Look),
    Dxr(crate::render::DxrStyle),
    ShadowMode(crate::render::Shadows),
    HighResolution(bool),
    Edges(bool),
    Screen(i32),
    AudioOffset(i32),
    Audio(Option<std::path::PathBuf>, i32),
    Placement(bool, Placement),
    Color([u8; 3], bool),
    Size([u32; 4]),
    Mattes(Vec<(usize, MatteMode)>,crate::export::ShadowOutput,crate::export::MapOutput),
    Layers(Box<Layers>),
    WorkBackground(Box<crate::camera_follow::WorkBackground>),
    Ground(Ground),
}

impl Value {
    fn toon(job: &Job) -> Self {
        Self::Toon { folder: job.toon_folder().clone(), auto: job.auto_toon() }
    }
    fn put(&self, d: &mut Document) {
        match self {
            Self::Group(values) => {for value in values {value.put(d);}},
            Self::Playback(playback) => d.follow.playback=*playback,
            Self::Toon { folder, auto } => {
                d.output.shared_toon = if *auto { None } else { folder.clone() };
                d.output.detected_toon = if *auto { folder.clone() } else { None };
                d.output.disable_auto_toon = !auto && folder.is_none();
            }
            Self::Composite(stack) => d.output.compositing = stack.clone(),
            #[cfg(feature="mme-runtime")]
            Self::SceneFx(effect) => d.output.scene_fx.clone_from(effect),
            Self::Look(look) => d.output.style.look = *look,
            Self::Dxr(style) => d.output.style.dxr = *style,
            Self::ShadowMode(mode) => d.output.style.shadows = *mode,
            Self::HighResolution(high) => d.output.style.high_resolution_shadows = *high,
            Self::Edges(edges) => d.output.style.edges = *edges,
            Self::Screen(mode) => d.output.style.screen_mode = *mode,
            Self::AudioOffset(offset) => d.output.offset = *offset,
            Self::Audio(path, offset) => {
                d.output.audio.clone_from(path);
                d.output.offset = *offset;
            }
            Self::Placement(still, p) => p.put(&mut d.output, *still),
            Self::Color(color, enabled) => {
                d.output.background = *color;
                d.output.use_plate = *enabled;
            }
            Self::Size([w, h, x, y]) => {
                d.scene.width = *w;
                d.scene.height = *h;
                d.output.width = *x;
                d.output.height = *y;
            }
            Self::Mattes(items,shadows,maps) => {
                d.output.mattes.clone_from(items);
                d.output.shadow_mattes.clone_from(shadows);
                d.output.maps.clone_from(maps);
            }
            Self::Layers(layers) => layers.write(&mut d.output),
            Self::WorkBackground(background) => d.output_state.work_background.clone_from(background),
            Self::Ground(v) => v.write(&mut d.output.style),
        }
    }
}

// The dialog owns one transaction. Do not merge edits after the fact: doing
// so would truncate redo history and could evict older entries on every drag.
struct Original {
    job: Job,
    work: crate::camera_follow::WorkBackground,
    playback: bool,
}

impl Original {
    fn changes(&self,d:&Document) -> Option<OutputChange> {
        let mut from=vec![];
        let mut to=vec![];
        let mut diff=|a:Value,b:Value|if a!=b {from.push(a);to.push(b);};
        let (a,b)=(&self.job,&d.output);
        diff(Value::WorkBackground(Box::new(self.work.clone())),
             Value::WorkBackground(Box::new(d.output_state.work_background.clone())));
        diff(Value::Playback(self.playback),Value::Playback(d.follow.playback));
        diff(Value::Color(a.background,a.use_plate),Value::Color(b.background,b.use_plate));
        diff(Value::Layers(Box::new(Layers::read(a))),Value::Layers(Box::new(Layers::read(b))));
        diff(Value::Screen(a.style.screen_mode),Value::Screen(b.style.screen_mode));
        diff(Value::Look(a.style.look),Value::Look(b.style.look));
        diff(Value::ShadowMode(a.style.shadows),Value::ShadowMode(b.style.shadows));
        diff(Value::Dxr(a.style.dxr),Value::Dxr(b.style.dxr));
        diff(Value::HighResolution(a.style.high_resolution_shadows),Value::HighResolution(b.style.high_resolution_shadows));
        diff(Value::Edges(a.style.edges),Value::Edges(b.style.edges));
        diff(Value::toon(a),Value::toon(b));
        diff(Value::Ground(Ground::read(&a.style)),Value::Ground(Ground::read(&b.style)));
        (!from.is_empty()).then(||OutputChange {from:Value::Group(from),to:Value::Group(to)})
    }
}

impl Document {
    pub(crate) fn begin_settings(&mut self) {
        self.output_state.original=Some(Box::new(Original{
            job:self.output.clone(), work:self.output_state.work_background.clone(), playback:self.follow.playback,
        }));
    }
    pub(crate) fn committed_output(&self) -> &Job {
        self.output_state.original.as_deref().map_or(&self.output,|s|&s.job)
    }
    pub(crate) fn committed_background(&self) -> &crate::camera_follow::WorkBackground {
        self.output_state.original.as_deref().map_or(&self.output_state.work_background,|s|&s.work)
    }
    pub(crate) fn committed_playback(&self) -> bool {
        self.output_state.original.as_deref().map_or(self.follow.playback,|s|s.playback)
    }
    // Called in pairs around a single synchronous draw, never across messages.
    pub(crate) fn swap_settings_preview(&mut self) {
        if let Some(saved)=self.output_state.original.as_deref_mut(){
            std::mem::swap(&mut self.output,&mut saved.job);
            std::mem::swap(&mut self.output_state.work_background,&mut saved.work);
            std::mem::swap(&mut self.follow.playback,&mut saved.playback);
        }
    }
    pub(crate) fn finish_settings(&mut self,apply:bool) {
        if let Some(saved)=self.output_state.original.take()
            && let Some(change)=saved.changes(self) {
            if apply {self.commit_output_setting(change);}
            else {change.apply(self,false);}
        }
    }
    pub(crate) fn set_shared_toon(&mut self,folder:Option<PathBuf>,auto:bool){
        self.change_output(Value::toon(&self.output), Value::Toon { folder, auto });
    }
}

pub struct State {
    original: Option<Box<Original>>,
    pub(crate) work_background: crate::camera_follow::WorkBackground,
    // Keep the user's overscan amount when temporarily fitting the frame.
    margin: Margin,
    fit_frame: bool,
    pub(crate) thirds: bool,
    pub(crate) center: bool,
    pub(crate) safe: bool,
    // View-only overrides are never part of project data, export jobs or clipboard images.
    ground_preview: Option<Ground>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            original: None,
            work_background: Default::default(),
            margin: Margin::Standard,
            fit_frame: true,
            thirds: false,
            center: false,
            safe: false,
            ground_preview: None,
        }
    }
}

pub(crate) struct OutputChange {
    from: Value,
    to: Value,
}

impl OutputChange {
    pub(crate) fn apply(&self, d: &mut Document, redo: bool) {
        if redo { &self.to } else { &self.from }.put(d);
    }
}

impl Document {
    pub(crate) fn accept_background(&mut self,ready:ReadyBackdrop,previous:Option<&mut crate::export::Plate>)->Result<()>{
        let ReadyBackdrop{before,after,mut loaded}=ready;
        ensure!(before==Layers::read(&self.output),"読み込み中に背景が変更されたため、現在の設定を残しました");
        if let Some(previous)=previous {
            loaded.reuse_other_layer(previous,after.main.as_ref(),after.image.as_ref());
            *previous=loaded;
        }
        self.change_output(Value::Layers(Box::new(before)),Value::Layers(Box::new(after)));
        Ok(())
    }
    pub(crate) fn set_background_color(&mut self,rgb:[u8;3]){
        self.change_output(Value::Color(self.output.background,self.output.use_plate),Value::Color(rgb,true));
    }
    pub(crate) fn edit_work_background(&mut self, edit: impl FnOnce(&mut crate::camera_follow::WorkBackground)) {
        let before = self.output_state.work_background.clone();
        let mut after = before.clone();
        edit(&mut after);
        self.change_output(Value::WorkBackground(Box::new(before)), Value::WorkBackground(Box::new(after)));
    }
    #[cfg(feature="mme-runtime")]
    pub(crate) fn set_scene_fx(&mut self, next: Option<std::sync::Arc<crate::export::SceneFx>>) {
        self.change_output(Value::SceneFx(self.output.scene_fx.clone()), Value::SceneFx(next));
    }
    pub(crate) fn set_compositing(&mut self, stack: std::sync::Arc<crate::compositing::Stack>) {
        self.change_output(Value::Composite(self.output.compositing.clone()), Value::Composite(stack));
    }
    fn change_output(&mut self, from: Value, to: Value) {
        if from == to {
            return;
        }
        to.put(self);
        if self.output_state.original.is_some() && matches!(to,Value::WorkBackground(..)|Value::Layers(..)
            |Value::Screen(..)|Value::Color(..)|Value::Look(..)|Value::Dxr(..)|Value::Toon{..}
            |Value::HighResolution(..)|Value::Edges(..)|Value::Ground(..)|Value::ShadowMode(..)){return;}
        self.commit_output_setting(OutputChange { from, to });
    }
    pub(crate) fn set_look(&mut self, look: crate::render::Look) {
        self.change_output(Value::Look(self.output.style.look), Value::Look(look));
    }
    pub(crate) fn set_dxr(&mut self,style:crate::render::DxrStyle){
        self.change_output(Value::Dxr(self.output.style.dxr),Value::Dxr(style));
    }
    pub(crate) fn set_shadow_mode(&mut self, mode: crate::render::Shadows) {
        self.change_output(
            Value::ShadowMode(self.output.style.shadows),
            Value::ShadowMode(mode),
        );
    }
    pub(crate) fn toggle_shadow_resolution(&mut self) {
        let high = self.output.style.high_resolution_shadows;
        self.change_output(Value::HighResolution(high), Value::HighResolution(!high));
    }
    pub(crate) fn toggle_edges(&mut self) {
        let edges = self.output.style.edges;
        self.change_output(Value::Edges(edges), Value::Edges(!edges));
    }
    pub(crate) fn set_screen_mode(&mut self, mode: i32) {
        self.change_output(
            Value::Screen(self.output.style.screen_mode),
            Value::Screen(mode.clamp(0, 3)),
        );
    }
    pub(crate) fn assign_mattes(&mut self, items: Vec<(usize, MatteMode)>) {
        self.assign_render_layers(items,self.output.shadow_mattes.clone(),self.output.maps.clone());
    }
    pub(crate) fn assign_render_layers(&mut self,items:Vec<(usize,MatteMode)>,shadows:crate::export::ShadowOutput,maps:crate::export::MapOutput){
        self.change_output(
            Value::Mattes(self.output.mattes.clone(),self.output.shadow_mattes.clone(),self.output.maps.clone()),
            Value::Mattes(items,shadows,maps),
        );
    }
    pub(crate) fn set_audio_offset(&mut self, frame: i32) {
        self.change_output(
            Value::AudioOffset(self.output.offset),
            Value::AudioOffset(frame.clamp(-1_000_000, 1_000_000)),
        );
    }
    pub(crate) fn change_audio(&mut self, path: Option<std::path::PathBuf>) {
        if path.is_none() && self.output.audio.is_none() {
            return;
        }
        // Keep decoded samples out of undo. The player follows the restored
        // path using its per-project background loader on the next frame.
        let offset = self.output.offset;
        let next = if path.is_some() { offset } else { 0 };
        self.change_output(
            Value::Audio(self.output.audio.clone(), offset),
            Value::Audio(path, next),
        );
    }
    /// Record the before and after state of both layers as one operation.
    pub(crate) fn edit_backdrop(&mut self, apply: impl FnOnce(&mut Job)) {
        let mut edited = self.output.clone();
        apply(&mut edited);
        self.change_output(
            Value::Layers(Box::new(Layers::read(&self.output))),
            Value::Layers(Box::new(Layers::read(&edited))),
        );
    }
    pub(crate) fn preview_style(&self) -> crate::render::Style {
        let mut style = self.output.style;
        if let Some(preview) = self.output_state.ground_preview {
            preview.write(&mut style);
        }
        style
    }
    pub(crate) fn scene_size(&mut self, w: u32, h: u32) -> Result<()> {
        ensure!(
            crate::export::valid_output_size(u64::from(w), u64::from(h)),
            "シーンの出力サイズは各辺 1～8192 px、合計 33,554,432 画素以内です"
        );
        self.change_output(
            Value::Size([
                self.scene.width,
                self.scene.height,
                self.output.width,
                self.output.height,
            ]),
            Value::Size([w, h, 0, 0]),
        );
        Ok(())
    }
}

impl Document {
    pub(crate) fn ground_panel(&mut self, next: Option<Ground>, apply: bool) -> Result<()> {
        if let Some(g) = next {
            ensure!((0.0..=2.0).contains(&g.brightness) && (0.0..=1.0).contains(&g.opacity)
                && (0.0..=1.0).contains(&g.translucent), "影の明るさと不透明度を確認してください");
            if apply {
                let original = Ground::read(&self.output.style);
                self.output_state.ground_preview = None;
                self.change_output(Value::Ground(original), Value::Ground(g));
                return Ok(());
            }
        }
        self.output_state.ground_preview = next;
        Ok(())
    }
    pub(crate) fn ground_preview_open(&self) -> bool {
        self.output_state.ground_preview.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::Document;

    #[test]
    fn settings_dialog_cancel_preserves_redo_and_never_serializes_a_trial() -> anyhow::Result<()> {
        let mut d=Document::new(crate::scene::blank(),None);
        let color=d.output.background;
        let work=d.output_state.work_background.clone();
        d.set_background_color([4,5,6]);
        d.history(false);
        d.begin_settings();
        d.edit_work_background(|b|b.color=[9,8,7]);
        d.set_background_color([110,90,80]);
        d.toggle_edges();
        let saved=d.duplicate_scene()?;
        assert_eq!(saved.output.background,color);
        assert_eq!(saved.output_state.work_background,work);
        d.finish_settings(false);
        assert!(d.undo.is_empty()&&!d.dirty());
        assert_eq!(d.output_state.work_background,work);
        d.history(true);
        assert_eq!(d.output.background,[4,5,6]);
        Ok(())
    }

    #[test]
    fn settings_dialog_commits_only_final_values_as_one_edit(){
        let mut d=Document::new(crate::scene::blank(),None);
        let initial=(d.output.background,d.output.use_plate,d.output.style.edges);
        d.begin_settings();
        for n in 0..128 {d.set_background_color([n,10,20]);}
        d.toggle_edges();
        d.swap_settings_preview();
        assert_eq!(d.output.background,initial.0);
        d.swap_settings_preview();
        assert!(d.undo.is_empty()&&!d.dirty());
        d.finish_settings(true);
        assert_eq!(d.undo.len(),1);
        d.history(false);
        assert_eq!((d.output.background,d.output.use_plate,d.output.style.edges),initial);
        d.history(true);
        assert_eq!((d.output.background,d.output.use_plate,d.output.style.edges),([127,10,20],true,!initial.2));
        d.begin_settings();
        d.toggle_edges();d.toggle_edges();
        d.finish_settings(true);
        assert_eq!(d.undo.len(),1);
    }

    #[test]
    fn work_background_is_per_scene_undoable_and_excluded_from_output() -> anyhow::Result<()> {
        use crate::camera_follow::{WorkBackground, WorkBackgroundMode as Mode};
        let mut doc = Document::new(crate::scene::blank(), None);
        let output = serde_json::to_value(&doc.output)?;
        assert!(serde_json::to_value(doc.editor_view())?.get("background").is_none());
        let path = std::env::temp_dir().join(format!("{}.m3we", crate::project::guid()?));
        // The file is intentionally missing. It must be possible to save,
        // open and render the project without the editor's reference movie.
        let reference = WorkBackground {
            mode: Mode::Reference, color: [22, 45, 62], offset: -14,
            layer: Some(crate::export::PlateLayer {
                path: path.with_extension("mp4"), x: 79, y: -3, scale: 1.2, opacity: 0.4,
                flip: true, cover: true, ..Default::default()
            }),
        };
        doc.edit_work_background(|b| *b = reference.clone());
        assert!(doc.dirty());
        let mut copy = doc.duplicate_scene()?;
        copy.edit_work_background(|b| b.mode = Mode::Solid);
        assert_eq!(doc.output_state.work_background, reference);
        doc.edit_work_background(|b| b.mode = Mode::Output);
        assert!(doc.output_state.work_background.reference().is_none());
        assert_eq!(doc.output_state.work_background.layer, reference.layer);
        doc.history(false);
        assert_eq!(doc.output_state.work_background, reference);
        doc.history(false);
        assert_eq!(doc.output_state.work_background, WorkBackground::default());
        assert!(!doc.dirty());
        doc.history(true);
        assert_eq!(serde_json::to_value(&doc.output)?, output);
        doc.save(path.clone())?;
        let reopened = Document::open(&path);
        std::fs::remove_file(path)?;
        let reopened = reopened?;
        assert_eq!(reopened.output_state.work_background, reference);
        assert!(reopened.output.plate.is_none() && !reopened.output.use_plate);
        assert!(!reopened.dirty());
        Ok(())
    }

    #[test]
    fn wave_replace_remove_and_offset_are_undoable_as_separate_steps() {
        let mut d = Document::new(crate::scene::blank(), None);
        d.output.audio = Some("first.wav".into());
        d.output.offset = 30;
        d.change_audio(Some("second.wav".into()));
        d.change_audio(Some("second.wav".into()));
        assert_eq!(d.undo.len(), 1);
        assert!(d.undo[0].tracks().is_none());
        assert_eq!(d.output.offset, 30);
        d.set_audio_offset(-8);
        d.change_audio(None);
        d.change_audio(None);
        assert_eq!(d.undo.len(), 3);
        assert!(d.output.audio.is_none());
        assert_eq!(d.output.offset, 0);
        d.graph.left = 12.;
        d.graph.span = 45.;
        d.sel.insert(7);
        d.history(false);
        assert!(d.sel.contains(&7));
        assert_eq!((d.graph.left, d.graph.span), (12., 45.));
        assert_eq!(d.output.audio, Some("second.wav".into()));
        assert_eq!(d.output.offset, -8);
        d.history(false);
        d.history(false);
        assert_eq!(d.output.audio, Some("first.wav".into()));
        assert_eq!(d.output.offset, 30);
        assert!(!d.dirty());
        for _ in 0..3 {
            d.history(true);
        }
        assert!(d.output.audio.is_none());
        assert_eq!(d.output.offset, 0);
    }

    #[test]
    fn wave_history_survives_an_unrelated_export_setting_change() {
        let mut d = Document::new(crate::scene::blank(), None);
        d.output.audio = Some("voice.wav".into());
        d.output.offset = 30;
        d.change_audio(None);
        let new_mode = !d.output.mipmaps;
        d.output.mipmaps = new_mode;
        d.mark();
        let new_revision = d.changed;
        d.history(false);
        assert_eq!(d.output.audio, Some("voice.wav".into()));
        assert_eq!(d.output.offset, 30);
        assert_eq!(d.output.mipmaps, new_mode);
        assert!(d.dirty());
        d.history(true);
        assert!(d.output.audio.is_none());
        assert_eq!(d.changed, new_revision);
    }
}
