//! Synchronous ImageIO / Vision bridge. Called only by the screenshot worker.
#![allow(unsafe_code)]

use super::Word;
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
type Receiver = unsafe extern "C" fn(*mut c_void, *const u8, usize, *const u8, usize, usize);
unsafe extern "C" {
    fn dd_recognize(
        bytes: *const u8,
        len: usize,
        recognize: bool,
        out: *mut c_void,
        receive: Receiver,
    );
}

unsafe extern "C" fn receive(
    out: *mut c_void,
    json: *const u8,
    len: usize,
    rgba: *const u8,
    w: usize,
    h: usize,
) {
    // SAFETY: vision.m lends the NSData and RGBA8 context (stride w * 4, at most
    // 4096 on either axis) for this call. `out` exclusively borrows `result` below.
    let data = unsafe { slice::from_raw_parts(json, len) };
    let result = serde_json::from_slice::<Recognition>(data)
        .map_err(|e| e.to_string())
        .and_then(|r| {
            if let Some(error) = r.error {
                return Err(error);
            }
            let pixels = unsafe { slice::from_raw_parts(rgba, w * h * 4) }.to_vec();
            Ok((Pixels::from_rgba(w as u32, h as u32, pixels), r.words))
        });
    unsafe { *out.cast::<Output>() = result };
}

pub(super) fn read(bytes: &[u8], recognize: bool) -> Output {
    let mut result = Err("Couldn’t read the image. Choose a PNG or JPEG screenshot.".into());
    // SAFETY: neither the input nor the output pointer escapes dd_recognize.
    unsafe {
        dd_recognize(
            bytes.as_ptr(),
            bytes.len(),
            recognize,
            std::ptr::from_mut(&mut result).cast(),
            receive,
        )
    };
    result
}
