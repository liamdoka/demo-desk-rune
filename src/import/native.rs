//! Synchronous ImageIO / Vision bridge. Called only by the screenshot worker.
#![allow(unsafe_code)]

use super::{Update, Word};
use rune::Pixels;
use serde::Deserialize;
use std::{ffi::c_void, slice};

#[derive(Deserialize)]
struct Recognition {
    #[serde(default)]
    words: Vec<Word>,
    error: Option<String>,
}

type Output = Result<(Pixels, Vec<Word>), String>;
type Reporter<'a> = &'a (dyn Fn(Update) -> bool + Sync);
struct Context<'a> {
    report: Option<Reporter<'a>>,
    image: Option<Pixels>,
    words: Result<Vec<Word>, String>,
}
type Receiver = unsafe extern "C" fn(*mut c_void, *const u8, usize, usize) -> bool;
unsafe extern "C" {
    fn dd_recognize(
        bytes: *const u8,
        len: usize,
        recognize: bool,
        out: *mut c_void,
        preview: Receiver,
        progress: unsafe extern "C" fn(*mut c_void, f64) -> bool,
        finish: unsafe extern "C" fn(*mut c_void, *const u8, usize),
    );
}

unsafe extern "C" fn preview(out: *mut c_void, rgba: *const u8, w: usize, h: usize) -> bool {
    // SAFETY: vision.m lends the RGBA8 context (stride w * 4, at most
    // 4096 on either axis) before installing the progress callback.
    let ctx = unsafe { &mut *out.cast::<Context>() };
    let bytes = unsafe { slice::from_raw_parts(rgba, w * h * 4) };
    let image = Pixels::from_rgba(w as u32, h as u32, bytes.to_vec());
    ctx.image = Some(image.clone());
    ctx.report.is_none_or(|report| report(Update::Image(image)))
}

unsafe extern "C" fn progress(out: *mut c_void, value: f64) -> bool {
    // SAFETY: the native gate limits access to the interval between preview and finish.
    let ctx = unsafe { &*out.cast::<Context>() };
    ctx.report
        .is_none_or(|report| report(Update::Progress(value as f32)))
}

unsafe extern "C" fn finish(out: *mut c_void, json: *const u8, len: usize) {
    // SAFETY: NSData remains alive for this call and progress has been detached.
    let ctx = unsafe { &mut *out.cast::<Context>() };
    let data = unsafe { slice::from_raw_parts(json, len) };
    ctx.words = serde_json::from_slice::<Recognition>(data)
        .map_err(|e| e.to_string())
        .and_then(|r| r.error.map_or(Ok(r.words), Err));
}

pub(super) fn read(bytes: &[u8], report: Option<Reporter<'_>>) -> Output {
    let mut ctx = Context {
        report,
        image: None,
        words: Err("Text recognition failed.".into()),
    };
    // SAFETY: native code stops accessing the stack context before returning.
    unsafe {
        dd_recognize(
            bytes.as_ptr(),
            bytes.len(),
            report.is_some(),
            std::ptr::from_mut(&mut ctx).cast(),
            preview,
            progress,
            finish,
        )
    };
    let image = ctx
        .image
        .ok_or("Couldn’t read the image. Choose a PNG or JPEG screenshot.")?;
    Ok((image, ctx.words?))
}
