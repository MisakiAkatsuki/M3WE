//! Project-space title masks. Layout is performed once per change of glyphs,
//! independently of playback, colour, keyframes, preview size and export scale.
use crate::compositing::{Align,Title};
use anyhow::{Result,ensure};

#[derive(PartialEq,Clone)]
pub(crate) struct Layout {
    body:String, font:String, bold:bool, size:u32, spacing:i32, leading:i32, align:Align,
    stroke:u32, shadow:bool,
}
impl From<&Title> for Layout {
    fn from(t:&Title)->Self {
        Self { body:t.body.replace("\r\n","\n").replace('\r',"\n").replace('\t',"    "),
            font:t.font.clone(),bold:t.bold,size:t.size,spacing:t.spacing,leading:t.leading,
            align:t.align,stroke:t.stroke,shadow:t.shadow>0 }
    }
}

pub(crate) struct Mask {
    pub pixels:Vec<u8>,pub width:u32,pub height:u32,
    pub scale:f32, pub anchor:[f32;2],
}

#[cfg(windows)]
mod native {
    use super::*;
    use windows::Win32::{Foundation::{COLORREF, SIZE, LPARAM},Graphics::Gdi::*};
    use std::collections::BTreeSet;
    struct Canvas { dc:HDC, font:HFONT, bitmap:HBITMAP }
    impl Drop for Canvas {
        fn drop(&mut self) {
            // Releasing the memory DC deselects the bitmap and the font.
            unsafe {
                let _=DeleteDC(self.dc);
                if !self.font.0.is_null(){let _=DeleteObject(self.font.into());}
                if !self.bitmap.0.is_null(){let _=DeleteObject(self.bitmap.into());}
            }
        }
    }
    unsafe extern "system" fn family(lf:*const LOGFONTW,_:*const TEXTMETRICW,_:u32,p:LPARAM)->i32 {
        if let Some(font)=unsafe{lf.as_ref()} {
            let items=unsafe{&mut *(p.0 as *mut BTreeSet<String>)};
            let chars=font.lfFaceName;
            let n=chars.iter().position(|&c|c==0).unwrap_or(chars.len());
            let name=String::from_utf16_lossy(&chars[..n]);
            if n>0&&!name.starts_with('@'){items.insert(name);}
        }
        1
    }
    pub(crate) fn fonts()->Vec<String> {
        let mut items=BTreeSet::<String>::new();
        let query=LOGFONTW{lfCharSet:DEFAULT_CHARSET,..Default::default()};
        unsafe {
            let dc=CreateCompatibleDC(None);
            if !dc.0.is_null(){
                EnumFontFamiliesExW(dc,&query,Some(family),LPARAM(&mut items as *mut _ as isize),0);
                let _=DeleteDC(dc);
            }
        }
        items.into_iter().collect()
    }
    // The DC and its DIB never escape the calling thread. Only coverage is
    // read, so subpixel RGB fringes and GDI's unused alpha cannot enter a PNG.
    pub(super) fn coverage(l:&Layout,scale:f32)->Result<Mask> {
        let px=|n:i32|(n as f32*scale).round() as i32;
        let em=px(l.size as i32).max(1);
        let mut desc=LOGFONTW{lfHeight:-em,lfWeight:if l.bold {700}else{400},
            lfCharSet:DEFAULT_CHARSET,lfQuality:ANTIALIASED_QUALITY,..Default::default()};
        for (p,c) in desc.lfFaceName[..31].iter_mut().zip(l.font.encode_utf16()){*p=c}
        let lines:Vec<Vec<u16>>=l.body.split('\n').map(|x|x.encode_utf16().collect()).collect();
        unsafe {
            let mut canvas=Canvas{dc:CreateCompatibleDC(None),font:CreateFontIndirectW(&desc),bitmap:Default::default()};
            let dc=canvas.dc;
            ensure!(!dc.0.is_null()&&!canvas.font.0.is_null(),"フォントを準備できません");
            ensure!(!SelectObject(dc,canvas.font.into()).0.is_null(),"フォントを選択できません");
            let mut metrics=TEXTMETRICW::default();
            GetTextMetricsW(dc,&mut metrics).ok()?;
            SetTextCharacterExtra(dc,px(l.spacing).max(-em/3));
            let mut widths=Vec::with_capacity(lines.len());
            for line in &lines{
                let mut size=SIZE::default();
                if !line.is_empty(){GetTextExtentPoint32W(dc,line,&mut size).ok()?;}
                widths.push(size.cx.max(1));
            }
            let body=*widths.iter().max().unwrap_or(&1);
            let line_height=metrics.tmHeight.max(1);
            let advance=(line_height+px(l.leading)).max(1);
            let pad=(em/4+px(l.stroke as i32)+4).max(4);
            let w=body+2*pad;
            let h=line_height+advance*(lines.len()-1) as i32+2*pad;
            // Scale down unusually long titles before allocating the bitmap.
            let shrink=(4096./w.max(h) as f32).min((4_194_304./(w as f32*h as f32)).sqrt());
            if shrink<1. {
                ensure!(scale>0.002 && em>1,"テキストが長すぎます。改行を追加するか、レイヤーを分けてください");
                drop(canvas);
                return coverage(l,scale*shrink*0.95);
            }
            let info=BITMAPINFO{bmiHeader:BITMAPINFOHEADER{
                biSize:size_of::<BITMAPINFOHEADER>() as u32,biWidth:w,biHeight:-h,biPlanes:1,
                biBitCount:32,biCompression:BI_RGB.0,..Default::default()
            },..Default::default()};
            let mut bits=std::ptr::null_mut();
            canvas.bitmap=CreateDIBSection(Some(dc),&info,DIB_RGB_COLORS,&mut bits,None,0)?;
            ensure!(!bits.is_null() && !SelectObject(dc,canvas.bitmap.into()).0.is_null(),"テキスト画像を作成できません");
            let size=(w*h) as usize;
            bits.cast::<u32>().write_bytes(0,size);
            SetBkMode(dc,TRANSPARENT);
            SetTextColor(dc,COLORREF(0xffffff));
            let offset=|width:i32|match l.align{Align::Left=>0,Align::Center=>width/2,Align::Right=>width};
            for (i,line) in lines.iter().enumerate(){
                if !line.is_empty(){
                    TextOutW(dc,pad+offset(body-widths[i]),pad+advance*i as i32,line).ok()?;
                }
            }
            GdiFlush().ok()?;
            let pixels=std::slice::from_raw_parts(bits.cast::<u8>(),size*4)
                .chunks_exact(4).map(|p|p[1]).collect();
            Ok(Mask{pixels,width:w as u32,height:h as u32,scale,anchor:[(pad+offset(body)) as f32, h as f32*0.5]})
        }
    }
}
#[cfg(target_os = "macos")]
#[path = "macos/title.rs"]
mod native;
#[cfg(any(windows, target_os = "macos"))]
pub(crate) use native::fonts;
#[cfg(not(any(windows,target_os = "macos")))]
pub(crate) fn fonts()->Vec<String>{vec![]}

