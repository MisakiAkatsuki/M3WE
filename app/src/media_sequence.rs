//! Overlap image encoding with the next pose and GPU draw. Workers can write
//! only to private pending files. The export thread alone publishes names.
use super::{Format, Job, Pending, PixelLayout, media_image};
use anyhow::{Context, Result};
use std::{collections::VecDeque, sync::mpsc};

type Ready = Result<(Pending, bool)>;
type Receipt = mpsc::Receiver<Ready>;

pub(super) struct ImageQueue {
    pool: rayon::ThreadPool,
    format: Format,
    width: u32,
    height: u32,
    depth: usize,
    images: VecDeque<Receipt>,
    masks: Vec<Pending>,
}

fn capacity(w: u32, h: u32, mattes: usize, count: u32) -> usize {
    // Bound live raw images, including the one currently being rendered.
    // During a grouped pass one additional BGRA image holds up to three
    // mask channels. Encoded masks retain only their pending filenames.
    const RAW_BUDGET: usize = 128 << 20;
    let bytes = (w as usize).saturating_mul(h as usize).saturating_mul(4);
    let scratch = usize::from(mattes >= 2);
    let slots = (RAW_BUDGET / bytes.max(1)).saturating_sub(scratch);
    let total = (count as usize).saturating_mul(mattes.saturating_add(1));
    slots.min(total).min(6)
}

impl ImageQueue {
    pub(super) fn new(job: &Job, masks: usize, count: u32) -> Option<Self> {
        if !matches!(job.format, Format::Png | Format::Exr | Format::Jpeg) || count < 2 {
            return None;
        }
        let mut depth = capacity(job.width, job.height, masks, count);
        if !job.maps.passes.is_empty(){
            // Four f32 components per pixel, shared by normal/depth and both IDs.
            depth=depth.min((192<<20)/(16*job.width as usize*job.height as usize).max(1));
        }
        let workers = std::thread::available_parallelism()
            .ok()?
            .get()
            .saturating_sub(1);
        if depth < 2 || workers == 0 {
            return None;
        }
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(workers.min(depth))
            .thread_name(|n| format!("m3we-image-{n}"))
            .build()
            .ok()?;
        Some(Self {
            pool,
            format: job.format,
            width: job.width,
            height: job.height,
            depth,
            images: VecDeque::with_capacity(depth),
            masks: Vec::with_capacity(masks),
        })
    }

    /// Collect images in submission order before allocating the next one.
    /// Wait for the oldest one only when the memory window is full.
    pub(super) fn make_room(&mut self) -> Result<()> {
        while let Some(receipt) = self.images.front() {
            let ready = if self.images.len() == self.depth {
                receipt.recv().context("画像の変換結果を受信できません")?
            } else {
                match receipt.try_recv() {
                    Ok(r) => r,
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        anyhow::bail!("画像の変換が中断されました")
                    }
                }
            };
            self.images.pop_front();
            self.collect_image(ready)?;
        }
        Ok(())
    }

    pub(super) fn start(&mut self, file: Pending, pixels: Vec<u8>, mask: bool) {
        self.enqueue(file,pixels,mask,mask,PixelLayout::Premultiplied);
    }
    pub(super) fn start_color(&mut self, file: Pending, pixels: Vec<u8>, layout: PixelLayout) {
        self.enqueue(file,pixels,false,false,layout);
    }
    pub(super) fn start_shadow(&mut self,file:Pending,pixels:Vec<u8>){
        self.enqueue(file,pixels,true,false,PixelLayout::Premultiplied);
    }
    fn enqueue(&mut self, file: Pending, pixels: Vec<u8>, mask: bool, white_alpha:bool, layout: PixelLayout) {
        let format = if mask { Format::Png } else { self.format };
        let (w,h)=(self.width,self.height);
        self.encode(move ||{
            media_image::save_frame(&file.path,format,w,h,pixels,white_alpha,layout)?;
            Ok((file,mask))
        });
    }
    pub(super) fn start_map(&mut self,file:Pending,map:super::map_output::Data){
        self.encode(move ||{map.save(&file.path)?;Ok((file,true))});
    }
    fn encode(&mut self,work:impl FnOnce()->Ready+Send+'static){
        debug_assert!(self.images.len()<self.depth);
        let (sender,receipt)=mpsc::channel();
        self.images.push_back(receipt);
        self.pool.spawn_fifo(move ||{
            let encoded=std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
                .unwrap_or_else(|_| Err(anyhow::anyhow!("画像の変換処理が停止しました")));
            let _=sender.send(encoded);
        });
    }

    fn collect_image(&mut self, ready: Ready) -> Result<()> {
        let (file, mask) = ready?;
        if mask {
            self.masks.push(file);
        } else {
            // The main image always follows its masks in the input queue.
            // None of them become visible until the whole frame has encoded.
            file.publish()?;
            for mask in self.masks.drain(..) {
                mask.publish()?;
            }
        }
        Ok(())
    }

    pub(super) fn finish(mut self) -> Result<()> {
        while let Some(receipt) = self.images.pop_front() {
            self.collect_image(receipt.recv().context("画像の変換結果を受信できません")?)?;
        }
        anyhow::ensure!(
            self.masks.is_empty(),
            "マットに対応する本編の画像がありません"
        );
        Ok(())
    }
}

impl Drop for ImageQueue {
    fn drop(&mut self) {
        // Cancellation or failure: join every in-flight write and let Pending
        // clean its own temporary files before returning control to the user.
        while let Some(receipt) = self.images.pop_front() {
            drop(receipt.recv());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn raw_frames_are_bounded_even_with_mattes() {
        assert_eq!(capacity(1920, 1080, 1, 30), 6);
        assert_eq!(capacity(3840, 2160, 1, 60), 4);
        assert_eq!(capacity(3840, 2160, 4, 60), 3);
        for n in [2, 3, 40, 510] {
            assert!((1 + capacity(3840, 2160, n, 60)) * 3840 * 2160 * 4 <= 128 << 20);
        }
        assert!(capacity(8192, 8192, usize::MAX, u32::MAX) < 2);
        assert_eq!(capacity(640, 360, 0, 1), 1);
    }

    #[test]
    fn pending_png_order_cancel_and_write_conflict() -> Result<()> {
        let job = Job {
            width: 2,
            height: 2,
            ..Default::default()
        };
        let Some(mut queue) = ImageQueue::new(&job, 1, 3) else {
            return Ok(());
        };
        let root = std::env::temp_dir().join(format!(
            "M3WE-png-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        fs::create_dir(&root)?;
        let path = |n: u8| root.join(format!("{n}.png"));
        let task = |n| Pending::new(&path(n), "png");
        queue.depth = 1;
        queue.start(task(1)?, vec![1; 16], true);
        queue.make_room()?;
        assert!(!path(1).exists());
        queue.start(task(0)?, vec![0; 16], false);
        drop(queue);
        assert_eq!(fs::read_dir(&root)?.count(), 0);
        let mut queue = ImageQueue::new(&job, 1, 3).unwrap();
        queue.start(task(1)?, vec![128; 16], true);
        queue.start(task(0)?, vec![255; 16], false);
        queue.start(task(2)?, vec![0; 16], false);
        queue.start(task(3)?, vec![0; 16], false);
        fs::write(path(2), b"existing")?;
        assert!(queue.finish().is_err());
        assert!(path(0).is_file() && path(1).is_file());
        assert_eq!(fs::read(path(2))?, b"existing");
        assert!(!path(3).exists());
        for n in 0..=2 {
            fs::remove_file(path(n))?;
        }
        fs::remove_dir(root)?;
        Ok(())
    }
}
