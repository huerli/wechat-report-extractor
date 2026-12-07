use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, GenericImageView};
use sha2::{Digest, Sha256};
use std::io::Cursor;

pub struct EncodedSlice {
    pub index: usize,
    pub total: usize,
    pub width: u32,
    pub height: u32,
    pub data_url: String,
}

pub fn decode_data_url(input: &str) -> Result<Vec<u8>, String> {
    let trimmed = input.trim();
    let b64 = if let Some(pos) = trimmed.find("base64,") {
        &trimmed[pos + 7..]
    } else {
        trimmed
    };
    BASE64
        .decode(b64.trim())
        .map_err(|e| format!("图片 Base64 解码失败：{e}"))
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

pub fn compute_slice_count(height: u32, max_slice_height: u32, overlap: u32) -> usize {
    let max_h = max_slice_height.max(600);
    if height <= max_h {
        return 1;
    }
    let step = max_h.saturating_sub(overlap.min(max_h / 2)).max(200);
    let mut count = 0usize;
    let mut y = 0u32;
    while y < height {
        count += 1;
        if y + max_h >= height {
            break;
        }
        y = y.saturating_add(step);
    }
    count.max(1)
}

pub fn inspect_image_bytes(
    bytes: &[u8],
    max_slice_height: u32,
    overlap: u32,
) -> Result<(u32, u32, usize, String), String> {
    let img = image::load_from_memory(bytes).map_err(|e| format!("无法解析图片格式：{e}"))?;
    let (w, h) = img.dimensions();
    let slices = compute_slice_count(h, max_slice_height, overlap);
    let hash = sha256_hex(bytes);
    Ok((w, h, slices, hash))
}

pub fn slice_image_for_vision(
    bytes: &[u8],
    max_slice_height: u32,
    overlap: u32,
) -> Result<Vec<EncodedSlice>, String> {
    let mut img = image::load_from_memory(bytes).map_err(|e| format!("无法解析图片格式：{e}"))?;
    let (orig_w, orig_h) = img.dimensions();

    // 控制横向最大分辨率，避免超大 Retina 截图浪费 token 同时保持中文聊天文字锐利
    const MAX_WIDTH: u32 = 1600;
    if orig_w > MAX_WIDTH {
        let new_h = ((orig_h as f64) * (MAX_WIDTH as f64 / orig_w as f64)).round() as u32;
        img = img.resize(MAX_WIDTH, new_h.max(1), FilterType::Lanczos3);
    }

    let (w, h) = img.dimensions();
    let max_h = max_slice_height.max(600);
    let overlap_clamped = overlap.min(max_h / 2);
    let step = max_h.saturating_sub(overlap_clamped).max(200);

    let mut ranges: Vec<(u32, u32)> = Vec::new();
    if h <= max_h {
        ranges.push((0, h));
    } else {
        let mut y = 0u32;
        while y < h {
            let end = (y + max_h).min(h);
            ranges.push((y, end - y));
            if end >= h {
                break;
            }
            y = y.saturating_add(step);
        }
    }

    let total = ranges.len();
    let mut slices = Vec::with_capacity(total);
    for (idx, (y, slice_h)) in ranges.into_iter().enumerate() {
        let cropped = img.crop_imm(0, y, w, slice_h);
        let data_url = encode_jpeg_data_url(&cropped, 88)?;
        slices.push(EncodedSlice {
            index: idx + 1,
            total,
            width: w,
            height: slice_h,
            data_url,
        });
    }

    Ok(slices)
}

pub fn encode_jpeg_data_url(img: &DynamicImage, quality: u8) -> Result<String, String> {
    let rgb = img.to_rgb8();
    let mut out = Cursor::new(Vec::new());
    let mut encoder = JpegEncoder::new_with_quality(&mut out, quality);
    encoder
        .encode(
            rgb.as_raw(),
            rgb.width(),
            rgb.height(),
            image::ExtendedColorType::Rgb8,
        )
        .map_err(|e| format!("JPEG 编码失败：{e}"))?;
    let b64 = BASE64.encode(out.into_inner());
    Ok(format!("data:image/jpeg;base64,{b64}"))
}