#[cfg(target_os = "macos")]
pub(crate) fn caption(body: &str, size: u32) -> Result<Mask> {
    rasterize(&Layout { body: body.into(), font: String::new(), bold:false, size,
        spacing:0, leading:0, align:Align::Left, stroke:0, shadow:false })
}

// Two linear distance sweeps keep a thick outline independent of its radius.
fn outline(fill:&[u8],w:usize,stroke:f32)->Vec<u8>{
    if stroke<=0. {return fill.to_vec()}
    let mut d=fill.iter().map(|&v|if v>0{1.-v as f32/255.}else{stroke+2.}).collect::<Vec<_>>();
    let diagonal=std::f32::consts::SQRT_2;
    for i in 0..d.len(){
        let x=i%w;
        if x>0{d[i]=d[i].min(d[i-1]+1.)}
        if i>=w{
            d[i]=d[i].min(d[i-w]+1.);
            if x>0{d[i]=d[i].min(d[i-w-1]+diagonal)}
            if x+1<w{d[i]=d[i].min(d[i-w+1]+diagonal)}
        }
    }
    for i in (0..d.len()).rev(){
        let x=i%w;
        if x+1<w{d[i]=d[i].min(d[i+1]+1.)}
        if i+w<d.len(){
            d[i]=d[i].min(d[i+w]+1.);
            if x>0{d[i]=d[i].min(d[i+w-1]+diagonal)}
            if x+1<w{d[i]=d[i].min(d[i+w+1]+diagonal)}
        }
    }
    d.into_iter().map(|x|((stroke+1.-x)*255.).round() as u8).collect()
}

#[cfg(any(windows,target_os = "macos"))]
pub(crate) fn rasterize(l:&Layout)->Result<Mask>{
    let mut mask=native::coverage(l,2.)?;
    let w=mask.width as usize;
    let line=outline(&mask.pixels,w,l.stroke as f32*mask.scale);
    let offset=((l.size as f32)*mask.scale*0.065).round().max(1.) as usize;
    let shadow=if l.shadow {
        let mono=image::GrayImage::from_raw(mask.width,mask.height,line.clone()).unwrap();
        Some(image::imageops::fast_blur(&mono,(offset as f32*0.78).max(0.8)).into_raw())
    }else{None};
    let mut rgba=Vec::with_capacity(line.len()*4);
    for (i,&v) in mask.pixels.iter().enumerate(){
        let shade=if i>=offset*w && i%w>=offset/2 {
            shadow.as_ref().map_or(0,|s|s[i-offset*w-offset/2])
        }else{0};
        rgba.extend_from_slice(&[v,line[i].saturating_sub(v),shade,255]);
    }
    mask.pixels=rgba;
    Ok(mask)
}
#[cfg(not(any(windows,target_os = "macos")))]
pub(crate) fn rasterize(_: &Layout)->Result<Mask>{
    anyhow::bail!("この環境ではテキスト描画を利用できません")
}
